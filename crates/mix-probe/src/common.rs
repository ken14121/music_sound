use std::borrow::Borrow;
use std::fmt::Display;
use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{SystemTime, UNIX_EPOCH};

use mix_windows::Result;
use mix_windows::browser::Browser;
use mix_windows::device::{self, Session};
use mix_windows::hotkey::Hotkey;
use mix_windows::process::ProcessTable;
use mix_windows::stream::{self, Packet, Source};

/// 合図音の周波数。test-tones.html と同じ値にする。
pub const TONE_A: f64 = 997.0;
pub const TONE_B: f64 = 1499.0;
pub const CLICK: f64 = 2003.0;

/// 検証用の専用プロファイル
pub fn profile_dir(browser: Browser) -> Result<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA がありません")?;
    Ok(PathBuf::from(base)
        .join("music_sound-probe")
        .join("browser")
        .join(browser.folder()))
}

/// 取り込みの対象
#[derive(Clone)]
pub enum Target {
    Music(Browser),
    Exe(String),
    Pid { pid: u32, started_at: Option<u64> },
}

impl Target {
    pub fn parse(text: &str) -> Result<Self> {
        let target = match text {
            "music-chrome" => Target::Music(Browser::Chrome),
            "music-edge" => Target::Music(Browser::Edge),
            _ => match text.split_once(':') {
                Some(("exe", exe)) => Target::Exe(exe.to_lowercase()),
                Some(("pid", pid)) => {
                    let pid = pid
                        .parse()
                        .map_err(|_| format!("番号が正しくありません: {pid}"))?;
                    Target::Pid {
                        pid,
                        started_at: mix_windows::process::started_at(pid),
                    }
                }
                _ => return Err(format!("対象の書き方が正しくありません: {text}")),
            },
        };
        Ok(target)
    }

    /// 現在の親プロセス。動いていなければ `None`
    pub fn resolve(&self) -> Result<Option<u32>> {
        let pid = match self {
            Target::Music(browser) => browser.dedicated_pid(&profile_dir(*browser)?)?,
            Target::Exe(exe) => {
                let roots = ProcessTable::snapshot()?.roots_of_exe(exe);
                if roots.len() > 1 {
                    return Err(format!(
                        "{exe} が複数動いています。pid:番号 で指定してください: {roots:?}"
                    ));
                }
                roots.first().copied()
            }
            Target::Pid { pid, started_at } => {
                // 番号が使い回された別のアプリを取り込まない
                let same =
                    started_at.is_some() && mix_windows::process::started_at(*pid) == *started_at;
                same.then_some(*pid)
            }
        };
        if let Some(pid) = pid {
            refuse_voice_chat(pid)?;
        }
        Ok(pid)
    }
}

/// 友人の声が本人に返るため、VCアプリと自分自身は対象にさせない。
fn refuse_voice_chat(pid: u32) -> Result<()> {
    let table = ProcessTable::snapshot()?;
    let Some(process) = table.get(pid) else {
        return Ok(());
    };
    if process.exe.starts_with("discord") || pid == std::process::id() {
        return Err(format!(
            "{} は取り込めません(友人の声が本人に返るため)",
            process.exe
        ));
    }
    Ok(())
}

/// 対象のツリーが出している音
pub struct TreeAudio {
    /// Windowsの音量メーターが示すピーク。音量ミキサーの設定は反映されない
    pub peak: f32,
    /// 音量ミキサーの設定を反映したピーク。取り込めるはずの大きさ
    pub expected_peak: f32,
    /// 音量ミキサーの音量(0〜1)。複数あれば最も小さいもの
    pub mixer_level: Option<f32>,
    /// 親と違う実行ファイルなのに音を出しているもの(混入の疑い)
    pub strangers: Vec<String>,
}

