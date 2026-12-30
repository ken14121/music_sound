use crate::{BLOCK_FRAMES, CHANNELS, SAMPLE_RATE, db_to_gain};

/// ITU-R BS.1770 のK特性(48kHz用の係数)。人の耳の感じ方に合わせて重みを付ける。
#[derive(Clone, Default)]
struct KWeighting {
    shelf: [f64; 2],
    highpass: [f64; 2],
}

impl KWeighting {
    fn process(&mut self, input: f64) -> f64 {
        fn biquad(state: &mut [f64; 2], x: f64, b: [f64; 3], a: [f64; 2]) -> f64 {
            let y = b[0] * x + state[0];
            state[0] = b[1] * x - a[0] * y + state[1];
            state[1] = b[2] * x - a[1] * y;
            y
        }
        let shelved = biquad(
            &mut self.shelf,
            input,
            [1.53512485958697, -2.69169618940638, 1.19839281085285],
            [-1.69065929318241, 0.73248077421585],
        );
        biquad(
            &mut self.highpass,
            shelved,
            [1.0, -2.0, 1.0],
            [-1.99004745483398, 0.99007225036621],
        )
    }
}

/// 直近の「聞こえる大きさ」。音声スレッドで使えるよう、メモリを確保しない。
pub struct LoudnessMeter {
    filters: [KWeighting; CHANNELS],
    mean_square: f64,
    smoothing: f64,
}

impl LoudnessMeter {
    pub fn new(window_seconds: f64) -> Self {
        let block = BLOCK_FRAMES as f64 / SAMPLE_RATE as f64;
        Self {
            filters: Default::default(),
            mean_square: 0.0,
            smoothing: 1.0 - (-block / window_seconds).exp(),
        }
    }

    /// 重み付けした後のパワー。時間の平均はとらない。
    pub fn block_power(&mut self, block: &[f32]) -> f64 {
        let mut sum = 0.0;
        for frame in block.chunks_exact(CHANNELS) {
            for (filter, sample) in self.filters.iter_mut().zip(frame) {
                let sample = if sample.is_finite() { *sample } else { 0.0 };
                sum += filter.process(sample as f64).powi(2);
            }
        }
        sum / (block.len() / CHANNELS).max(1) as f64
    }

    pub fn process(&mut self, block: &[f32]) {
        let power = self.block_power(block);
        self.mean_square += (power - self.mean_square) * self.smoothing;
    }

    pub fn lufs(&self) -> f32 {
        (-0.691 + 10.0 * self.mean_square.max(1e-10).log10()) as f32
    }
}

/// 聞こえる大きさの上限。超えた分だけ下げる。持ち上げることはない。
pub struct LoudnessCap {
    meter: LoudnessMeter,
    gain: f32,
}

impl LoudnessCap {
    const WINDOW_SECONDS: f64 = 0.4;
    /// 下げるのは速く、戻すのはゆっくり(曲の強弱に合わせて音量が揺れるのを防ぐ)
    const ATTACK_SECONDS: f32 = 0.05;
    const RELEASE_SECONDS: f32 = 3.0;

    pub fn new() -> Self {
        Self {
            meter: LoudnessMeter::new(Self::WINDOW_SECONDS),
            gain: 1.0,
        }
    }

    pub fn process(&mut self, block: &mut [f32], cap_lufs: f32) {
        self.meter.process(block);
        let target = db_to_gain((cap_lufs - self.meter.lufs()).min(0.0));
        let seconds = if target < self.gain {
            Self::ATTACK_SECONDS
        } else {
            Self::RELEASE_SECONDS
        };
        let from = self.gain;
        self.gain = approach(self.gain, target, seconds);
        apply_ramp(block, from, self.gain);
    }

    /// 下げる前の大きさ
    pub fn input_lufs(&self) -> f32 {
        self.meter.lufs()
    }

    pub fn gain(&self) -> f32 {
        self.gain
    }
}

impl Default for LoudnessCap {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DuckingSettings {
    pub enabled: bool,
    /// 下げ幅(負の値)
    pub depth_db: f32,
    /// この大きさを超えたら声と見なす(LUFS)。やめる判定はこれより6dB低い
    pub threshold_lufs: f32,
}

/// 声が入っている間だけ、ブラウザの音を下げる。
pub struct Ducker {
    meter: LoudnessMeter,
    talking: bool,
    hold_blocks: u32,
    gain: f32,
}

impl Ducker {
    const ATTACK_SECONDS: f32 = 0.05;
    const RELEASE_SECONDS: f32 = 0.6;
    /// 言葉の切れ目で戻らないよう、0.4秒保つ
    const HOLD_BLOCKS: u32 = SAMPLE_RATE * 2 / 5 / BLOCK_FRAMES as u32;
    const HYSTERESIS_DB: f32 = 6.0;

    pub fn new() -> Self {
        Self {
            meter: LoudnessMeter::new(0.03),
            talking: false,
            hold_blocks: 0,
            gain: 1.0,
        }
    }

