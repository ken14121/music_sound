use crate::{BLOCK_FRAMES, SAMPLE_RATE};

/// リングバッファの残量を目標値に保つPI制御。
///
/// 残量が増え続けるのは入力側の時計が速いとき。そのぶん入力を速く消費する。
/// `update` が返す値は「入力の消費速度を何ppm上げるか」。
pub struct DriftController {
    target: f64,
    average: f64,
    integral: f64,
    ppm: f64,
}

impl DriftController {
    pub const MAX_PPM: f64 = 500.0;
    /// 残量は、パケットの到着のたびに数百フレーム上下する。それをならす時定数(秒)
    const SMOOTHING_SECONDS: f64 = 1.0;
    // 1ppmは毎秒0.048フレーム。応答がおよそ40秒で、振動しない組み合わせにしてある。
    // 速くすると、パケット(10ms)と処理(5ms)の位相ずれによる残量の見かけの揺れを追ってしまう。
    const KP: f64 = 1.0;
    const KI: f64 = 0.01;

    pub fn new(target_frames: f64) -> Self {
        Self {
            target: target_frames,
            average: target_frames,
            integral: 0.0,
            ppm: 0.0,
        }
    }

    /// 1ブロックごとに呼ぶ。
    pub fn update(&mut self, fill_frames: f64) -> f64 {
        let dt = BLOCK_FRAMES as f64 / SAMPLE_RATE as f64;
        self.average += (fill_frames - self.average) * (dt / Self::SMOOTHING_SECONDS);
        let error = self.average - self.target;
        let proposed = self.integral + error * Self::KI * dt;
        let ppm = error * Self::KP + proposed;
        // 上限に張り付いている間は積分を進めない(戻りが遅れるのを防ぐ)
        if ppm.abs() < Self::MAX_PPM {
            self.integral = proposed;
        }
        self.ppm = ppm.clamp(-Self::MAX_PPM, Self::MAX_PPM);
        self.ppm
    }

    /// 音が途切れて溜め直した後に呼ぶ。推定済みの時計のずれは残す。
    pub fn restart(&mut self) {
        self.average = self.target;
        self.ppm = self.integral;
    }

    pub fn set_target(&mut self, frames: f64) {
        self.target = frames;
    }

    pub fn ppm(&self) -> f64 {
        self.ppm
    }

    pub fn average(&self) -> f64 {
        self.average
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 入力側の時計が `drift_ppm` だけずれた機器を模擬し、残量の推移を返す。
    fn simulate(drift_ppm: f64, seconds: usize) -> Vec<f64> {
        let target = 960.0;
        let packet = 480.0;
        let mut controller = DriftController::new(target);
        let (mut fill, mut pending) = (target, 0.0);
        let mut averages = Vec::new();
        let blocks_per_second = SAMPLE_RATE as usize / BLOCK_FRAMES;
        for block in 0..seconds * blocks_per_second {
            pending += BLOCK_FRAMES as f64 * (1.0 + drift_ppm * 1e-6);
            if pending >= packet {
                pending -= packet;
                fill += packet;
            }
            let ppm = controller.update(fill);
            fill -= BLOCK_FRAMES as f64 * (1.0 + ppm * 1e-6);
            assert!(fill > 0.0, "{block}ブロック目で枯渇 ({drift_ppm}ppm)");
            if block % blocks_per_second == 0 {
                averages.push(controller.average());
            }
        }
        averages
    }

    #[test]
    fn two_hours_of_clock_drift_does_not_accumulate_latency() {
        for drift in [-300.0, -100.0, 0.0, 100.0, 300.0] {
            let averages = simulate(drift, 2 * 60 * 60);
            // 時計のずれを学習し終える10分後から見る(枯渇しないことは全区間で確認済み)
            let settled = &averages[600..];
            let min = settled.iter().cloned().fold(f64::MAX, f64::min);
            let max = settled.iter().cloned().fold(f64::MIN, f64::max);
            // 残量は位相ずれで周期的に揺れるが、幅は5ms未満で、増えも減りもしない
            assert!(max - min < 240.0, "{drift}ppm: {min}〜{max}");
            let mean = |part: &[f64]| part.iter().sum::<f64>() / part.len() as f64;
            let early = mean(&settled[..600]);
            let late = mean(&settled[settled.len() - 600..]);
            assert!((late - early).abs() < 5.0, "{drift}ppm: {early} → {late}");
        }
    }
}
