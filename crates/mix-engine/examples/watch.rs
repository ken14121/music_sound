//! エンジンを動かし、つながりの状態が変わるたびに表示する。抜き差しの確認用。
//! 使い方: watch 秒数 [マイク名の一部]

#[cfg(windows)]
fn main() {
    use mix_engine::*;
    use std::time::{Duration, Instant};

    let mut args = std::env::args().skip(1);
    let seconds: u64 = args.next().and_then(|s| s.parse().ok()).unwrap_or(30);
    let mic_id = args.next().and_then(|part| {
        let list = list_devices(wasapi::Direction::Capture).ok()?;
        list.into_iter()
            .find(|d| d.name.contains(&part))
            .map(|d| d.id)
    });
    let engine = Engine::start(EngineSettings {
        mix: MixSettings::default(),
        mic_id,
        headphone_id: None,
        target: None,
        low_latency: false,
        hotkeys: Vec::new(),
        browser_folder: std::env::temp_dir(),
        blocked_apps: Vec::new(),
    });
    let start = Instant::now();
    let (mut before, mut notice) = (String::new(), 0);
    let mut measured = false;
    while start.elapsed() < Duration::from_secs(seconds) {
        std::thread::sleep(Duration::from_millis(100));
        let s = engine.snapshot();
        let now = format!(
            "cable={:?} mic={:?} headphones={:?} 声={} 測定={:?}",
            std::mem::discriminant(&s.cable)
                == std::mem::discriminant(&LinkState::Running {
                    name: String::new()
                }),
            matches!(s.mic, LinkState::Running { .. }),
            matches!(s.headphones, LinkState::Running { .. }),
            s.sending_mic,
            match s.measurement {
                Measurement::Voice { .. } => "測定中".to_string(),
                other => format!("{other:?}"),
            },
        );
        if now != before {
            println!("{:5.1}秒 {now}", start.elapsed().as_secs_f32());
            before = now;
        }
        for n in engine.notices(notice) {
            println!("{:5.1}秒 通知: {}", start.elapsed().as_secs_f32(), n.text);
            notice = n.number;
        }
        if !measured && start.elapsed() > Duration::from_secs(3) {
            measured = true;
            engine.measure_voice().unwrap();
        }
    }
    let d = engine.snapshot().diagnostics;
    println!("{d:?}");
}

#[cfg(not(windows))]
fn main() {}
