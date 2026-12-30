//! 音声エンジン。画面からは [`Engine`] だけを使う。
//!
//! 音の処理(`mixer`、`sfx`、`decode`)はOSに依存せず、Linuxでもテストできる。

pub mod apps;
pub mod decode;
mod mixer;
mod settings;
mod sfx;
mod shortcut;

#[cfg(windows)]
mod engine;

pub use mixer::{MixCommand, Mixer, MixerHandle, MixerParts, RecordingState};
pub use settings::{Action, EngineSettings, MixSettings, TargetSetting};
pub use sfx::{Clip, Repeat, SfxSource};
pub use shortcut::Shortcut;

#[cfg(windows)]
pub use engine::*;
