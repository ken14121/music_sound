//! 録音と再生。どちらも専用スレッドで、`stop` が立つまで戻らない。

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};

use wasapi::{AudioClient, Direction, SampleType, StreamMode, WasapiError, WaveFormat};

use crate::system::{now_100ns, use_audio_priority};
use crate::{Context, Result, device};

const SAMPLE_RATE: usize = 48_000;
const FRAME_BYTES: usize = 8;

#[derive(Clone, PartialEq, Debug)]
pub enum Source {
    /// 録音機器の番号
    Device(String),
    /// プロセスとその子孫が出す音
    ProcessTree(u32),
}

/// 1回に届いた音
pub struct Packet<'a> {
    /// LRLR…
    pub samples: &'a [f32],
    /// アプリが受け取った時刻(100ナノ秒)
    pub arrived: u64,
    /// 機器が記録した先頭フレームの時刻。信用できない場合は `None`
    pub recorded: Option<u64>,
    /// 機器側で音が抜けた
    pub discontinuity: bool,
}

fn format() -> WaveFormat {
    WaveFormat::new(32, 32, SampleType::Float, SAMPLE_RATE, 2, None)
}

/// 録音する。パケットごとに `sink` を呼ぶ。
pub fn capture(source: &Source, stop: &AtomicBool, mut sink: impl FnMut(Packet)) -> Result<()> {
    device::init_com()?;
    use_audio_priority();
    let mut client = match source {
        Source::Device(id) => device::open(id)?
            .get_iaudioclient()
            .context("録音機器を開けません")?,
        Source::ProcessTree(pid) => {
            crate::system::require_process_loopback()?;
            // 第2引数は必ずtrue。falseは「対象以外の全部」になり、友人の声が混ざる
            AudioClient::new_application_loopback_client(*pid, true)
                .context("プロセス単位の取り込みを開始できません")?
        }
    };
    let mode = StreamMode::EventsShared {
        autoconvert: true,
        buffer_duration_hns: 0,
    };
    client
        .initialize_client(&format(), Direction::Capture, mode, None)
        .context("録音の設定に失敗しました")?;
    let event = client
        .set_get_eventhandle()
        .context("録音の設定に失敗しました")?;
    let reader = client
        .get_audiocaptureclient()
        .context("録音の設定に失敗しました")?;
    client.start_stream().context("録音を開始できません")?;

    // プロセス単位の取り込みでは、バッファの大きさを問い合わせられない。1秒分を用意する
    let mut bytes = vec![0u8; SAMPLE_RATE * FRAME_BYTES];
    let mut samples = vec![0f32; SAMPLE_RATE * 2];
    while !stop.load(Relaxed) {
        // 音が出ていないと届かないことがある。時間切れは異常ではない
        let _ = event.wait_for_event(100);
        while reader
            .get_next_packet_size()
            .context("録音が止まりました")?
            .unwrap_or(0)
            > 0
        {
            let (frames, info) = reader
                .read_from_device(&mut bytes)
                .context("録音が止まりました")?;
            let len = frames as usize * 2;
            for (sample, raw) in samples.iter_mut().zip(bytes[..len * 4].chunks_exact(4)) {
                *sample = f32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
            }
            sink(Packet {
                samples: &samples[..len],
                arrived: now_100ns(),
                recorded: (!info.flags.timestamp_error && info.timestamp > 0)
                    .then_some(info.timestamp),
                discontinuity: info.flags.data_discontinuity,
            });
        }
    }
    let _ = client.stop_stream();
    Ok(())
}

#[derive(Default)]
pub struct RenderStats {
    /// 先渡しした量より長く書き込めず、確実に音が途切れた回数
    pub underruns: AtomicU32,
    /// 書き込む直前に空だったが、途切れたとは限らない回数
    pub near_misses: AtomicU32,
    /// 書き込みの間隔の最大(100ナノ秒)
    pub longest_wait: AtomicU64,
    /// 書き込んだ直後のバッファ残量(フレーム)の合計と回数
    pub queued_sum: AtomicU64,
    pub queued_count: AtomicU64,
    pub mmcss: AtomicBool,
}

