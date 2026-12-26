use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mix_windows::Result;
use mix_windows::stream::{Packet, Source};

use crate::args::Args;
use crate::common::{CLICK, Log, Sink, TONE_A, TONE_B, Target, Worker, db, tree_audio};

#[derive(Default)]
struct Received {
    mono: Vec<f32>,
    packets: u32,
    peak: f32,
}

/// 対象の音だけを取り込み、どの合図音がどれだけ含まれるかを1秒ごとに表示する。
pub fn meter(mut args: Args) -> Result<()> {
    let target = args
        .value("--target")?
        .ok_or("--target で対象を指定してください")?;
    let seconds = args.number("--seconds")?;
    args.finish()?;
    mix_windows::system::require_process_loopback()?;
    let mut log = Log::create("meter")?;
    log.note(format!("対象: {target}"));
    let target = Target::parse(&target)?;

    let received = Arc::new(Mutex::new(Received::default()));
    let sink: Sink = {
        let received = received.clone();
        Arc::new(Mutex::new(move |packet: Packet| {
            let mut received = received.lock().unwrap();
            received.packets += 1;
            for frame in packet.samples.chunks_exact(2) {
                received.peak = received.peak.max(frame[0].abs()).max(frame[1].abs());
                received.mono.push((frame[0] + frame[1]) / 2.0);
            }
        }))
    };

    println!("単位はdBFS。A={TONE_A}Hz B={TONE_B}Hz C={CLICK}Hz(断続音)。Ctrl+C で終了");
    println!(
        "{:>5} {:>6} {:>8} {:>8} {:>8} {:>8} {:>10} {:>6}  混入の疑い",
        "秒", "受信数", "ピーク", "A", "B", "C", "OSメーター", "ミキサー"
    );
    log.line("秒,受信数,受信フレーム,ピーク,A,B,C,OSメーター,ミキサー音量,混入の疑い");
    let start = Instant::now();
    let mut worker: Option<Worker> = None;
    let mut tick = 0;
    while seconds.is_none_or(|limit| start.elapsed().as_secs_f64() < limit) {
        let pid = target.resolve()?;
        let source = pid.map(Source::ProcessTree);
        if worker.as_ref().map(|w| &w.source) != source.as_ref() {
            drop(worker.take());
            match &source {
                Some(source) => {
                    log.note("対象を見つけました。取り込みを開始します");
                    worker = Some(Worker::start(source.clone(), sink.clone()));
                }
                None => log.note("対象が動いていません。待機します"),
            }
        }

        // Windowsのメーターは瞬間値なので、1秒の中で何度か読む
        let (mut os_peak, mut mixer, mut strangers) = (0f32, None, Vec::new());
        for _ in 0..5 {
            std::thread::sleep(Duration::from_millis(150));
            if let Some(audio) = pid.map(tree_audio).transpose()? {
                os_peak = os_peak.max(audio.peak);
                mixer = audio.mixer_level;
                strangers = audio.strangers;
            }
        }
        tick += 1;
        std::thread::sleep(Duration::from_secs(tick).saturating_sub(start.elapsed()));

        if let Some(reason) = worker.as_mut().and_then(Worker::failure) {
            log.note(format!("取り込みが止まりました: {reason}"));
            worker = None;
        }
        let Received {
            mono,
            packets,
            peak,
        } = std::mem::take(&mut *received.lock().unwrap());
        let tone = |hz| db(mix_core::goertzel_amplitude(&mono, hz, 48_000.0));
        let (peak, a, b, c) = if packets == 0 {
            let none = || "-".to_string();
            (none(), none(), none(), none())
        } else {
            (db(peak), tone(TONE_A), tone(TONE_B), tone(CLICK))
        };
        let strangers = strangers.join(" ");
        let mixer = mixer.map_or("-".into(), |level| format!("{:.0}%", level * 100.0));
        println!(
            "{tick:>5} {packets:>6} {peak:>8} {a:>8} {b:>8} {c:>8} {:>10} {mixer:>6}  {strangers}",
            db(os_peak)
        );
        log.line(format!(
            "{tick},{packets},{},{peak},{a},{b},{c},{},{mixer},{strangers}",
            mono.len(),
            db(os_peak)
        ));
    }
    Ok(())
}
