use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use mix_windows::browser::Browser;
use mix_windows::hotkey::{Hotkey, Hotkeys};
use mix_windows::process::ProcessTable;
use mix_windows::{Result, device, system};
use wasapi::{Direction, Role};

use crate::args::Args;
use crate::common::{db, profile_dir};

pub fn info(args: Args) -> Result<()> {
    args.finish()?;
    println!("Windowsビルド: {}", system::os_build());
    match system::require_process_loopback() {
        Ok(()) => println!("プロセス単位の取り込み: 使える条件を満たしています"),
        Err(reason) => println!("プロセス単位の取り込み: {reason}"),
    }
    for (label, direction) in [("再生", Direction::Render), ("録音", Direction::Capture)] {
        let default = device::default(direction, Role::Console)
            .map(|d| d.id)
            .unwrap_or_default();
        println!("\n{label}機器:");
        for info in device::list(direction)? {
            let mark = if info.id == default { "*" } else { " " };
            let volume = match device::endpoint_volume(&info.id) {
                Ok((level, muted)) => {
                    format!(
                        "音量{:.0}%{}",
                        level * 100.0,
                        if muted { "・ミュート" } else { "" }
                    )
                }
                Err(_) => "音量不明".into(),
            };
            let rate = info
                .sample_rate
                .map_or("形式不明".into(), |r| format!("{r}Hz"));
            println!(" {mark} {}({volume}、{rate})", info.name);
            if info.id == default && info.is_virtual_cable() {
                println!(
                    "     注意: Windowsの既定が仮想ケーブルになっています。普段の機器に戻してください"
                );
            }
        }
    }
    println!();
    match device::find_cable(None) {
        Ok((input, output)) => println!("仮想ケーブル: {} → {}", input.name, output.name),
        Err(reason) => println!("{reason}"),
    }
    for browser in [Browser::Chrome, Browser::Edge] {
        let state = if browser.path().is_some() {
            "あり"
        } else {
            "なし"
        };
        println!("{browser:?}: {state}");
    }
    Ok(())
}

pub fn list(args: Args) -> Result<()> {
    args.finish()?;
    let table = ProcessTable::snapshot()?;
    println!(
        "{:>7} {:>7}  {:<24} {:<5} {:>7} {:>6}  再生機器",
        "番号", "親番号", "実行ファイル", "状態", "dBFS", "音量"
    );
    for session in device::sessions()? {
        let exe = table.get(session.pid).map_or("?", |p| p.exe.as_str());
        let root = table.root_of(session.pid).map_or(0, |p| p.pid);
        println!(
            "{:>7} {:>7}  {:<24} {:<5} {:>7} {:>5.0}%  {}",
            session.pid,
            root,
            exe,
            if session.active {
                "再生中"
            } else {
                "待機"
            },
            db(session.peak),
            session.mixer_level * 100.0,
            session.endpoint
        );
    }
    println!("\nmeter や run では「親番号」を pid:番号 で指定します");
    Ok(())
}

/// 合図音のページを一時フォルダーに書き出す。
fn write_page() -> Result<PathBuf> {
    let path = std::env::temp_dir().join("mix-probe-test-tones.html");
    std::fs::write(&path, include_str!("../assets/test-tones.html"))
        .map_err(|e| format!("ページを書き出せません: {e}"))?;
    Ok(path)
}

pub fn page(args: Args) -> Result<()> {
    args.finish()?;
    println!(
        "普段使いのブラウザで、次のファイルを開いてください:\n{}",
        write_page()?.display()
    );
    Ok(())
}

pub fn browser(mut args: Args) -> Result<()> {
    let browser = match args.positional().as_deref() {
        Some("chrome") => Browser::Chrome,
        Some("edge") => Browser::Edge,
        _ => return Err("chrome か edge を指定してください".into()),
    };
    args.finish()?;

    let profile = profile_dir(browser)?;
    let before = browser.dedicated_pid(&profile)?;
    println!(
        "起動前の専用ブラウザ: {}",
        before.map_or("なし".into(), |p| format!("番号 {p}"))
    );
    let launched = browser.launch(&profile, Some(&write_page()?))?;
    let start = Instant::now();
    let found = loop {
        if let Some(pid) = browser.dedicated_pid(&profile)? {
            break Some(pid);
        }
        if start.elapsed() > Duration::from_secs(20) {
            break None;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    println!("起動したプロセス: 番号 {launched}");
    let Some(pid) = found else {
        return Err(
            "20秒待っても、専用ブラウザの親プロセスを特定できませんでした(V3 不合格)".into(),
        );
    };
    println!(
        "窓から特定した親プロセス: 番号 {pid}({:.1}秒)",
        start.elapsed().as_secs_f64()
    );

    // 役割を渡した側が終了するのを待ってから、2つの方法の結果を比べる
    std::thread::sleep(Duration::from_secs(3));
    let table = ProcessTable::snapshot()?;
    let launched_alive = table.get(launched).is_some_and(|p| p.exe == browser.exe());
    println!(
        "起動したプロセスは{}",
        if launched_alive {
            "動作中"
        } else {
            "終了済み"
        }
    );
    let consistent = match before {
        Some(before) => before == pid && !launched_alive,
        None => launched == pid,
    };
    println!(
        "2つの方法の結果: {}",
        if consistent {
            "一致(V3 合格)"
        } else {
            "不一致(要確認)"
        }
    );
    println!("ツリー内のプロセス数: {}", table.tree(pid).len());
    Ok(())
}

pub fn hotkey(args: Args) -> Result<()> {
    args.finish()?;
    let (sender, receiver) = mpsc::channel();
    let keys = [Hotkey::ctrl_alt_f(9), Hotkey::ctrl_alt_f(10)];
    let hotkeys = Hotkeys::register(&keys, move |key| {
        let _ = sender.send(key);
    });
    for key in &hotkeys.failed {
        println!(
            "Ctrl+Alt+F{} は登録できません。ほかのアプリが使用中の可能性があります",
            crate::common::f_number(key)
        );
    }
    println!("別のアプリやゲームを前面にして、Ctrl+Alt+F9 か F10 を押してください。Ctrl+C で終了");
    let mut count = 0;
    for key in receiver {
        count += 1;
        println!(
            "{count}回目: Ctrl+Alt+F{} が届きました",
            crate::common::f_number(key)
        );
    }
    Ok(())
}
