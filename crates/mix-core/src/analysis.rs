//! 検証用の解析。音声スレッドからは呼ばない。

use std::f64::consts::TAU;

use crate::SAMPLE_RATE;

/// 指定した周波数の正弦波の振幅。`samples` はモノラル。
pub fn goertzel_amplitude(samples: &[f32], hz: f64, sample_rate: f64) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let n = samples.len() as f64;
    let (mut re, mut im, mut weight) = (0.0, 0.0, 0.0);
    for (i, sample) in samples.iter().enumerate() {
        // ハン窓。隣の合図音の漏れを抑える
        let window = 0.5 - 0.5 * (TAU * i as f64 / n).cos();
        let phase = TAU * hz * i as f64 / sample_rate;
        re += *sample as f64 * window * phase.cos();
        im -= *sample as f64 * window * phase.sin();
        weight += window;
    }
    (2.0 * re.hypot(im) / weight.max(1e-12)) as f32
}

/// 絶対値が最初に `threshold` を超える位置
pub fn first_above(samples: &[f32], threshold: f32) -> Option<usize> {
    samples.iter().position(|s| s.abs() > threshold)
}

/// 絶対値が最後に `threshold` を超える位置
pub fn last_above(samples: &[f32], threshold: f32) -> Option<usize> {
    samples.iter().rposition(|s| s.abs() > threshold)
}

/// 雑音の中から短い合図音の立ち上がりを探す。合図音がはっきりしなければ `None`。
///
/// 大きさの違う2つの経路を比べられるよう、それぞれの最大値の半分を越えた位置を使う。
pub fn burst_onset(samples: &[f32], hz: f64, sample_rate: f64) -> Option<usize> {
    let smoothing = 1.0 - (-1.0 / (0.002 * sample_rate)).exp();
    let (mut re, mut im) = (0.0, 0.0);
    let envelope: Vec<f64> = samples
        .iter()
        .enumerate()
        .map(|(i, sample)| {
            let phase = TAU * hz * i as f64 / sample_rate;
            re += (*sample as f64 * phase.cos() - re) * smoothing;
            im += (*sample as f64 * phase.sin() - im) * smoothing;
            re.hypot(im)
        })
        .collect();
    let (peak_at, peak) = envelope
        .iter()
        .cloned()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(&b.1))?;
    let mut sorted = envelope.clone();
    let middle = sorted.len() / 2;
    let median = *sorted.select_nth_unstable_by(middle, f64::total_cmp).1;
    // -80dBFS未満、または普段の大きさの6倍(約16dB)未満なら合図音と見なさない
    if peak < 5e-5 || peak < median * 6.0 {
        return None;
    }
    let below = envelope[..peak_at].iter().rposition(|e| *e < peak / 2.0)?;
    Some(below + 1)
}

/// 2秒ごとの合図音を使って、マイクの音がブラウザの音よりどれだけ遅いかを測る。
#[derive(Default)]
pub struct ClickOffset {
    mic: Vec<f32>,
    browser: Vec<f32>,
}

impl ClickOffset {
    /// 合図音の周波数。合図音のページと同じ値にする。
    pub const CLICK_HZ: f64 = 2003.0;
    /// マイク側を前後0.4秒の範囲で探す
    const SEARCH: usize = SAMPLE_RATE as usize * 2 / 5;
    /// 合図音の間隔(2秒)
    const HOP: usize = SAMPLE_RATE as usize * 2;

    /// 同じ長さのモノラルの音を加え、新しく測れたずれ(ミリ秒)を返す。プラスはマイクが遅い。
    pub fn push(&mut self, mic: &[f32], browser: &[f32]) -> Vec<f64> {
        self.mic.extend_from_slice(mic);
        self.browser.extend_from_slice(browser);
        let rate = SAMPLE_RATE as f64;
        let mut offsets = Vec::new();
        while self.browser.len() >= Self::HOP + 2 * Self::SEARCH {
            let window = &self.browser[Self::SEARCH..Self::SEARCH + Self::HOP];
            let offset = burst_onset(window, Self::CLICK_HZ, rate).and_then(|onset| {
                // windowの先頭はSEARCHずれているので、onsetがそのままマイク側の探し始めになる
                let nearby = &self.mic[onset..onset + 2 * Self::SEARCH];
                let found = burst_onset(nearby, Self::CLICK_HZ, rate)?;
                Some((found as f64 - Self::SEARCH as f64) * 1000.0 / rate)
            });
            offsets.extend(offset);
            self.browser.drain(..Self::HOP);
            self.mic.drain(..Self::HOP);
        }
        offsets
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f64, amplitude: f64, len: usize) -> Vec<f32> {
        (0..len)
            .map(|i| (amplitude * (TAU * hz * i as f64 / 48_000.0).sin()) as f32)
            .collect()
    }

    #[test]
    fn goertzel_separates_test_tones() {
        let loud = tone(997.0, 0.5, 24_000);
        assert!((goertzel_amplitude(&loud, 997.0, 48_000.0) - 0.5).abs() < 0.001);
        // もう一方の合図音には-100dB未満しか漏れない
        assert!(goertzel_amplitude(&loud, 1499.0, 48_000.0) < 0.5e-5);
    }

    #[test]
    fn onset_ignores_level_and_noise() {
        let mut seed = 1u32;
        let mut noise = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 16) as f32 / 65_536.0 - 0.5
        };
        let mut place = |at: usize, amplitude: f64, noise_level: f32| {
            let mut samples: Vec<f32> = (0..48_000).map(|_| noise() * noise_level).collect();
            for (i, s) in tone(2003.0, amplitude, 960).into_iter().enumerate() {
                samples[at + i] += s;
            }
            burst_onset(&samples, 2003.0, 48_000.0).unwrap() as i64
        };
        let browser = place(10_000, 0.5, 0.0);
        let microphone = place(11_440, 0.02, 0.01);
        // 30ms(1440フレーム)の差を1ms以内の誤差で測れる
        assert!((microphone - browser - 1440).abs() < 48);
        assert_eq!(burst_onset(&vec![0.0; 48_000], 2003.0, 48_000.0), None);
    }

    #[test]
    fn click_offset_is_measured_with_sign() {
        let track = |delay: isize, level: f32| -> Vec<f32> {
            let mut samples = vec![0.0; SAMPLE_RATE as usize * 11];
            for click in 0..5isize {
                let start = 30_000 + click * 96_000 + delay;
                for (i, s) in tone(ClickOffset::CLICK_HZ, 1.0, 960)
                    .into_iter()
                    .enumerate()
                {
                    samples[start as usize + i] = level * s;
                }
            }
            samples
        };
        for (delay, expected) in [(1200, 25.0), (-720, -15.0)] {
            let measured = ClickOffset::default().push(&track(delay, 0.02), &track(0, 0.3));
            assert!(measured.len() >= 4);
            assert!(
                measured.iter().all(|m| (m - expected).abs() < 1.0),
                "{measured:?}"
            );
        }
    }
}
