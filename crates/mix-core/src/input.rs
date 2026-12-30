use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering::Relaxed};

use rtrb::{Consumer, Producer, RingBuffer};
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{
    Adjustable, Async, FixedAsync, Resampler, SincInterpolationParameters, SincInterpolationType,
    WindowFunction,
};

use crate::{BLOCK_FRAMES, BLOCK_SAMPLES, CHANNELS, DriftController, SAMPLE_RATE};

/// 画面やログから読む統計。音声スレッドが書き込む。
#[derive(Default)]
pub struct InputStats {
    /// 平均残量(フレーム)
    pub fill_frames: AtomicU32,
    /// 補正量(ppm × 10)
    pub ppm_x10: AtomicI32,
    /// 0.2秒未満で戻った途切れ。音切れとして数える
    pub short_gaps: AtomicU32,
    /// 0.2秒以上データが来なかった区間。再生の停止などで、音切れとは限らない
    pub idle_gaps: AtomicU32,
    /// 溜まりすぎて捨てたフレーム
    pub dropped_frames: AtomicU64,
    /// バッファが満杯で受け取れなかったフレーム
    pub overflow_frames: AtomicU64,
    pub received_frames: AtomicU64,
    /// 取り込みを始め直したら立てる。増やしてあった目標残量が初期値に戻る
    pub reconnected: AtomicBool,
}

/// 取り込みスレッドが使う書き込み側。
pub struct InputWriter {
    producer: Producer<f32>,
    stats: Arc<InputStats>,
}

impl InputWriter {
    /// LRLR…の並びで書き込む。入りきらない分は捨てて数える。
    pub fn push(&mut self, samples: &[f32]) {
        let frames = samples.len() / CHANNELS;
        let room = self.producer.slots() / CHANNELS;
        let accepted = frames.min(room);
        if let Ok(mut chunk) = self.producer.write_chunk(accepted * CHANNELS) {
            let (first, second) = chunk.as_mut_slices();
            let split = first.len();
            first.copy_from_slice(&samples[..split]);
            second.copy_from_slice(&samples[split..accepted * CHANNELS]);
            chunk.commit_all();
        }
        self.stats.received_frames.fetch_add(frames as u64, Relaxed);
        self.stats
            .overflow_frames
            .fetch_add((frames - accepted) as u64, Relaxed);
    }
}

enum State {
    /// 目標の量まで溜めている。値は待ったブロック数
    Filling {
        blocks: u32,
    },
    Running,
}

/// ミキサー側の読み出し口。時計のずれを補正しながら1ブロックずつ取り出す。
pub struct TrackInput {
    consumer: Consumer<f32>,
    resampler: Async<f32>,
    controller: DriftController,
    stats: Arc<InputStats>,
    state: State,
    started_once: bool,
    initial_target: usize,
    target: usize,
    /// 直前の短い音切れからのブロック数
    blocks_since_gap: u32,
    scratch: Vec<f32>,
    last: [f32; CHANNELS],
    fade_in: bool,
}

/// 目標残量 `target_ms` の入力を1組作る。
pub fn input_pair(target_ms: f64) -> (InputWriter, TrackInput) {
    let target = (target_ms * SAMPLE_RATE as f64 / 1000.0) as usize;
    let (producer, consumer) = RingBuffer::new(SAMPLE_RATE as usize * CHANNELS);
    let stats = Arc::new(InputStats::default());
    let parameters = SincInterpolationParameters {
        sinc_len: 64,
        f_cutoff: None,
        oversampling_factor: 256,
        interpolation: SincInterpolationType::Quadratic,
        window: WindowFunction::BlackmanHarris2,
    };
    let resampler = Async::new_sinc(
        1.0,
        1.01,
        &parameters,
        BLOCK_FRAMES,
        CHANNELS,
        FixedAsync::Output,
    )
    .expect("リサンプラーの設定は固定値");
    let scratch = vec![0.0; resampler.input_frames_max() * CHANNELS];
    let track = TrackInput {
        consumer,
        resampler,
        controller: DriftController::new(target as f64),
        stats: stats.clone(),
        state: State::Filling { blocks: 0 },
        started_once: false,
        initial_target: target,
        target,
        blocks_since_gap: u32::MAX,
        scratch,
        last: [0.0; CHANNELS],
        fade_in: true,
    };
    (InputWriter { producer, stats }, track)
}

