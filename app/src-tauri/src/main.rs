#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(windows)]
mod commands;
#[cfg(windows)]
mod state;
#[cfg(windows)]
mod tray;

#[cfg(windows)]
fn main() {
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    use tauri::{Manager, WindowEvent};

    // 準備中の失敗は、Tauriの中で異常終了になる。何も出ずに消えないよう、ここで理由を示す
    static STARTED: AtomicBool = AtomicBool::new(false);
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        default_hook(info);
        if !STARTED.swap(true, Relaxed) {
            report_failure(&info.to_string());
        }
    }));

    let result = tauri::Builder::default()
        // 2つ動くとホットキーを取り合うので、動いているほうを前面に出す
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            tray::show_window(app);
        }))
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let folder = app.path().app_local_data_dir()?;
            let state = state::AppState::start(folder)?;
            app.manage(state);
            tray::create(app.handle())?;
            // 効果音が多くても画面をすぐ出せるように、裏で読み込む
            let handle = app.handle().clone();
            std::thread::spawn(move || handle.state::<state::AppState>().load_all_sfx());
            STARTED.store(true, Relaxed);
            Ok(())
        })
        .on_window_event(|window, event| {
            // 閉じてもトレイに残る。終了すると声も届かなくなるため
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
                // 確認録音は、画面を閉じたら消す
                let state = window.state::<state::AppState>();
                state.engine.recording(mix_engine::RecordingCommand::Clear);
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::initial,
            commands::snapshot,
            commands::set_mix,
            commands::list_devices,
            commands::set_devices,
            commands::set_low_latency,
            commands::list_apps,
            commands::select_app,
            commands::set_app_blocked,
            commands::use_music_browser,
            commands::open_music_browser,
            commands::delete_browser_profile,
            commands::set_gate,
            commands::panic_stop,
            commands::stop_sfx,
            commands::pick_sfx,
            commands::add_sfx,
            commands::update_sfx,
            commands::remove_sfx,
            commands::play_sfx,
            commands::set_global_hotkey,
            commands::check_shortcut,
            commands::suspend_hotkeys,
            commands::resume_hotkeys,
            commands::start_recording,
            commands::play_recording,
            commands::clear_recording,
            commands::measure_voice,
            commands::measure_alignment,
            commands::cancel_measurement,
            commands::finish_setup,
            commands::open_link,
            commands::quit,
        ])
        .run(tauri::generate_context!());
    if let Err(error) = result {
        report_failure(&error.to_string());
        std::process::exit(1);
    }
}

/// 起動できなかった理由を、ファイルと小さな窓で知らせる。
#[cfg(windows)]
fn report_failure(reason: &str) {
    let path = std::env::temp_dir().join("vc-audio-mixer-error.txt");
    let _ = std::fs::write(path, reason);
    mix_windows::system::show_error(
        "VC音声ミキサー",
        &format!(
            "起動できませんでした。\n\nWindowsの「Microsoft Edge WebView2 ランタイム」が入っているかを確かめてください。\n\n{reason}"
        ),
    );
}

#[cfg(not(windows))]
fn main() {
    eprintln!("このアプリはWindows専用です");
}
