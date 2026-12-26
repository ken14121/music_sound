//! 音楽専用のブラウザを、普段と別のデータフォルダーで起動する。

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetWindowThreadProcessId, HWND_MESSAGE,
};
use windows::core::PCWSTR;

use crate::process::ProcessTable;
use crate::{Context, Result, wide};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Browser {
    Chrome,
    Edge,
}

impl Browser {
    pub fn exe(self) -> &'static str {
        match self {
            Browser::Chrome => "chrome.exe",
            Browser::Edge => "msedge.exe",
        }
    }

    /// インストール先。見つからなければ `None`
    pub fn path(self) -> Option<PathBuf> {
        let key = wide(format!(
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\{}",
            self.exe()
        ));
        for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
            let mut buffer = [0u16; 1024];
            let mut bytes = size_of_val(&buffer) as u32;
            let status = unsafe {
                RegGetValueW(
                    root,
                    PCWSTR(key.as_ptr()),
                    PCWSTR::null(),
                    RRF_RT_REG_SZ,
                    None,
                    Some(buffer.as_mut_ptr().cast()),
                    Some(&mut bytes),
                )
            };
            if status.is_ok() {
                let len = buffer.iter().position(|c| *c == 0).unwrap_or(0);
                let path = String::from_utf16_lossy(&buffer[..len]);
                let path = PathBuf::from(path.trim_matches('"'));
                if path.is_file() {
                    return Some(path);
                }
            }
        }
        None
    }

    /// 音楽専用のデータフォルダー
    pub fn profile_dir(self) -> Result<PathBuf> {
        let base = std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA がありません")?;
        let name = match self {
            Browser::Chrome => "chrome",
            Browser::Edge => "edge",
        };
        Ok(Path::new(&base)
            .join("music_sound-probe")
            .join("browser")
            .join(name))
    }

    /// 専用プロファイルで起動する。返すのは起動したプロセスの番号で、
    /// 既に動いていれば既存側に処理を渡してすぐ終了する。
    pub fn launch(self, page: &Path) -> Result<u32> {
        let exe = self
            .path()
            .ok_or_else(|| format!("{} が見つかりません", self.exe()))?;
        let profile = self.profile_dir()?;
        std::fs::create_dir_all(&profile).context("専用プロファイルを作れません")?;
        let mut data_dir = std::ffi::OsString::from("--user-data-dir=");
        data_dir.push(&profile);
        let child = Command::new(exe)
            .arg(data_dir)
            .args([
                "--no-first-run",
                "--no-default-browser-check",
                "--new-window",
            ])
            .arg(page)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("ブラウザを起動できません")?;
        Ok(child.id())
    }

    /// 専用プロファイルで動いているブラウザの親プロセス。
    ///
    /// Chromiumが二重起動の確認に使う、データフォルダー名を題名にした
    /// メッセージ専用の窓を探す。公開された仕様ではない。
    pub fn dedicated_pid(self) -> Result<Option<u32>> {
        let title = wide(self.profile_dir()?);
        let mut pid = 0;
        unsafe {
            let Ok(window) = FindWindowExW(
                Some(HWND_MESSAGE),
                None,
                PCWSTR::null(),
                PCWSTR(title.as_ptr()),
            ) else {
                return Ok(None);
            };
            GetWindowThreadProcessId(window, Some(&mut pid));
        }
        let table = ProcessTable::snapshot()?;
        // 題名が偶然同じ別アプリの窓を、取り込み対象にしない
        Ok(table
            .get(pid)
            .filter(|p| p.exe == self.exe())
            .map(|p| p.pid))
    }
}
