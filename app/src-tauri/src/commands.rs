//! 画面から呼べる操作。COMを使うものは `(async)` にして、画面のスレッドで動かさない。

use std::path::PathBuf;

use mix_engine::{
    Action, AppEntry, MixSettings, Notice, RecordingCommand, Shortcut, Snapshot, TargetSetting,
    list_devices as engine_devices,
};
use mix_library::{AppSettings, GlobalAction, Library, MusicBrowser, SfxEntry};
use mix_windows::browser::Browser;
use mix_windows::system;
use serde::Serialize;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;
use wasapi::Direction;

use crate::state::{AppState, action_key, browser_profile, lock};

type Result<T> = std::result::Result<T, String>;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Initial {
    version: &'static str,
    settings: AppSettings,
    sfx: Vec<SfxEntry>,
    chrome_installed: bool,
    edge_installed: bool,
    problems: Vec<String>,
}

#[tauri::command]
pub fn initial(state: State<AppState>) -> Initial {
    Initial {
        version: env!("CARGO_PKG_VERSION"),
        settings: lock(&state.settings).clone(),
        sfx: lock(&state.library).entries().to_vec(),
        chrome_installed: Browser::Chrome.path().is_some(),
        edge_installed: Browser::Edge.path().is_some(),
        problems: state.startup_problems.clone(),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Poll {
    snapshot: Snapshot,
    notices: Vec<Notice>,
}

/// 画面が開いている間、毎秒15回ほど呼ばれる。
#[tauri::command]
pub fn snapshot(state: State<AppState>, after: u64) -> Poll {
    Poll {
        snapshot: state.engine.snapshot(),
        notices: state.engine.notices(after),
    }
}

#[tauri::command]
pub fn set_mix(state: State<AppState>, mix: MixSettings, save: bool) -> Result<()> {
    state.engine.set_mix(mix);
    if save {
        let mix = state.engine.settings().mix;
        state.change_settings(|s| s.mix = mix)?;
    }
    Ok(())
}

#[derive(Serialize)]
pub struct DeviceChoice {
    id: String,
    name: String,
}

#[derive(Serialize)]
pub struct Devices {
    microphones: Vec<DeviceChoice>,
    headphones: Vec<DeviceChoice>,
}

#[tauri::command(async)]
pub fn list_devices() -> Result<Devices> {
    let choices = |direction| -> Result<Vec<DeviceChoice>> {
        let devices = engine_devices(direction)?.into_iter();
        Ok(devices
            .map(|d| DeviceChoice {
                id: d.id,
                name: d.name,
            })
            .collect())
    };
    Ok(Devices {
        microphones: choices(Direction::Capture)?,
        headphones: choices(Direction::Render)?,
    })
}

#[tauri::command]
pub fn set_devices(
    state: State<AppState>,
    mic_id: Option<String>,
    headphone_id: Option<String>,
) -> Result<()> {
    state.engine.update(|s| {
        s.mic_id = mic_id.clone();
        s.headphone_id = headphone_id.clone();
    });
    state.change_settings(|s| {
        // マイクが変われば、声の大きさは測り直しになる
        if s.mic_id != mic_id {
            s.mix.voice_lufs = None;
        }
        s.mic_id = mic_id;
        s.headphone_id = headphone_id;
    })?;
    let mix = lock(&state.settings).mix.clone();
    state.engine.set_mix(mix);
    Ok(())
}

#[tauri::command]
pub fn set_low_latency(state: State<AppState>, enabled: bool) -> Result<()> {
    state.engine.update(|s| s.low_latency = enabled);
    state.change_settings(|s| s.low_latency = enabled)
}

#[tauri::command(async)]
pub fn list_apps(state: State<'_, AppState>) -> Result<Vec<AppEntry>> {
    state.engine.list_apps()
}

/// 一覧から選んだアプリを取り込む。選べるかどうかは、エンジンの側でも確かめる。
#[tauri::command(async)]
pub fn select_app(state: State<'_, AppState>, pid: u32, started_at: u64) -> Result<()> {
    let apps = state.engine.list_apps()?;
    let app = apps
        .into_iter()
        .find(|a| a.pid == pid && a.started_at == started_at)
        .ok_or("このアプリは終了したようです。一覧を更新してください")?;
    if !app.selectable {
        return Err(format!("{} は選べません", app.exe));
    }
    state.engine.update(|s| {
        s.target = Some(TargetSetting::App {
            pid,
            started_at,
            exe: app.exe.clone(),
        });
    });
    Ok(())
}

#[tauri::command]
pub fn set_app_blocked(state: State<AppState>, exe: String, blocked: bool) -> Result<()> {
    let exe = exe.to_lowercase();
    state.change_settings(|s| {
        s.blocked_apps.retain(|b| *b != exe);
        if blocked {
            s.blocked_apps.push(exe);
        }
    })?;
    let list = lock(&state.settings).blocked_apps.clone();
    state.engine.update(|s| s.blocked_apps = list);
    Ok(())
}

fn windows_browser(browser: MusicBrowser) -> Browser {
    match browser {
        MusicBrowser::Chrome => Browser::Chrome,
        MusicBrowser::Edge => Browser::Edge,
    }
}

/// 開かずに、専用ブラウザを取り込む対象へ戻す。
#[tauri::command]
pub fn use_music_browser(state: State<AppState>, browser: MusicBrowser) -> Result<()> {
    state.engine.update(|s| s.target = Some(browser.target()));
    state.change_settings(|s| s.music_browser = browser)
}

#[tauri::command(async)]
pub fn open_music_browser(state: State<'_, AppState>, browser: MusicBrowser) -> Result<()> {
    state
        .engine
        .open_music_browser(windows_browser(browser), None)?;
    state.change_settings(|s| s.music_browser = browser)
}

/// ログイン情報を含みうる専用プロファイルを消す。
#[tauri::command(async)]
pub fn delete_browser_profile(state: State<'_, AppState>, browser: MusicBrowser) -> Result<()> {
    let browser = windows_browser(browser);
    if state.engine.is_music_browser_running(browser) {
        return Err("専用ブラウザを閉じてから、もう一度押してください".into());
    }
    match std::fs::remove_dir_all(browser_profile(&state.folder, browser)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("一部を消せませんでした: {e}"))
        }
        _ => Ok(()),
    }
}

