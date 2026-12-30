use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

/// 大きさに上限のある記録。音声、サイト名、窓の題名は書かないこと。
pub struct Journal {
    path: PathBuf,
    /// 新しいファイルの1行目
    header: &'static str,
    limit: u64,
    file: Option<File>,
    size: u64,
}

impl Journal {
    /// 1つ前の世代と合わせて、最大で `limit` の2倍になる。
    pub fn open(folder: &Path, name: &str, header: &'static str, limit: u64) -> Self {
        let _ = fs::create_dir_all(folder);
        let mut journal = Self {
            path: folder.join(name),
            header,
            limit,
            file: None,
            size: 0,
        };
        journal.reopen();
        journal
    }

    pub fn write(&mut self, line: &str) {
        if self.size > self.limit {
            self.file = None;
            let old = self.path.with_extension("old");
            let _ = fs::remove_file(&old);
            let _ = fs::rename(&self.path, old);
            self.reopen();
        }
        self.append(line);
    }

    fn reopen(&mut self) {
        // 記録できなくても、音は止めない
        self.file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .ok();
        self.size = fs::metadata(&self.path).map_or(0, |m| m.len());
        if self.size == 0 && !self.header.is_empty() {
            self.append(self.header);
        }
    }

    fn append(&mut self, line: &str) {
        if let Some(file) = &mut self.file
            && writeln!(file, "{line}").is_ok()
        {
            self.size += line.len() as u64 + 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_is_limited_and_header_is_repeated() {
        let folder = std::env::temp_dir().join(format!("mix-journal-{}", std::process::id()));
        let mut journal = Journal::open(&folder, "stats.csv", "a,b", 1000);
        for n in 0..1000 {
            journal.write(&format!("{n},123456789"));
        }
        let read = |name: &str| fs::read_to_string(folder.join(name)).unwrap();
        for name in ["stats.csv", "stats.old"] {
            let text = read(name);
            assert!(text.starts_with("a,b\n") && text.len() < 1100, "{name}");
        }
        assert!(read("stats.csv").ends_with("999,123456789\n"));
        let _ = fs::remove_dir_all(folder);
    }
}
