use crate::{CHANNELS, SAMPLE_RATE};

/// 送出のON/OFF。雑音が出ないように短く直線でつなぐ。
pub struct Gate {
    level: f32,
    step: f32,
}

impl Gate {
    pub const FADE_MS: u32 = 20;

    /// 必ず閉じた状態から始まる。
    pub fn closed() -> Self {
        Self {
            level: 0.0,
            step: 1000.0 / (Self::FADE_MS * SAMPLE_RATE) as f32,
        }
    }

    pub fn process(&mut self, buffer: &mut [f32], open: bool) {
        let target = if open { 1.0 } else { 0.0 };
        for frame in buffer.chunks_exact_mut(CHANNELS) {
            if self.level < target {
                self.level = (self.level + self.step).min(target);
            } else if self.level > target {
                self.level = (self.level - self.step).max(target);
            }
            for sample in frame {
                *sample *= self.level;
            }
        }
    }

    pub fn is_silent(&self) -> bool {
        self.level == 0.0
    }
}

/// 固定の遅延。マイクより早く届くブラウザの音を、マイクに合わせるために使う。
pub struct Delay {
    buffer: Vec<[f32; CHANNELS]>,
    position: usize,
}

impl Delay {
    pub fn new(ms: f64) -> Self {
        let frames = (ms.max(0.0) * SAMPLE_RATE as f64 / 1000.0).round() as usize;
        Self {
            buffer: vec![[0.0; CHANNELS]; frames],
            position: 0,
        }
    }

    pub fn process(&mut self, buffer: &mut [f32]) {
        if self.buffer.is_empty() {
            return;
        }
        for frame in buffer.chunks_exact_mut(CHANNELS) {
            frame.swap_with_slice(&mut self.buffer[self.position]);
            self.position = (self.position + 1) % self.buffer.len();
        }
    }
}

/// 先読み式のピークリミッター(左右連動)。
///
/// 先読み区間の最小ゲインを移動平均するので、ピークが出てくる時点では
/// ゲインが必ず必要な値以下まで下がっている。
pub struct Limiter {
    ceiling: f32,
    release: f32,
    delay: [[f32; CHANNELS]; Self::LOOKAHEAD],
    required: [f32; Self::LOOKAHEAD],
    envelope: [f32; Self::LOOKAHEAD],
    position: usize,
    current: f32,
}

impl Limiter {
    /// 先読み(3ms)。そのまま遅延になる。
    pub const LOOKAHEAD: usize = 144;
    const RELEASE_MS: f32 = 100.0;

    pub fn new(ceiling_db: f32) -> Self {
        Self {
            ceiling: crate::db_to_gain(ceiling_db),
            release: 1.0 - (-1000.0 / (Self::RELEASE_MS * SAMPLE_RATE as f32)).exp(),
            delay: [[0.0; CHANNELS]; Self::LOOKAHEAD],
            required: [1.0; Self::LOOKAHEAD],
            envelope: [1.0; Self::LOOKAHEAD],
            position: 0,
            current: 1.0,
        }
    }

    pub fn set_ceiling_db(&mut self, ceiling_db: f32) {
        self.ceiling = crate::db_to_gain(ceiling_db);
    }