#[tauri::command]
pub fn set_gate(state: State<AppState>, open: bool) {
    state.engine.set_gate(open);
}

#[tauri::command]
pub fn panic_stop(state: State<AppState>) -> Result<()> {
    state.engine.act(&Action::Panic)
}

#[tauri::command]
pub fn stop_sfx(state: State<AppState>) -> Result<()> {
    state.engine.act(&Action::StopSfx)
}

#[derive(Serialize)]
pub struct Added {
    added: Vec<SfxEntry>,
    failed: Vec<String>,
}

#[tauri::command(async)]
pub fn pick_sfx(app: AppHandle, state: State<'_, AppState>) -> Added {
    let files = app
        .dialog()
        .file()
        .set_title("効果音を選ぶ")
        .add_filter("音声ファイル", mix_engine::decode::EXTENSIONS)
        .blocking_pick_files()
        .unwrap_or_default();
    let paths = files.into_iter().filter_map(|f| f.into_path().ok());
    add_files(&state, paths.collect())
}

#[tauri::command(async)]
pub fn add_sfx(state: State<'_, AppState>, paths: Vec<PathBuf>) -> Added {
    add_files(&state, paths)
}

fn add_files(state: &AppState, paths: Vec<PathBuf>) -> Added {
    let mut result = Added {
        added: Vec::new(),
        failed: Vec::new(),
    };
    for path in paths {
        let add = || -> Result<SfxEntry> {
            let entry = Library::import(&state.folder, &path)?;
            let source = {
                let mut library = lock(&state.library);
                library.add(entry.clone())?;
                library.source(&entry)
            };
            state.engine.load_sfx(source)?;
            Ok(entry)
        };
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        match add() {
            Ok(entry) => result.added.push(entry),
            Err(reason) => result.failed.push(format!("{name}: {reason}")),
        }
    }
    result
}

