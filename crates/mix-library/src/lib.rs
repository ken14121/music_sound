//! 設定と効果音の保存。すべて利用者のPCの中だけに置く。

mod journal;
mod library;
mod settings;
mod storage;

pub use journal::Journal;
pub use library::{Library, Rights, SfxEntry, StreamingUse};
pub use settings::{AppSettings, GlobalAction, MusicBrowser};