impl TrackInput {
    /// 目標より40ms以上溜まったら、目標まで捨てる。
    /// 補正だけでは毎秒0.5msしか減らず、その間ずっと遅延が残るため
    const EXCESS_FRAMES: usize = SAMPLE_RATE as usize / 25;
    const FADE_FRAMES: usize = 96;
    /// 音切れが続くときに目標残量を増やす量。遅延が際限なく増えないよう60msで止める
    const TARGET_STEP: usize = SAMPLE_RATE as usize / 100;
    const TARGET_MAX: usize = SAMPLE_RATE as usize * 60 / 1000;
    /// 音切れが続いていると見なす間隔(1分)。
    /// 音が鳴り始める瞬間などの1回だけの途切れでは、遅延を増やさない
    const REPEATED_GAP_BLOCKS: u32 = 60 * SAMPLE_RATE / BLOCK_FRAMES as u32;
    /// 0.2秒
    const SHORT_GAP_BLOCKS: u32 = SAMPLE_RATE / 5 / BLOCK_FRAMES as u32;

    pub fn stats(&self) -> Arc<InputStats> {
        self.stats.clone()
    }

    /// リサンプラー自体の遅延(フレーム)
    pub fn resampler_delay(&self) -> usize {
        self.resampler.output_delay()
    }

    fn fill(&self) -> usize {
        self.consumer.slots() / CHANNELS
    }

    fn set_target(&mut self, frames: usize) {
        self.target = frames;
        self.controller.set_target(frames as f64);
    }

    fn discard(&mut self, frames: usize) {
        if let Ok(chunk) = self.consumer.read_chunk(frames * CHANNELS) {
            chunk.commit_all();
        }
    }

    /// 1ブロック取り出す。音がないときは無音を書き、`false` を返す。
    pub fn read_block(&mut self, out: &mut [f32]) -> bool {
        debug_assert_eq!(out.len(), BLOCK_SAMPLES);
        if self.stats.reconnected.swap(false, Relaxed) {
            self.set_target(self.initial_target);
            self.blocks_since_gap = u32::MAX;
        }
        self.blocks_since_gap = self.blocks_since_gap.saturating_add(1);
        if let State::Filling { blocks } = self.state {
            if self.fill() < self.target.max(self.resampler.input_frames_next()) {
                self.state = State::Filling {
                    blocks: blocks.saturating_add(1),
                };
                self.fade_out_tail(out);
                return false;
            }
            if self.started_once {
                if blocks < Self::SHORT_GAP_BLOCKS {
                    self.stats.short_gaps.fetch_add(1, Relaxed);
                    // まとまって届く機器では余裕が足りない。同じ音切れを繰り返さないよう増やす
                    if self.blocks_since_gap < Self::REPEATED_GAP_BLOCKS {
                        self.set_target((self.target + Self::TARGET_STEP).min(Self::TARGET_MAX));
                    }
                    self.blocks_since_gap = 0;
                } else {
                    self.stats.idle_gaps.fetch_add(1, Relaxed);
                }
            }
            self.started_once = true;
            self.state = State::Running;
            // 待っている間に溜まった余分は、鳴り始める前なら聞こえずに捨てられる
            let excess = self.fill().saturating_sub(self.target);
            self.discard(excess);
            self.controller.restart();
            self.fade_in = true;
        }

        let fill = self.fill();
        if fill > self.target + Self::EXCESS_FRAMES {
            let excess = fill - self.target;
            self.discard(excess);
            self.stats.dropped_frames.fetch_add(excess as u64, Relaxed);
            self.controller.restart();
            // 捨てたつなぎ目は、直前の音の減衰と次の音のフェードを重ねる
            self.fade_in = true;
        }

        let need = self.resampler.input_frames_next();
        if self.fill() < need {
            self.state = State::Filling { blocks: 0 };
            self.fade_out_tail(out);
            return false;
        }
        let ppm = self.controller.update(self.fill() as f64);
        // 出力/入力の比。入力を速く消費するには比を下げる
        let _ = self
            .resampler
            .set_resample_ratio(1.0 / (1.0 + ppm * 1e-6), true);
        let need = self.resampler.input_frames_next();
        let Ok(chunk) = self.consumer.read_chunk(need * CHANNELS) else {
            self.state = State::Filling { blocks: 0 };
            self.fade_out_tail(out);
            return false;
        };
        let (first, second) = chunk.as_slices();
        self.scratch[..first.len()].copy_from_slice(first);
        self.scratch[first.len()..first.len() + second.len()].copy_from_slice(second);
        chunk.commit_all();

        let input =
            InterleavedSlice::new(&self.scratch[..], CHANNELS, need).expect("長さは確認済み");
        let mut output = InterleavedSlice::new_mut(&mut out[..], CHANNELS, BLOCK_FRAMES)
            .expect("長さは確認済み");
        if self
            .resampler
            .process_into_buffer(&input, &mut output, None)
            .is_err()
        {
            out.fill(0.0);
            return false;
        }

        if std::mem::take(&mut self.fade_in) {
            for (n, frame) in out
                .chunks_exact_mut(CHANNELS)
                .take(Self::FADE_FRAMES)
                .enumerate()
            {
                let up = (n + 1) as f32 / Self::FADE_FRAMES as f32;
                for (sample, last) in frame.iter_mut().zip(self.last) {
                    *sample = *sample * up + last * (1.0 - up);
                }
            }
        }
        self.last.copy_from_slice(&out[BLOCK_SAMPLES - CHANNELS..]);
        self.stats
            .fill_frames
            .store(self.controller.average().max(0.0) as u32, Relaxed);
        self.stats
            .ppm_x10
            .store((self.controller.ppm() * 10.0) as i32, Relaxed);
        true
    }