impl RenderStats {
    pub fn average_queued_frames(&self) -> f64 {
        self.queued_sum.load(Relaxed) as f64 / self.queued_count.load(Relaxed).max(1) as f64
    }
}

/// 再生する。`fill` は `block_frames` フレームずつ呼ばれる。
/// `queue_ms` は、再生機器に先渡ししておく量。
pub fn render(
    device_id: &str,
    queue_ms: usize,
    block_frames: usize,
    stats: &RenderStats,
    stop: &AtomicBool,
    mut fill: impl FnMut(&mut [f32]),
) -> Result<()> {
    device::init_com()?;
    stats.mmcss.store(use_audio_priority(), Relaxed);
    let mut client = device::open(device_id)?
        .get_iaudioclient()
        .context("再生機器を開けません")?;
    let mode = StreamMode::EventsShared {
        autoconvert: true,
        buffer_duration_hns: (queue_ms as i64 + 20) * 10_000,
    };
    client
        .initialize_client(&format(), Direction::Render, mode, None)
        .context("再生の設定に失敗しました")?;
    let event = client
        .set_get_eventhandle()
        .context("再生の設定に失敗しました")?;
    let writer = client
        .get_audiorenderclient()
        .context("再生の設定に失敗しました")?;
    let capacity = client
        .get_buffer_size()
        .context("再生の設定に失敗しました")? as usize;
    let target = (queue_ms * SAMPLE_RATE / 1000).min(capacity);
    if target < block_frames {
        return Err(format!("再生バッファが小さすぎます({capacity}フレーム)"));
    }

    // 1周期分しか先渡ししない設定では、毎回空になるのが普通
    let period = SAMPLE_RATE / 100;
    let mut samples = vec![0f32; block_frames * 2];
    let mut bytes = vec![0u8; block_frames * FRAME_BYTES];
    let (mut written_at, mut written_frames) = (0u64, 0usize);
    let mut started = false;
    let mut silent_waits = 0;
    while !stop.load(Relaxed) {
        let mut queued = client.get_current_padding().context("再生が止まりました")? as usize;
        let now = now_100ns();
        if started {
            let waited = now - written_at;
            stats.longest_wait.fetch_max(waited, Relaxed);
            // 再生側は1周期分を先に持っていくので、空になってから1周期までは途切れたと言い切れない
            let covered = (written_frames + period) as u64 * 10_000_000 / SAMPLE_RATE as u64;
            if queued == 0 && waited > covered {
                stats.underruns.fetch_add(1, Relaxed);
            } else if queued == 0 && target > period {
                stats.near_misses.fetch_add(1, Relaxed);
            }
        }
        while queued + block_frames <= target {
            fill(&mut samples);
            for (raw, sample) in bytes.chunks_exact_mut(4).zip(&samples) {
                raw.copy_from_slice(&sample.to_le_bytes());
            }
            writer
                .write_to_device(&bytes, None)
                .context("再生が止まりました")?;
            queued += block_frames;
        }
        (written_at, written_frames) = (now, queued);
        stats.queued_sum.fetch_add(queued as u64, Relaxed);
        stats.queued_count.fetch_add(1, Relaxed);
        if !started {
            client.start_stream().context("再生を開始できません")?;
            started = true;
        }
        match event.wait_for_event(1000) {
            Ok(()) => silent_waits = 0,
            Err(WasapiError::EventTimeout) => {
                silent_waits += 1;
                if silent_waits == 5 {
                    return Err("再生機器が5秒間応答しません".into());
                }
            }
            Err(e) => return Err(format!("再生が止まりました: {e}")),
        }
    }
    let _ = client.stop_stream();
    Ok(())
}
