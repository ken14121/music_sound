//! OSに依存しない音声処理。
//!
//! 内部形式は 48kHz / f32 / ステレオ(LRLR…)で固定する。
//! `process` 系の関数は音声スレッドから呼ぶため、メモリ確保とロックをしない。

mod analysis;
mod drift;
mod dynamics;
mod input;

pub use analysis::{burst_onset, first_above, goertzel_amplitude, last_above};
pub use drift::DriftController;
pub use dynamics::{Delay, Gate, Limiter};
pub use input::{InputStats, InputWriter, TrackInput, input_pair};

pub const SAMPLE_RATE: u32 = 48_000;
pub const CHANNELS: usize = 2;
/// 1回に処理するフレーム数(5ms)
pub const BLOCK_FRAMES: usize = 240;
pub const BLOCK_SAMPLES: usize = BLOCK_FRAMES * CHANNELS;

pub fn db_to_gain(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

pub fn gain_to_db(gain: f32) -> f32 {
    20.0 * gain.max(1e-9).log10()
}

pub fn frames_to_ms(frames: f64) -> f64 {
    frames * 1000.0 / SAMPLE_RATE as f64
}