    /// 直前の値から無音へ滑らかに下げる。
    fn fade_out_tail(&mut self, out: &mut [f32]) {
        out.fill(0.0);
        for (n, frame) in out
            .chunks_exact_mut(CHANNELS)
            .take(Self::FADE_FRAMES)
            .enumerate()
        {
            let down = 1.0 - (n + 1) as f32 / Self::FADE_FRAMES as f32;
            for (sample, last) in frame.iter_mut().zip(self.last) {
                *sample = last * down;
            }
        }
        self.last = [0.0; CHANNELS];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Device {
        phase: f64,
        pending: f64,
        rate: f64,
    }

    impl Device {
        /// 440Hzを鳴らす、時計が `ppm` ずれた機器
        fn new(ppm: f64) -> Self {
            Self {
                phase: 0.0,
                pending: 0.0,
                rate: 1.0 + ppm * 1e-6,
            }
        }

        /// 1ブロック分の時間を進め、10ms溜まるごとに書き込む
        fn advance(&mut self, writer: &mut InputWriter) {
            self.pending += BLOCK_FRAMES as f64 * self.rate;
            while self.pending >= 480.0 {
                self.pending -= 480.0;
                let mut packet = [0.0; 960];
                for frame in packet.chunks_exact_mut(2) {
                    frame.fill(0.5 * self.phase.sin() as f32);
                    self.phase += std::f64::consts::TAU * 440.0 / 48_000.0;
                }
                writer.push(&packet);
            }
        }
    }

    #[test]
    fn drifting_device_plays_ten_minutes_without_gaps_or_clicks() {
        for ppm in [-200.0, 200.0] {
            let (mut writer, mut track) = input_pair(20.0);
            let mut device = Device::new(ppm);
            let mut out = [0.0; BLOCK_SAMPLES];
            let mut previous = 0.0f32;
            // 振幅0.5、440Hzの隣り合うサンプルの差は最大0.029
            let mut largest_step = 0f32;
            let blocks = 10 * 60 * 200;
            let last_five_minutes = blocks / 2;
            let mut ppm_sum = 0.0;
            for block in 0..blocks {
                device.advance(&mut writer);
                track.read_block(&mut out);
                if block >= last_five_minutes {
                    ppm_sum += track.controller.ppm();
                }
                for frame in out.chunks_exact(2) {
                    if block > 100 {
                        largest_step = largest_step.max((frame[0] - previous).abs());
                    }
                    previous = frame[0];
                }
            }
            let stats = track.stats();
            assert_eq!(stats.short_gaps.load(Relaxed), 0);
            assert_eq!(stats.dropped_frames.load(Relaxed), 0);
            assert!(largest_step < 0.030, "波形の飛び {largest_step} ({ppm}ppm)");
            let measured = ppm_sum / last_five_minutes as f64;
            assert!(
                (measured - ppm).abs() < 10.0,
                "推定 {measured} / 実際 {ppm}"
            );
        }
    }

    #[test]
    fn short_gap_and_pause_are_counted_separately() {
        let (mut writer, mut track) = input_pair(20.0);
        let mut device = Device::new(0.0);
        let mut out = [0.0; BLOCK_SAMPLES];
        let mut run = |blocks: usize, feed: bool| {
            for _ in 0..blocks {
                if feed {
                    device.advance(&mut writer);
                }
                track.read_block(&mut out);
            }
            let stats = track.stats();
            (
                stats.short_gaps.load(Relaxed),
                stats.idle_gaps.load(Relaxed),
            )
        };
        assert_eq!(run(400, true), (0, 0));
        run(20, false); // 0.1秒の途切れ
        assert_eq!(run(400, true), (1, 0));
        run(1000, false); // 5秒の一時停止
        assert_eq!(run(400, true), (1, 1));
    }

    #[test]
    fn bursty_device_stops_glitching_after_a_few_adjustments() {
        let (mut writer, mut track) = input_pair(20.0);
        let mut out = [0.0; BLOCK_SAMPLES];
        let burst = vec![0.1; 1920 * 2]; // 40ms分がまとめて届く
        let mut gaps = Vec::new();
        for block in 0..200 * 120 {
            if block % 8 == 0 {
                writer.push(&burst);
            }
            track.read_block(&mut out);
            if block % (200 * 60) == 0 {
                gaps.push(track.stats().short_gaps.load(Relaxed));
            }
        }
        gaps.push(track.stats().short_gaps.load(Relaxed));
        assert!(gaps[1] <= 5, "調整中の音切れ {gaps:?}");
        assert_eq!(gaps[1], gaps[2], "後半の1分は音切れなし");
        assert!(track.target <= TrackInput::TARGET_MAX);
    }

    #[test]
    fn single_gap_when_music_starts_does_not_add_latency() {
        let (mut writer, mut track) = input_pair(20.0);
        let mut device = Device::new(0.0);
        let mut out = [0.0; BLOCK_SAMPLES];
        let mut run = |track: &mut TrackInput, blocks: usize, feed: bool| {
            for _ in 0..blocks {
                if feed {
                    device.advance(&mut writer);
                }
                track.read_block(&mut out);
            }
        };
        let second = 200;
        // 実機で起きた並び: つなぎ直し → 30秒間の無音 → 鳴り始めに1回途切れる
        track.stats().reconnected.store(true, Relaxed);
        run(&mut track, 30 * second, true);
        run(&mut track, 20, false);
        run(&mut track, 120 * second, true);
        assert_eq!(track.stats().short_gaps.load(Relaxed), 1);
        assert_eq!(track.target, 960);
        assert!((track.controller.average() - 960.0).abs() < 240.0);

        // 1分以内に続けて途切れたら増やし、つなぎ直したら戻す
        run(&mut track, 20, false);
        run(&mut track, 10 * second, true);
        run(&mut track, 20, false);
        run(&mut track, 10 * second, true);
        assert_eq!(track.target, 1440);
        track.stats().reconnected.store(true, Relaxed);
        run(&mut track, second, true);
        assert_eq!(track.target, 960);
    }

    #[test]
    fn backlog_is_dropped_instead_of_becoming_latency() {
        let (mut writer, mut track) = input_pair(20.0);
        let mut out = [0.0; BLOCK_SAMPLES];

        // 開始前に60ms溜まっていた場合。エラーではないので数えない
        writer.push(&vec![0.1; 2880 * 2]);
        track.read_block(&mut out);
        assert!(track.fill() <= track.target);
        assert_eq!(track.stats().dropped_frames.load(Relaxed), 0);

        writer.push(&vec![0.1; 48_000]); // 0.5秒分が一度に届く
        track.read_block(&mut out);
        assert!(track.fill() <= track.target);
        assert!(track.stats().dropped_frames.load(Relaxed) > 20_000);
    }
}