pub fn tree_audio(root: u32) -> Result<TreeAudio> {
    let table = ProcessTable::snapshot()?;
    let tree = table.tree(root);
    let root_exe = table.get(root).map(|p| p.exe.clone()).unwrap_or_default();
    let mut audio = TreeAudio {
        peak: 0.0,
        expected_peak: 0.0,
        mixer_level: None,
        strangers: Vec::new(),
    };
    for Session {
        pid,
        active,
        peak,
        mixer_level,
        ..
    } in device::sessions()?
    {
        if !active || !tree.contains(&pid) {
            continue;
        }
        audio.peak = audio.peak.max(peak);
        audio.expected_peak = audio.expected_peak.max(peak * mixer_level);
        audio.mixer_level = Some(audio.mixer_level.unwrap_or(1.0).min(mixer_level));
        let exe = table.get(pid).map(|p| p.exe.clone()).unwrap_or_default();
        if exe != root_exe && !audio.strangers.contains(&exe) {
            audio.strangers.push(exe);
        }
    }
    Ok(audio)
}

pub type Sink = Arc<Mutex<dyn FnMut(Packet) + Send>>;

/// 録音スレッド。止まっても作り直せるよう、受け取り側(`Sink`)は外に置く。
pub struct Worker {
    pub source: Source,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<Result<()>>>,
}

impl Worker {
    pub fn start(source: Source, sink: Sink) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (source, stop) = (source.clone(), stop.clone());
            std::thread::spawn(move || {
                // ほかに使う相手はいないので、ここで待たされることはない
                let mut sink = sink.lock().unwrap_or_else(|e| e.into_inner());
                stream::capture(&source, &stop, &mut *sink)
            })
        };
        Self {
            source,
            stop,
            thread: Some(thread),
        }
    }

    /// 自分から止まっていたら、その理由を返す。
    pub fn failure(&mut self) -> Option<String> {
        if !self.thread.as_ref()?.is_finished() {
            return None;
        }
        match self.thread.take()?.join() {
            Ok(Ok(())) => Some("録音が終わりました".into()),
            Ok(Err(message)) => Some(message),
            Err(_) => Some("録音スレッドが異常終了しました".into()),
        }
    }

    /// 止めて、終わるまで待つ。
    pub fn stop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 数値だけの記録。音声、機器名、サイト名、フォルダー名は書かない。
pub struct Log(File);

impl Log {
    pub fn create(kind: &str) -> Result<Self> {
        let folder = PathBuf::from("mix-probe-logs");
        std::fs::create_dir_all(&folder).map_err(|e| format!("ログを作れません: {e}"))?;
        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let path = folder.join(format!("{kind}-{seconds}.csv"));
        let file = File::create(&path).map_err(|e| format!("ログを作れません: {e}"))?;
        println!("記録先: {}", path.display());
        let mut log = Self(file);
        // Excelで文字化けしないように付ける印
        let _ = log.0.write_all("\u{feff}".as_bytes());
        log.line(format!(
            "# mix-probe {} / {kind} / Windowsビルド {}",
            env!("CARGO_PKG_VERSION"),
            mix_windows::system::os_build()
        ));
        Ok(log)
    }

    pub fn line(&mut self, text: impl Display) {
        let _ = writeln!(self.0, "{text}");
    }

    /// 画面とログの両方に書く。
    pub fn note(&mut self, text: impl Display) {
        println!("{text}");
        self.line(format!("# {text}"));
    }
}

/// -100dB以下は測定の限界として扱う
pub fn db(amplitude: f32) -> String {
    let db = mix_core::gain_to_db(amplitude);
    if db < -100.0 {
        "無音".into()
    } else {
        format!("{db:.1}")
    }
}

pub fn percentile(sorted: &[f64], ratio: f64) -> f64 {
    let index = ((sorted.len() as f64 * ratio).ceil() as usize).clamp(1, sorted.len());
    sorted[index - 1]
}

/// このプログラムが使うのは Ctrl+Alt+F1〜F12 だけ
pub fn f_number(key: impl Borrow<Hotkey>) -> u16 {
    key.borrow().key + 1 - Hotkey::ctrl_alt_f(1).key
}
