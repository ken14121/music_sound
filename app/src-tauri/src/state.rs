use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use mix_engine::{Action, Engine, EngineSettings, Notice, Shortcut, Snapshot};
use mix_library::{AppSettings, GlobalAction, Journal, Library};

pub struct AppState {
    pub engine: Engine,
    pub folder: PathBuf,
    pub library: Mutex<Library>,
    pub settings: Mutex<AppSettings>,
    /// 起動時に起きた問題
    pub startup_problems: Vec<String>,
    log: Mutex<Journal>,
    stats: Mutex<Journal>,
}

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

const STATS_HEADER: &str = "経過秒,送出,声LUFS,音楽LUFS,出力LUFS,マイク遅延推定ms,ブラウザ遅延推定ms,マイク残量ms,ブラウザ残量ms,マイク補正ppm,ブラウザ補正ppm,マイク音切れ,ブラウザ音切れ,破棄フレーム,出力音切れ,出力ぎりぎり,出力最長間隔ms,マイク作り直し,ブラウザ作り直し,CPU秒,メモリMB";

impl AppState {
    pub fn start(folder: PathBuf) -> Result<Self, String> {
        std::fs::create_dir_all(&folder)
            .map_err(|e| format!("データのフォルダーを作れません: {e}"))?;
        let mut startup_problems = Vec::new();
        let (settings, broken) = AppSettings::load(&folder)?;
        if broken {
            startup_problems.push(
                "設定ファイルが壊れていたため、初期値に戻しました(元のファイルは settings.broken.json に残してあります)".into(),
            );
        }
        let (library, broken) = Library::load(&folder)?;
        if broken {
            startup_problems.push(
                "効果音の一覧が壊れていたため、空にしました(元の一覧は library.broken.json に残してあります)".into(),
            );
        }
        let engine = Engine::start(EngineSettings {
            mix: settings.mix.clone(),
            mic_id: settings.mic_id.clone(),
            headphone_id: settings.headphone_id.clone(),
            target: Some(settings.music_browser.target()),
            low_latency: settings.low_latency,
            hotkeys: engine_hotkeys(&settings, &library),
            browser_folder: folder.join("browser"),
            blocked_apps: settings.blocked_apps.clone(),
        });
        let logs = folder.join("logs");
        let mut log = Journal::open(&logs, "app.log", "", 5_000_000);
        log.write(&format!(
            "--- 起動 {} / Windowsビルド {}",
            env!("CARGO_PKG_VERSION"),
            mix_windows::system::os_build()
        ));
        let mut stats = Journal::open(&logs, "stats.csv", STATS_HEADER, 5_000_000);
        stats.write("# 起動");
        Ok(Self {
            engine,
            folder,
            library: Mutex::new(library),
            settings: Mutex::new(settings),
            startup_problems,
            log: Mutex::new(log),
            stats: Mutex::new(stats),
        })
    }

    pub fn load_all_sfx(&self) {
        let sources: Vec<_> = {
            let library = lock(&self.library);
            library
                .entries()
                .iter()
                .map(|e| library.source(e))
                .collect()
        };
        for source in sources {
            let name = source.name.clone();
            if let Err(reason) = self.engine.load_sfx(source) {
                self.engine
                    .report(format!("効果音「{name}」を読み込めません: {reason}"));
            }
        }
    }

    /// 設定を変えて保存する。
    pub fn change_settings(&self, edit: impl FnOnce(&mut AppSettings)) -> Result<(), String> {
        let mut settings = lock(&self.settings);
        edit(&mut settings);
        settings.save(&self.folder)
    }

    /// 登録し直す。設定か効果音のホットキーを変えた後に呼ぶ。
    pub fn refresh_hotkeys(&self) {
        let hotkeys = engine_hotkeys(&lock(&self.settings), &lock(&self.library));
        self.engine.update(|settings| settings.hotkeys = hotkeys);
        self.engine.resume_hotkeys();
    }

    /// そのキーを既に使っている操作の名前
    pub fn shortcut_owner(&self, shortcut: Shortcut, except: Option<&str>) -> Option<String> {
        let settings = lock(&self.settings);
        let global = settings
            .hotkeys
            .iter()
            .find(|(action, s)| *s == shortcut && except != Some(action_key(*action)))
            .map(|(action, _)| action_name(*action).to_owned());
        global.or_else(|| {
            let library = lock(&self.library);
            let entry = library
                .entries()
                .iter()
                .find(|e| e.hotkey == Some(shortcut) && except != Some(e.id.as_str()))?;
            Some(format!("効果音「{}」", entry.name))
        })
    }

    /// 出来事を記録する。音声、サイト名、機器名は含まれない。
    pub fn write_notices(&self, notices: &[Notice], elapsed: u64) {
        let mut log = lock(&self.log);
        for notice in notices {
            log.write(&format!("{elapsed}秒 {}", notice.text));
        }
    }

    pub fn write_stats(&self, s: &Snapshot, elapsed: u64) {
        let d = &s.diagnostics;
        let ms = |value: Option<f32>| value.map_or("-".into(), |v| format!("{v:.1}"));
        lock(&self.stats).write(&format!(
            "{elapsed},{},{:.1},{:.1},{:.1},{},{},{:.1},{:.1},{:.1},{:.1},{},{},{},{},{},{:.1},{},{},{:.2},{:.1}",
            if s.gate_open { "ON" } else { "OFF" },
            s.mic_lufs,
            s.browser_lufs,
            s.out_lufs,
            ms(d.mic_latency_ms),
            ms(d.browser_latency_ms),
            d.mic_fill_ms,
            d.browser_fill_ms,
            d.mic_ppm,
            d.browser_ppm,
            d.mic_gaps,
            d.browser_gaps,
            d.dropped_frames,
            d.output_underruns,
            d.output_near_misses,
            d.output_longest_wait_ms,
            d.mic_restarts,
            d.browser_restarts,
            mix_windows::system::cpu_seconds(),
            mix_windows::system::memory_mb(),
        ));
    }
}

fn engine_hotkeys(settings: &AppSettings, library: &Library) -> Vec<(Shortcut, Action)> {
    let global = settings.hotkeys.iter().map(|(action, shortcut)| {
        let action = match action {
            GlobalAction::ToggleBrowser => Action::ToggleBrowser,
            GlobalAction::StopSfx => Action::StopSfx,
            GlobalAction::Panic => Action::Panic,
            GlobalAction::ToggleMicMute => Action::ToggleMicMute,
        };
        (*shortcut, action)
    });
    let sfx = library.entries().iter().filter_map(|entry| {
        let id = entry.id.clone();
        Some((entry.hotkey?, Action::PlaySfx { id }))
    });
    global.chain(sfx).collect()
}

pub fn action_key(action: GlobalAction) -> &'static str {
    match action {
        GlobalAction::ToggleBrowser => "toggleBrowser",
        GlobalAction::StopSfx => "stopSfx",
        GlobalAction::Panic => "panic",
        GlobalAction::ToggleMicMute => "toggleMicMute",
    }
}

fn action_name(action: GlobalAction) -> &'static str {
    match action {
        GlobalAction::ToggleBrowser => "VCに流す ON/OFF",
        GlobalAction::StopSfx => "効果音をすべて止める",
        GlobalAction::Panic => "緊急停止",
        GlobalAction::ToggleMicMute => "マイクのミュート",
    }
}

/// 専用プロファイルの場所
pub fn browser_profile(folder: &Path, browser: mix_windows::browser::Browser) -> PathBuf {
    folder.join("browser").join(browser.folder())
}
