//! 段階2の技術検証用プログラム。使い方は docs/verification-guide.md を参照。

#[cfg(windows)]
mod args;
#[cfg(windows)]
mod common;
#[cfg(windows)]
mod engine_check;
#[cfg(windows)]
mod info;
#[cfg(windows)]
mod latency;
#[cfg(windows)]
mod meter;
#[cfg(windows)]
mod run;

#[cfg(windows)]
const USAGE: &str = "\
使い方: mix-probe <コマンド> [オプション]

  info                     OS、音声機器、VB-CABLE、ブラウザの確認
  list                     音を出しているアプリの一覧
  browser chrome|edge      音楽専用ブラウザを開き、親プロセスを特定できるか確かめる
  page                     合図音のページの場所を表示する(普段のブラウザで開く用)
  meter --target 対象      取り込んだ音に含まれる合図音の大きさを表示する(VCには流さない)
        [--seconds 秒]
  hotkey                   ホットキーが届くかを確かめる
  latency [--count 回] [--queue-ms ミリ秒]
                           効果音と送出切替の遅延を測る(VB-CABLEが必要)
  run   [--target 対象]    マイクとブラウザの音をVB-CABLEに流す
        [--mic 名前の一部] [--mic-db dB] [--browser-db dB]
        [--minutes 分] [--clicks] [--browser-delay-ms ミリ秒] [--queue-ms ミリ秒]

  engine [--count 回] [--target music-chrome|music-edge] [--low-latency]
                           アプリ本体の音声エンジンで、効果音の遅延を測る
                           (--target を付け、専用ブラウザでBを鳴らすと、送出切替も測る)

対象: music-chrome | music-edge(専用ブラウザ) | exe:firefox.exe | pid:1234";

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    let result = (|| {
        let mut args = args::Args::parse(std::env::args().skip(1))?;
        let command = args.positional().unwrap_or_default();
        if args.flag("--help") {
            println!("{USAGE}");
            return Ok(());
        }
        mix_windows::device::init_com()?;
        match command.as_str() {
            "info" => info::info(args),
            "list" => info::list(args),
            "browser" => info::browser(args),
            "page" => info::page(args),
            "hotkey" => info::hotkey(args),
            "meter" => meter::meter(args),
            "latency" => latency::latency(args),
            "run" => run::run(args),
            "engine" => engine_check::engine(args),
            _ => {
                println!("{USAGE}");
                Ok(())
            }
        }
    })();
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("エラー: {message}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("mix-probe はWindows専用です");
}