    pub fn process(&mut self, buffer: &mut [f32]) {
        for frame in buffer.chunks_exact_mut(CHANNELS) {
            for sample in frame.iter_mut() {
                // 壊れた値(NaNや無限大)は、以後の計算を壊すので無音にする
                if !sample.is_finite() {
                    *sample = 0.0;
                }
            }
            let peak = frame.iter().fold(0f32, |peak, s| peak.max(s.abs()));
            let p = self.position;
            self.required[p] = if peak > self.ceiling {
                self.ceiling / peak
            } else {
                1.0
            };
            let hold = self.required.iter().cloned().fold(1.0, f32::min);
            self.current = if hold < self.current {
                hold
            } else {
                self.current + (hold - self.current) * self.release
            };
            self.envelope[p] = self.current;
            let gain = self.envelope.iter().sum::<f32>() / Self::LOOKAHEAD as f32;

            let next = (p + 1) % Self::LOOKAHEAD;
            let mut incoming = [0.0; CHANNELS];
            incoming.copy_from_slice(frame);
            self.delay[p] = incoming;
            for (sample, delayed) in frame.iter_mut().zip(self.delay[next]) {
                // clampは丸め誤差のため。ここで波形を削ることは通常ない
                *sample = (delayed * gain).clamp(-self.ceiling, self.ceiling);
            }
            self.position = next;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db_to_gain;

    fn sine(amplitude: f32, hz: f32, frames: usize) -> Vec<f32> {
        (0..frames)
            .flat_map(|n| {
                let phase = std::f32::consts::TAU * hz * n as f32 / SAMPLE_RATE as f32;
                [amplitude * phase.sin(); 2]
            })
            .collect()
    }

    #[test]
    fn gate_starts_closed_and_fades_within_20ms() {
        let mut gate = Gate::closed();
        let mut buffer = vec![1.0; 4800];
        gate.process(&mut buffer, false);
        assert!(buffer.iter().all(|s| *s == 0.0));

        let mut buffer = vec![1.0; 4800];
        gate.process(&mut buffer, true);
        assert!(buffer.windows(4).all(|w| (w[0] - w[2]).abs() < 0.0011));
        assert!(buffer[962 * 2] > 0.9999);

        let mut buffer = vec![1.0; 4800];
        gate.process(&mut buffer, false);
        assert!(buffer[962 * 2] == 0.0 && gate.is_silent());
    }

    #[test]
    fn delay_shifts_by_the_requested_time() {
        let original = sine(0.5, 440.0, 9600);
        let mut signal = original.clone();
        let mut delay = Delay::new(84.0);
        for block in signal.chunks_mut(480) {
            delay.process(block);
        }
        let shift = 4032 * CHANNELS; // 84ms
        assert!(signal[..shift].iter().all(|s| *s == 0.0));
        assert_eq!(signal[shift..], original[..original.len() - shift]);

        let mut untouched = original.clone();
        Delay::new(0.0).process(&mut untouched);
        assert_eq!(untouched, original);
    }

    #[test]
    fn limiter_never_exceeds_ceiling_without_hard_clipping() {
        let ceiling = db_to_gain(-3.0);
        // 小さい音の途中に突然の爆音、最後に1サンプルだけの突出
        let mut signal = sine(0.1, 440.0, 9600);
        signal.extend(sine(8.0, 997.0, 9600));
        signal.extend(sine(0.1, 440.0, 9600));
        signal[52_000] = 50.0;
        let mut limiter = Limiter::new(-3.0);
        limiter.process(&mut signal);
        assert!(signal.iter().all(|s| s.abs() <= ceiling));
        // 波形を平らに削っていれば、上限ちょうどの値が続く
        let flat = signal
            .chunks(2)
            .collect::<Vec<_>>()
            .windows(3)
            .filter(|w| w.iter().all(|f| f[0].abs() >= ceiling * 0.99999))
            .count();
        assert_eq!(flat, 0);
    }

    #[test]
    fn limiter_leaves_quiet_sound_untouched() {
        let original = sine(0.5, 440.0, 4800);
        let mut signal = original.clone();
        Limiter::new(-3.0).process(&mut signal);
        let delay = (Limiter::LOOKAHEAD - 1) * CHANNELS;
        for (out, expected) in signal[delay..].iter().zip(&original) {
            assert!((out - expected).abs() < 1e-5);
        }
    }

    #[test]
    fn limiter_recovers_from_broken_samples() {
        let mut signal = sine(0.5, 440.0, 4800);
        signal[100] = f32::NAN;
        signal[200] = f32::INFINITY;
        Limiter::new(-3.0).process(&mut signal);
        assert!(signal.iter().all(|s| s.is_finite()));
        assert!(signal[4000..].iter().any(|s| s.abs() > 0.4));
    }
}