#[tauri::command(async)]
pub fn update_sfx(state: State<'_, AppState>, entry: SfxEntry) -> Result<SfxEntry> {
    if let Some(shortcut) = entry.hotkey {
        refuse_used_shortcut(&state, shortcut, &entry.id)?;
    }
    let (saved, source) = {
        let mut library = lock(&state.library);
        let saved = library.update(entry)?;
        let source = library.source(&saved);
        (saved, source)
    };
    state.engine.load_sfx(source)?;
    state.refresh_hotkeys();
    Ok(saved)
}

#[tauri::command(async)]
pub fn remove_sfx(state: State<'_, AppState>, id: String) -> Result<()> {
    state.engine.remove_sfx(&id);
    lock(&state.library).remove(&id)?;
    state.refresh_hotkeys();
    Ok(())
}

#[tauri::command]
pub fn play_sfx(state: State<AppState>, id: String) -> Result<()> {
    state.engine.act(&Action::PlaySfx { id })
}

fn refuse_used_shortcut(state: &AppState, shortcut: Shortcut, except: &str) -> Result<()> {
    match state.shortcut_owner(shortcut, Some(except)) {
        Some(owner) => Err(format!("{shortcut} は、{owner}で使っています")),
        None => Ok(()),
    }
}

#[tauri::command]
pub fn set_global_hotkey(
    state: State<AppState>,
    action: GlobalAction,
    shortcut: Option<Shortcut>,
) -> Result<AppSettings> {
    if let Some(shortcut) = shortcut {
        refuse_used_shortcut(&state, shortcut, action_key(action))?;
    }
    state.change_settings(|s| {
        s.hotkeys.retain(|(a, _)| *a != action);
        s.hotkeys
            .extend(shortcut.map(|shortcut| (action, shortcut)));
    })?;
    state.refresh_hotkeys();
    Ok(lock(&state.settings).clone())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutCheck {
    /// ゲームなどの文字入力を奪いやすい
    steals_typing: bool,
}

/// 画面で押されたキーが使えるかを調べる。
#[tauri::command]
pub fn check_shortcut(text: String) -> Result<ShortcutCheck> {
    let shortcut: Shortcut = text.parse()?;
    Ok(ShortcutCheck {
        steals_typing: shortcut.steals_typing(),
    })
}

#[tauri::command]
pub fn suspend_hotkeys(state: State<AppState>) {
    state.engine.suspend_hotkeys();
}

#[tauri::command]
pub fn resume_hotkeys(state: State<AppState>) {
    state.engine.resume_hotkeys();
}

#[tauri::command]
pub fn start_recording(state: State<AppState>) {
    state.engine.recording(RecordingCommand::Start);
}

#[tauri::command]
pub fn play_recording(state: State<AppState>) {
    state.engine.recording(RecordingCommand::Play);
}

#[tauri::command]
pub fn clear_recording(state: State<AppState>) {
    state.engine.recording(RecordingCommand::Clear);
}

#[tauri::command]
pub fn measure_voice(state: State<AppState>) -> Result<()> {
    state.engine.measure_voice()
}

/// 合図音のページを専用ブラウザで開き、測定を始める。
#[tauri::command(async)]
pub fn measure_alignment(state: State<'_, AppState>) -> Result<()> {
    let page = state.folder.join("alignment.html");
    std::fs::write(&page, include_str!("../assets/alignment.html"))
        .map_err(|e| format!("合図音のページを作れません: {e}"))?;
    let browser = lock(&state.settings).music_browser;
    state
        .engine
        .open_music_browser(windows_browser(browser), Some(page))?;
    state.engine.measure_alignment();
    Ok(())
}

#[tauri::command]
pub fn cancel_measurement(state: State<AppState>) {
    state.engine.cancel_measurement();
}

#[tauri::command]
pub fn finish_setup(state: State<AppState>) -> Result<()> {
    state.change_settings(|s| s.setup_done = true)
}

/// 決めておいたページだけを開く。画面から任意のアドレスは受け取らない。
#[tauri::command(async)]
pub fn open_link(name: String) -> Result<()> {
    system::open_url(match name.as_str() {
        "vbCable" => "https://vb-audio.com/Cable/",
        "vbCableLicense" => "https://vb-audio.com/Services/licensing.htm",
        _ => return Err("登録されていないページです".into()),
    })
}

#[tauri::command]
pub fn quit(app: AppHandle) {
    app.exit(0);
}
