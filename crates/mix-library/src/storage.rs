use std::fs;
use std::io::Write;
use std::path::Path;

use serde::Serialize;
use serde::de::DeserializeOwned;

/// 一時ファイルに書いてから置き換える。途中で電源が切れても、前の内容が残る。
pub fn save<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    let temporary = path.with_extension("tmp");
    let write = || {
        let mut file = fs::File::create(&temporary)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        fs::rename(&temporary, path)
    };
    write().map_err(|e| format!("保存できませんでした: {e}"))
}

pub enum Loaded<T> {
    /// まだファイルがない(初回)
    Missing,
    Ok(T),
    /// 壊れていたので、別名にして残した
    Broken,
}

pub fn load<T: DeserializeOwned>(path: &Path) -> Result<Loaded<T>, String> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Loaded::Missing),
        Err(e) if e.kind() == std::io::ErrorKind::InvalidData => String::new(),
        // 読めないだけのファイルを上書きして消さないよう、起動を止める
        Err(e) => return Err(format!("{} を読めません: {e}", path.display())),
    };
    match serde_json::from_str(&text) {
        Ok(value) => Ok(Loaded::Ok(value)),
        Err(_) => {
            fs::rename(path, path.with_extension("broken.json"))
                .map_err(|e| format!("壊れたファイルを退避できません: {e}"))?;
            Ok(Loaded::Broken)
        }
    }
}