    pub fn process(&mut self, voice: &[f32], music: &mut [f32], settings: &DuckingSettings) {
        self.meter.process(voice);
        let level = self.meter.lufs();
        if level > settings.threshold_lufs {
            self.talking = true;
            self.hold_blocks = Self::HOLD_BLOCKS;
        } else if level < settings.threshold_lufs - Self::HYSTERESIS_DB {
            self.hold_blocks = self.hold_blocks.saturating_sub(1);
            self.talking &= self.hold_blocks > 0;
        }
        let target = if settings.enabled && self.talking {
            db_to_gain(settings.depth_db.min(0.0))
        } else {
            1.0
        };
        let seconds = if target < self.gain {
            Self::ATTACK_SECONDS
        } else {
            Self::RELEASE_SECONDS
        };
        let from = self.gain;
        // 指定の時間でほぼ目標に着くよう、時定数はその3分の1にする
        self.gain = approach(self.gain, target, seconds / 3.0);
        apply_ramp(music, from, self.gain);
    }

    pub fn is_ducking(&self) -> bool {
        self.gain < 0.9
    }
}

impl Default for Ducker {
    fn default() -> Self {
        Self::new()
    }
}

/// 音量を変えるときの雑音を防ぐ。
pub struct SmoothGain {
    gain: f32,
}

impl SmoothGain {
    pub fn new(gain: f32) -> Self {
        Self { gain }
    }

    pub fn process(&mut self, block: &mut [f32], target: f32) {
        let from = self.gain;
        self.gain = approach(self.gain, target, 0.01);
        apply_ramp(block, from, self.gain);
    }
}

fn approach(current: f32, target: f32, seconds: f32) -> f32 {
    let block = BLOCK_FRAMES as f32 / SAMPLE_RATE as f32;
    current + (target - current) * (1.0 - (-block / seconds).exp())
}

fn apply_ramp(block: &mut [f32], from: f32, to: f32) {
    let step = (to - from) / (block.len() / CHANNELS).max(1) as f32;
    let mut gain = from;
    for frame in block.chunks_exact_mut(CHANNELS) {
        gain += step;
        for sample in frame {
            *sample *= gain;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BLOCK_SAMPLES;

    struct Sine(usize);

    impl Sine {
        fn block(&mut self, hz: f32, amplitude: f32) -> [f32; BLOCK_SAMPLES] {
            let mut block = [0.0; BLOCK_SAMPLES];
            for frame in block.chunks_exact_mut(2) {
                let phase = std::f64::consts::TAU * hz as f64 * self.0 as f64 / 48_000.0;
                frame.fill(amplitude * phase.sin() as f32);
                self.0 += 1;
            }
            block
        }
    }

    fn peak(block: &[f32]) -> f32 {
        block.iter().fold(0.0, |peak, s| peak.max(s.abs()))
    }

    #[test]
    fn meter_agrees_with_reference_implementation() {
        for hz in [60.0, 440.0, 1000.0, 6000.0] {
            let mut ours = LoudnessMeter::new(0.4);
            let mut reference = ebur128::EbuR128::new(2, 48_000, ebur128::Mode::S).unwrap();
            let mut sine = Sine(0);
            for _ in 0..200 * 5 {
                let block = sine.block(hz, 0.2);
                ours.process(&block);
                reference.add_frames_f32(&block).unwrap();
            }
            let expected = reference.loudness_shortterm().unwrap() as f32;
            assert!(
                (ours.lufs() - expected).abs() < 0.2,
                "{hz}Hz: {} / {expected}",
                ours.lufs()
            );
        }
    }

    #[test]
    fn cap_lowers_loud_music_and_never_boosts_quiet_music() {
        let mut cap = LoudnessCap::new();
        let mut after = LoudnessMeter::new(0.4);
        let mut sine = Sine(0);
        for _ in 0..200 * 5 {
            let mut block = sine.block(1000.0, 0.9);
            cap.process(&mut block, -16.0);
            after.process(&block);
        }
        assert!((after.lufs() + 16.0).abs() < 0.5, "{}", after.lufs());

        let mut cap = LoudnessCap::new();
        for _ in 0..200 {
            let original = sine.block(1000.0, 0.01);
            let mut block = original;
            cap.process(&mut block, -16.0);
            assert_eq!(block, original);
        }
    }

    #[test]
    fn ducking_follows_speech_and_survives_pauses_between_words() {
        let settings = DuckingSettings {
            enabled: true,
            depth_db: -12.0,
            threshold_lufs: -45.0,
        };
        let mut ducker = Ducker::new();
        let (mut voice, mut music) = (Sine(0), Sine(0));
        let mut run = |blocks: usize, level: f32, settings: &DuckingSettings| {
            let mut last = 0.0;
            for _ in 0..blocks {
                let mut block = music.block(1000.0, 0.5);
                ducker.process(&voice.block(200.0, level), &mut block, settings);
                last = peak(&block);
            }
            last
        };
        assert!(
            (run(100, 0.0, &settings) - 0.5).abs() < 0.01,
            "黙っている間は下げない"
        );
        let ducked = 0.5 * db_to_gain(-12.0);
        assert!(
            (run(40, 0.1, &settings) - ducked).abs() < 0.02,
            "0.2秒以内に下がる"
        );
        assert!(
            (run(50, 0.0, &settings) - ducked).abs() < 0.02,
            "0.25秒の間は戻さない"
        );
        assert!(run(400, 0.0, &settings) > 0.49, "話し終えたら戻る");
        let off = DuckingSettings {
            enabled: false,
            ..settings
        };
        assert!(run(100, 0.1, &off) > 0.49, "OFFなら下げない");
    }
}
