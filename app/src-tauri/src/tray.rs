//! トレイのアイコン。色だけでなく形でも状態を見分けられるようにする。

use std::time::{Duration, Instant};

use mix_engine::{Action, LinkState, Snapshot};
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager};

use crate::state::AppState;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TrayState {
    /// 声だけが届く状態
    MicOnly,
    Browser,
    Sfx,
    Problem,
}

pub fn show_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    let item = |id: &str, text: &str| MenuItem::with_id(app, id, text, true, None::<&str>);
    let menu = Menu::with_items(
        app,
        &[
            &item("show", "画面を開く")?,
            &item("gate", "VCに流す ON/OFF")?,
            &item("panic", "緊急停止")?,
            &item("quit", "終了…")?,
        ],
    )?;
    let tray = TrayIconBuilder::new()
        .icon(icon(TrayState::MicOnly))
        .tooltip("VC音声ミキサー")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| {
            let state = app.state::<AppState>();
            match event.id().as_ref() {
                "show" => show_window(app),
                "gate" => {
                    let _ = state.engine.act(&Action::ToggleBrowser);
                }
                "panic" => {
                    let _ = state.engine.act(&Action::Panic);
                }
                // 声が届かなくなるので、画面で確かめてから終わる
                "quit" => {
                    show_window(app);
                    let _ = app.emit("confirm-quit", ());
                }
                _ => {}
            }
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_window(tray.app_handle());
            }
        })
        .build(app)?;

    let app = app.clone();
    std::thread::spawn(move || {
        let started = Instant::now();
        let (mut shown, mut tooltip) = (TrayState::MicOnly, String::new());
        let (mut last_notice, mut next_stats) = (0, 10);
        loop {
            std::thread::sleep(Duration::from_millis(250));
            let state = app.state::<AppState>();
            let snapshot = state.engine.snapshot();
            let now = classify(&snapshot);
            if now != shown {
                let _ = tray.set_icon(Some(icon(now)));
                shown = now;
            }
            let text = describe(&snapshot);
            if text != tooltip {
                let _ = tray.set_tooltip(Some(&text));
                tooltip = text;
            }

            let elapsed = started.elapsed().as_secs();
            let notices = state.engine.notices(last_notice);
            if let Some(last) = notices.last() {
                last_notice = last.number;
                state.write_notices(&notices, elapsed);
            }
            if elapsed >= next_stats {
                next_stats = elapsed + 10;
                state.write_stats(&snapshot, elapsed);
            }
        }
    });
    Ok(())
}

fn classify(s: &Snapshot) -> TrayState {
    let running = |link: &LinkState| matches!(link, LinkState::Running { .. });
    if !running(&s.cable) || !running(&s.mic) {
        TrayState::Problem
    } else if s.gate_open {
        // 曲の無音部分でも「流している」と分かるように、スイッチの状態で判断する
        TrayState::Browser
    } else if !s.playing.is_empty() {
        TrayState::Sfx
    } else {
        TrayState::MicOnly
    }
}

fn describe(s: &Snapshot) -> String {
    let mut text = match classify(s) {
        TrayState::Problem => "声が届いていません".to_string(),
        TrayState::Browser => "ブラウザを送出中".to_string(),
        TrayState::Sfx => "効果音を再生中".to_string(),
        TrayState::MicOnly => "マイクのみ".to_string(),
    };
    if s.mix.mic_muted {
        text += "(マイクはミュート中)";
    }
    format!("VC音声ミキサー - {text}")
}

const SIZE: usize = 32;

fn icon(state: TrayState) -> Image<'static> {
    let mut pixels = Vec::with_capacity(SIZE * SIZE * 4);
    for y in 0..SIZE {
        for x in 0..SIZE {
            // 4×4点の平均で縁をなめらかにする
            let mut sum = [0f32; 4];
            for sample in 0..16 {
                let px = x as f32 + (sample % 4) as f32 / 4.0 + 0.125 - 16.0;
                let py = y as f32 + (sample / 4) as f32 / 4.0 + 0.125 - 16.0;
                if let Some(color) = shape(state, px, py) {
                    for (sum, value) in sum.iter_mut().zip(color) {
                        *sum += value;
                    }
                    sum[3] += 1.0;
                }
            }
            let covered = sum[3].max(1.0);
            let channel = |value: f32| (value / covered) as u8;
            pixels.extend([
                channel(sum[0]),
                channel(sum[1]),
                channel(sum[2]),
                (sum[3] / 16.0 * 255.0) as u8,
            ]);
        }
    }
    Image::new_owned(pixels, SIZE as u32, SIZE as u32)
}

/// 中心を原点とした点の色。何もなければ `None`
fn shape(state: TrayState, x: f32, y: f32) -> Option<[f32; 3]> {
    const WHITE: [f32; 3] = [255.0; 3];
    let radius = x.hypot(y);
    match state {
        // 輪と点
        TrayState::MicOnly => {
            ((10.0..14.0).contains(&radius) || radius < 5.0).then_some([120.0, 190.0, 200.0])
        }
        // 塗りつぶした丸に、右向きの三角
        TrayState::Browser => (radius < 15.0).then(|| {
            let triangle = x > -5.0 && y.abs() < (9.0 - x) * 0.6;
            if triangle { WHITE } else { [240.0, 90.0, 40.0] }
        }),
        // ひし形
        TrayState::Sfx => (x.abs() + y.abs() < 15.0).then_some([240.0, 190.0, 60.0]),
        // 上向きの三角に感嘆符
        TrayState::Problem => (y > -14.0 && y < 13.0 && x.abs() < (y + 14.0) * 0.58).then(|| {
            let mark = x.abs() < 2.0 && ((-5.0..5.0).contains(&y) || (7.0..11.0).contains(&y));
            if mark { WHITE } else { [205.0, 40.0, 60.0] }
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_differ_in_shape_not_only_in_color() {
        let states = [
            TrayState::MicOnly,
            TrayState::Browser,
            TrayState::Sfx,
            TrayState::Problem,
        ];
        let outline = |state| -> Vec<bool> {
            let image = icon(state);
            image.rgba().chunks_exact(4).map(|p| p[3] > 128).collect()
        };
        for (index, a) in states.iter().enumerate() {
            for b in &states[index + 1..] {
                let (a_shape, b_shape) = (outline(*a), outline(*b));
                let different = a_shape.iter().zip(&b_shape).filter(|(a, b)| a != b).count();
                assert!(different > 60, "{a:?} と {b:?}: {different}");
            }
        }
    }
}
