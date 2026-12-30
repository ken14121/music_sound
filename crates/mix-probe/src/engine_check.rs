//! アプリ本体と同じ音声エンジンを動かし、受け入れ条件の遅延を測る。

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mix_core::SAMPLE_RATE;
use mix_engine::{
    Action, Engine, EngineSettings, LinkState, MixSettings, Repeat, SfxSource, Shortcut,
    TargetSetting,
};
use mix_windows::hotkey::Hotkey;
use mix_windows::stream::{Packet, Source};
use mix_windows::system::now_100ns;
use mix_windows::{Result, device};

use crate::args::Args;
use crate::common::{Log, Sink, Worker};
use crate::latency::Trials;

type Received = Arc<Mutex<Vec<(u64, Vec<f32>)>>>;

pub fn engine(mut args: Args) -> Result<()> {
    let count = args.number("--count")?.unwrap_or(100.0) as usize;
    let target = match args.value("--target")?.as_deref() {
        None => None,
        Some("music-chrome") => Some(TargetSetting::MusicChrome),
        Some("music-edge") => Some(TargetSetting::MusicEdge),
        Some(other) => return Err(format!("engine では使えない対象です: {other}")),
    };
    let low_latency = args.flag("--low-latency");
    let mic = args.value("--mic")?;
    args.finish()?;
    let names = std::env::var("MIX_TEST_CABLE").ok();
    let names = names.as_deref().and_then(|n| n.split_once('|'));
    let (_, cable_out) = device::find_cable(names)?;
    let mut log = Log::create("engine")?;
    log.note(format!(
        "遅延を優先: {}",
        if low_latency { "ON" } else { "OFF" }
    ));

    let shortcut: Shortcut = "Ctrl+Alt+F10".parse()?;
    let key = Hotkey::ctrl_alt_f(10);
    let mic_id = mic
        .map(|part| {
            device::list(wasapi::Direction::Capture)?
                .into_iter()
                .find(|d| d.name.contains(&part))
                .map(|d| d.id)
                .ok_or_else(|| format!("「{part}」を含むマイクがありません"))
        })
        .transpose()?;
    let engine = Engine::start(EngineSettings {
        mix: MixSettings {
            mic_muted: true, // 測定音だけを流す
            sfx_self_muted: true,
            ducking: false,
            browser_db: 0.0,
            ..Default::default()
        },
        mic_id,
        headphone_id: None,
        target: target.clone(),
        low_latency,
        hotkeys: vec![(shortcut, Action::PlaySfx { id: "beep".into() })],
        browser_folder: crate::common::profile_dir(mix_windows::browser::Browser::Chrome)?
            .parent()
            .ok_or("専用プロファイルの場所が分かりません")?
            .to_owned(),
        blocked_apps: Vec::new(),
    });
    let beep = std::env::temp_dir().join("mix-probe-beep.wav");
    std::fs::write(&beep, beep_wav()).map_err(|e| format!("測定音を作れません: {e}"))?;
    engine.load_sfx(SfxSource {
        id: "beep".into(),
        name: "beep".into(),
        path: beep,
        lufs: -20.0,
        normalize: false,
        gain_db: 0.0,
        repeat: Repeat::Restart,
    })?;

    let received = Received::default();
    let sink: Sink = {
        let received = received.clone();
        Arc::new(Mutex::new(move |packet: Packet| {
            let mono = packet
                .samples
                .chunks_exact(2)
                .map(|f| f[0].abs().max(f[1].abs()));
            received
                .lock()
                .unwrap()
                .push((packet.arrived, mono.collect()));
        }))
    };
    let _capture = Worker::start(Source::Device(cable_out.id), sink);
    let start = Instant::now();
    while !matches!(engine.snapshot().cable, LinkState::Running { .. }) {
        if start.elapsed() > Duration::from_secs(10) {
            return Err(format!("つながりません: {:?}", engine.snapshot().cable));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_secs(2));
    println!("終わるまで、キーボードに触らないでください(Discordの通話からは抜けておいてください)");

    // (受信時刻, 大きさ)の列
    let listen = |since: u64| -> Vec<(u64, f32)> {
        let packets = received.lock().unwrap();
        let packets = packets.iter().filter(|(time, _)| *time >= since);
        packets
            .flat_map(|(time, mono)| mono.iter().map(|s| (*time, *s)))
            .collect()
    };
    let rest = |trial: usize| {
        std::thread::sleep(Duration::from_micros(
            300_000 + (trial as u64 * 3_700) % 10_000,
        ));
        received.lock().unwrap().clear();
    };
    let ms = |from: u64, to: u64| to.saturating_sub(from) as f64 / 10_000.0;

    let mut sfx = Trials::new("効果音:キー操作から受信まで", 120.0, 0.95);
    for trial in 0..count {
        rest(trial);
        let pressed = now_100ns();
        if !key.press_for_test() {
            return Err("キー操作を合成できません".into());
        }
        std::thread::sleep(Duration::from_millis(500));
        match listen(pressed).iter().find(|(_, level)| *level > 0.02) {
            Some((time, _)) => sfx.add(ms(pressed, *time)),
            None => sfx.missed += 1,
        }
        if trial == 4 && sfx.values.is_empty() {
            return Err(format!("効果音が届きません: {:?}", engine.notices(0)));
        }
    }

    let mut on = Trials::new("送出ON:切替から90%の音量で届くまで", 200.0, 1.0);
    let mut off = Trials::new("送出OFF:切替から完全に消えるまで", 200.0, 1.0);
    if target.is_some() {
        engine.set_gate(true);
        std::thread::sleep(Duration::from_secs(1));
        let since = now_100ns();
        std::thread::sleep(Duration::from_millis(500));
        let steady = listen(since).iter().fold(0f32, |p, (_, s)| p.max(*s));
        if steady < 0.01 {
            return Err("専用ブラウザの音が届きません。Bを鳴らしてから実行してください".into());
        }
        engine.set_gate(false);
        for trial in 0..count.div_ceil(2) {
            for (open, trials) in [(true, &mut on), (false, &mut off)] {
                rest(trial);
                let switched = now_100ns();
                engine.set_gate(open);
                std::thread::sleep(Duration::from_millis(500));
                let heard = listen(switched);
                let index = if open {
                    heard.iter().position(|(_, s)| *s > steady * 0.9)
                } else {
                    let last = heard.iter().rposition(|(_, s)| *s > steady * 0.01);
                    last.filter(|i| i + SAMPLE_RATE as usize / 10 < heard.len())
                };
                match index {
                    Some(index) => trials.add(ms(switched, heard[index].0)),
                    None => trials.missed += 1,
                }
            }
        }
    }

    log.line("項目,回数,失敗,中央値ms,95%ms,最大ms,目標ms,判定");
    sfx.report(&mut log);
    if target.is_some() {
        on.report(&mut log);
        off.report(&mut log);
    }
    let d = engine.snapshot().diagnostics;
    log.note(format!(
        "出力の音切れ{}回、ぎりぎり{}回、最長間隔{:.1}ms",
        d.output_underruns, d.output_near_misses, d.output_longest_wait_ms
    ));
    Ok(())
}

/// 3kHz、0.05秒の測定音
fn beep_wav() -> Vec<u8> {
    let samples = (0..SAMPLE_RATE / 20).map(|n| {
        let phase = std::f32::consts::TAU * 3000.0 * n as f32 / SAMPLE_RATE as f32;
        (phase.cos() * 0.3 * 32767.0) as i16
    });
    let data: Vec<u8> = samples.flat_map(i16::to_le_bytes).collect();
    let mut wav = Vec::new();
    wav.extend(b"RIFF");
    wav.extend((36 + data.len() as u32).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend([1u16, 1].iter().flat_map(|v| v.to_le_bytes()));
    wav.extend(
        [SAMPLE_RATE, SAMPLE_RATE * 2]
            .iter()
            .flat_map(|v| v.to_le_bytes()),
    );
    wav.extend([2u16, 16].iter().flat_map(|v| v.to_le_bytes()));
    wav.extend(b"data");
    wav.extend((data.len() as u32).to_le_bytes());
    wav.extend(data);
    wav
}
