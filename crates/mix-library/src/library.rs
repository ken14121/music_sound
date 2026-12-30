use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use mix_engine::decode::{self, EXTENSIONS};
use mix_engine::{Repeat, SfxSource, Shortcut};
use serde::{Deserialize, Serialize};

use crate::storage::{self, Loaded};

/// 配信で使ってよいか。確かめるまでは「不明」で、配信中モードでは「不可」と同じに扱う。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StreamingUse {
    #[default]
    Unknown,
    Allowed,
    Forbidden,
}

/// 音源の権利の記録
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Rights {
    pub source_url: String,
    pub author: String,
    pub acquired_on: String,
    pub license: String,
    pub credit: String,
    pub streaming: StreamingUse,
    pub memo: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SfxEntry {
    pub id: String,
    pub name: String,
    /// `sfx` フォルダーの中のファイル名
    pub file: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub seconds: f64,
    pub lufs: f32,
    #[serde(default = "yes")]
    pub normalize: bool,
    #[serde(default)]
    pub gain_db: f32,
    #[serde(default)]
    pub repeat: Repeat,
    #[serde(default)]
    pub hotkey: Option<Shortcut>,
    #[serde(default)]
    pub rights: Rights,
}

fn yes() -> bool {
    true
}

pub struct Library {
    folder: PathBuf,
    entries: Vec<SfxEntry>,
}

impl Library {
    /// (ライブラリ, 壊れていて空から始めたか)
    pub fn load(folder: &Path) -> Result<(Self, bool), String> {
        fs::create_dir_all(folder.join("sfx"))
            .map_err(|e| format!("効果音のフォルダーを作れません: {e}"))?;
        let (entries, broken) = match storage::load(&folder.join("library.json"))? {
            Loaded::Missing => (Vec::new(), false),
            Loaded::Broken => (Vec::new(), true),
            Loaded::Ok(entries) => (entries, false),
        };
        let library = Self {
            folder: folder.to_owned(),
            entries,
        };
        Ok((library, broken))
    }

    pub fn entries(&self) -> &[SfxEntry] {
        &self.entries
    }

    pub fn get(&self, id: &str) -> Option<&SfxEntry> {
        self.entries.iter().find(|e| e.id == id)
    }

    /// ファイルを調べて、アプリのフォルダーへ写す。元のファイルは変えない。
    /// 時間がかかるので、ライブラリを借りずに呼べるようにしてある。
    pub fn import(folder: &Path, original: &Path) -> Result<SfxEntry, String> {
        let extension = original
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if !EXTENSIONS.contains(&extension.as_str()) {
            return Err("対応していない形式です(WAV、MP3、FLAC、OGG)".into());
        }
        let measured = decode::measure(original)?;
        let id = new_id();
        let file = format!("{id}.{extension}");
        fs::copy(original, folder.join("sfx").join(&file))
            .map_err(|e| format!("コピーできませんでした: {e}"))?;
        Ok(SfxEntry {
            id,
            name: original
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default(),
            file,
            category: String::new(),
            tags: Vec::new(),
            seconds: measured.seconds,
            lufs: measured.lufs,
            normalize: true,
            gain_db: 0.0,
            repeat: Repeat::default(),
            hotkey: None,
            rights: Rights::default(),
        })
    }

    pub fn add(&mut self, entry: SfxEntry) -> Result<(), String> {
        self.change(|entries| entries.push(entry))
    }

    /// 編集した内容を保存する。ファイルや測定値は、画面からは変えさせない。
    pub fn update(&mut self, mut edited: SfxEntry) -> Result<SfxEntry, String> {
        let current = self.get(&edited.id).ok_or("この効果音は見つかりません")?;
        edited.file = current.file.clone();
        edited.seconds = current.seconds;
        edited.lufs = current.lufs;
        edited.name = edited.name.trim().to_owned();
        if edited.name.is_empty() {
            return Err("名前を入力してください".into());
        }
        if !edited.gain_db.is_finite() {
            edited.gain_db = 0.0;
        }
        let saved = edited.clone();
        self.change(|entries| {
            if let Some(entry) = entries.iter_mut().find(|e| e.id == edited.id) {
                *entry = edited;
            }
        })?;
        Ok(saved)
    }

    /// 一覧から外し、アプリのフォルダーに写したファイルを消す。元のファイルは残る。
    pub fn remove(&mut self, id: &str) -> Result<(), String> {
        let path = self.path(self.get(id).ok_or("この効果音は見つかりません")?);
        self.change(|entries| entries.retain(|e| e.id != id))?;
        let _ = fs::remove_file(path);
        Ok(())
    }

    pub fn source(&self, entry: &SfxEntry) -> SfxSource {
        SfxSource {
            id: entry.id.clone(),
            name: entry.name.clone(),
            path: self.path(entry),
            lufs: entry.lufs,
            normalize: entry.normalize,
            gain_db: entry.gain_db,
            repeat: entry.repeat,
        }
    }

    fn path(&self, entry: &SfxEntry) -> PathBuf {
        // 手で書き換えられても、フォルダーの外を指さないようにする
        let name = Path::new(&entry.file).file_name().unwrap_or_default();
        self.folder.join("sfx").join(name)
    }

    /// 保存に失敗したら、画面と食い違わないよう元に戻す。
    fn change(&mut self, edit: impl FnOnce(&mut Vec<SfxEntry>)) -> Result<(), String> {
        let before = self.entries.clone();
        edit(&mut self.entries);
        let result = storage::save(&self.folder.join("library.json"), &self.entries);
        if result.is_err() {
            self.entries = before;
        }
        result
    }
}

fn new_id() -> String {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    format!("{millis:x}-{:x}", COUNT.fetch_add(1, Relaxed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AppSettings;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("mix-library-{}-{name}", new_id()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn wav(&self, name: &str) -> PathBuf {
            let data: Vec<u8> = (0..4800)
                .flat_map(|n| (((n as f32 * 0.13).sin() * 8000.0) as i16).to_le_bytes())
                .collect();
            let mut wav = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0".to_vec();
            wav.extend(48_000u32.to_le_bytes());
            wav.extend(96_000u32.to_le_bytes());
            wav.extend([2, 0, 16, 0]);
            wav.extend(b"data");
            wav.extend((data.len() as u32).to_le_bytes());
            wav.extend(data);
            let size = (wav.len() as u32 - 8).to_le_bytes();
            wav[4..8].copy_from_slice(&size);
            let path = self.0.join(name);
            fs::write(&path, wav).unwrap();
            path
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn sound_survives_restart_and_original_file_is_never_touched() {
        let folder = Folder::new("round");
        let original = folder.wav("ドアの音.wav");
        let before = fs::read(&original).unwrap();
        let (mut library, _) = Library::load(&folder.0).unwrap();
        let mut entry = Library::import(&folder.0, &original).unwrap();
        assert_eq!(entry.name, "ドアの音");
        assert_eq!(entry.rights.streaming, StreamingUse::Unknown);
        library.add(entry.clone()).unwrap();

        entry.hotkey = Some("Ctrl+Alt+1".parse().unwrap());
        entry.rights.license = "CC BY 4.0".into();
        entry.file = "../../evil.wav".into();
        entry.lufs = 99.0;
        let saved = library.update(entry).unwrap();
        assert!(saved.file.ends_with(".wav") && !saved.file.contains(".."));
        assert!(saved.lufs < 0.0);

        let (mut library, broken) = Library::load(&folder.0).unwrap();
        assert!(!broken);
        assert_eq!(library.entries(), std::slice::from_ref(&saved));
        let copied = library.source(&saved).path;
        assert!(copied.is_file());
        library.remove(&saved.id).unwrap();
        assert!(!copied.exists());
        assert_eq!(fs::read(&original).unwrap(), before);
    }

    #[test]
    fn unsupported_and_broken_files_are_refused() {
        let folder = Folder::new("refuse");
        fs::create_dir_all(folder.0.join("sfx")).unwrap();
        for name in ["movie.mp4", "text.wav", "none"] {
            let path = folder.0.join(name);
            fs::write(&path, b"hello").unwrap();
            assert!(Library::import(&folder.0, &path).is_err(), "{name}");
        }
        assert_eq!(fs::read_dir(folder.0.join("sfx")).unwrap().count(), 0);
    }

    #[test]
    fn broken_settings_are_kept_aside_and_gate_state_is_never_stored() {
        let folder = Folder::new("settings");
        let (mut settings, broken) = AppSettings::load(&folder.0).unwrap();
        assert!(!broken);
        settings.mix.mic_db = 12.0;
        settings.mix.mic_muted = true;
        settings.save(&folder.0).unwrap();
        let text = fs::read_to_string(folder.0.join("settings.json")).unwrap();
        assert!(!text.contains("gate"));
        let (loaded, _) = AppSettings::load(&folder.0).unwrap();
        assert_eq!(loaded.mix.mic_db, 12.0);
        assert!(!loaded.mix.mic_muted, "ミュートは持ち越さない");

        // 新しい項目が増えても、古い設定を読める
        fs::write(folder.0.join("settings.json"), r#"{"lowLatency":true}"#).unwrap();
        let (loaded, broken) = AppSettings::load(&folder.0).unwrap();
        assert!(loaded.low_latency && !broken);

        fs::write(folder.0.join("settings.json"), "{ broken").unwrap();
        let (loaded, broken) = AppSettings::load(&folder.0).unwrap();
        assert!(broken);
        assert_eq!(loaded, AppSettings::default());
        assert!(folder.0.join("settings.broken.json").exists());
    }
}
