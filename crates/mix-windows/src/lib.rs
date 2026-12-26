//! Windowsに依存する処理。ほかのOSでは空になる。
#![cfg(windows)]

pub mod browser;
pub mod device;
pub mod hotkey;
pub mod process;
pub mod stream;
pub mod system;

/// 検証段階では、原因を日本語でそのまま表示できれば足りるので文字列にしている。
pub type Result<T> = std::result::Result<T, String>;

trait Context<T> {
    fn context(self, what: &str) -> Result<T>;
}

impl<T, E: std::fmt::Display> Context<T> for std::result::Result<T, E> {
    fn context(self, what: &str) -> Result<T> {
        self.map_err(|e| format!("{what}: {e}"))
    }
}

fn wide(text: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    text.as_ref().encode_wide().chain([0]).collect()
}
