use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mix_core::{BLOCK_FRAMES, Gate, Limiter, SAMPLE_RATE};
use mix_windows::device::DeviceInfo;
use mix_windows::hotkey::{Hotkey, Hotkeys};
use mix_windows::stream::{self, Packet, RenderStats, Source};
use mix_windows::system::now_100ns;
use mix_windows::{Result, device};

use crate::args::Args;
use crate::common::{Log, Sink, Worker, percentile};
use crate::run::{CEILING_DB, QUEUE_MS};

const SFX_KEY: Hotkey = Hotkey::ctrl_alt_f(10);
const LEVEL: f32 = 0.5;

#[derive(Default)]
struct Shared {
    sfx: AtomicBool,
    gate: AtomicBool,
    /// ミキサーが効果音を作り始めた時刻
    sfx_made: AtomicU64,
}

/// 届いた音。時刻は100ナノ秒単位
struct Chunk {
    arrived: u64,
    /// CABLE Outputが先頭フレームを記録した時刻
    recorded: Option<u64>,
    mono: Vec<f32>,
}

type Received = Arc<Mutex<Vec<Chunk>>>;

/// 効果音と送出切替が、CABLE Outputに現れるまでの時間を測る。
/// 録音側で受け取れた時刻を使うので、Discordが受け取る条件に近い。
pub fn latency(mut args: Args) -> Result<()> {
    let count = args.number("--count")?.unwrap_or(100.0) as usize;
    let queue_ms = args
        .number("--queue-ms")?
        .map_or(QUEUE_MS, |ms| ms as usize);
    let names = (args.value("--cable-in")?, args.value("--cable-out")?);
    args.finish()?;
    let names = names.0.as_deref().zip(names.1.as_deref());
    let (cable_in, cable_out) = device::find_cable(names)?;
    let mut log = Log::create("latency")?;
    let rate = |device: &DeviceInfo| {
        device
            .sample_rate
            .map_or("不明".into(), |r| format!("{r}Hz"))
    };
    log.note(format!(
        "先渡し {queue_ms}ms、CABLE Input {}、CABLE Output {}",
        rate(&cable_in),
        rate(&cable_out)
    ));
    println!("終わるまで、キーボードに触らないでください(Discordの通話からは抜けておいてください)");

    let shared = Arc::new(Shared::default());
    let received = Received::default();
    let sink: Sink = {
        let received = received.clone();
        Arc::new(Mutex::new(move |packet: Packet| {
            let mono = packet
                .samples
                .chunks_exact(2)
                .map(|f| f[0].abs().max(f[1].abs()))
                .collect();
            received.lock().unwrap().push(Chunk {
                arrived: packet.arrived,
                recorded: packet.recorded,
                mono,
            });
        }))
    };
    let mut capture = Worker::start(Source::Device(cable_out.id), sink);
    let hotkeys = {
        let shared = shared.clone();
        Hotkeys::register(&[SFX_KEY], move |_| shared.sfx.store(true, Relaxed))
    };
    if !hotkeys.failed.is_empty() {
        return Err(format!(
            "Ctrl+Alt+F{} をほかのアプリが使用中です",
            crate::common::f_number(SFX_KEY)
        ));
    }

    let stop = Arc::new(AtomicBool::new(false));
    let stats = Arc::new(RenderStats::default());
    let output = {
        let (shared, stats, stop) = (shared.clone(), stats.clone(), stop.clone());
        std::thread::spawn(move || {
            let mut gate = Gate::closed();
            let mut limiter = Limiter::new(CEILING_DB);
            let (mut phase, mut sfx_left) = (0usize, 0usize);
            stream::render(&cable_in.id, queue_ms, BLOCK_FRAMES, &stats, &stop, |out| {
                if shared.sfx.swap(false, Relaxed) {
                    shared.sfx_made.store(now_100ns(), Relaxed);
                    sfx_left = SAMPLE_RATE as usize / 20;
                }
                let step = std::f32::consts::TAU * 3000.0 / SAMPLE_RATE as f32;
                for frame in out.chunks_exact_mut(2) {
                    frame.fill(LEVEL * (phase as f32 * step).cos());
                    phase = (phase + 1) % 16; // 3000Hzは16フレームで1周期
                }
                let mut sfx = [0f32; mix_core::BLOCK_SAMPLES];
                for (to, from) in sfx
                    .chunks_exact_mut(2)
                    .zip(out.chunks_exact(2))
                    .take(sfx_left)
                {
                    to.copy_from_slice(from);
                }
                sfx_left = sfx_left.saturating_sub(BLOCK_FRAMES);
                gate.process(out, shared.gate.load(Relaxed));
                for (out, sfx) in out.iter_mut().zip(sfx) {
                    *out += sfx;
                }
                limiter.process(out);
            })
        })
    };
    std::thread::sleep(Duration::from_secs(2));

    // 指定した時刻より後に届いた音と、各フレームの(受信時刻, 記録時刻)
    let collect = |since: u64| {
        let mut times = Vec::new();
        let mut samples = Vec::new();
        for chunk in received
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.arrived >= since)
        {
            times.extend((0..chunk.mono.len() as u64).map(|frame| {
                let recorded = chunk
                    .recorded
                    .map(|t| t + frame * 10_000_000 / SAMPLE_RATE as u64);
                (chunk.arrived, recorded)
            }));
            samples.extend_from_slice(&chunk.mono);
        }
        (times, samples)
    };
    let ms = |from: u64, to: u64| (to as f64 - from as f64) / 10_000.0;
    // 処理の周期と測定の間隔がそろわないよう、待ち時間を少しずつ変える
    let rest = |trial: usize| {
        std::thread::sleep(Duration::from_micros(
            300_000 + (trial as u64 * 3_700) % 10_000,
        ));
        received.lock().unwrap().clear();
    };

    let mut sfx = Trials::new("効果音:キー操作から受信まで", 100.0, 0.95);
    let mut key = Trials::new("  うち キー操作から音の生成まで", f64::NAN, 0.95);
    // 先渡しとリミッター(約3ms)を含む。それらを引いた残りが、VB-CABLEとWindowsの分
    let mut cable = Trials::new("  うち 音の生成からCABLE Outputの記録まで", f64::NAN, 0.95);
    let mut reading = Trials::new("  うち 記録から受信まで", f64::NAN, 0.95);
    for trial in 0..count {
        rest(trial);
        let pressed = now_100ns();
        if !SFX_KEY.press_for_test() {
            return Err("キー操作を合成できません".into());
        }
        std::thread::sleep(Duration::from_millis(500));
        let (times, samples) = collect(pressed);
        match mix_core::first_above(&samples, LEVEL * 0.1) {
            Some(index) => {
                let made = shared.sfx_made.load(Relaxed);
                let (arrived, recorded) = times[index];
                sfx.add(ms(pressed, arrived));
                key.add(ms(pressed, made));
                match recorded {
                    Some(recorded) => {
                        cable.add(ms(made, recorded));
                        reading.add(ms(recorded, arrived));
                    }
                    None => reading.missed += 1,
                }
            }
            None => sfx.missed += 1,
        }
        if trial == 4 && sfx.values.is_empty() {
            let reason = capture.failure().unwrap_or_else(|| {
                "合図音が届きません。infoコマンドで、CABLE InputとCABLE Outputの音量とミュートを確認してください".into()
            });
            return Err(reason);
        }
    }

    let mut on = Trials::new("送出ON:切替から90%の音量で届くまで", 200.0, 1.0);
    let mut off = Trials::new("送出OFF:切替から完全に消えるまで", 200.0, 1.0);
    for trial in 0..count.div_ceil(2) {
        for (open, trials) in [(true, &mut on), (false, &mut off)] {
            rest(trial);
            let switched = now_100ns();
            shared.gate.store(open, Relaxed);
            std::thread::sleep(Duration::from_millis(500));
            let (times, samples) = collect(switched);
            let index = if open {
                mix_core::first_above(&samples, LEVEL * 0.9)
            } else {
                // 最後まで鳴り続けていたら、消えていないので失敗
                mix_core::last_above(&samples, LEVEL * 0.01)
                    .filter(|index| index + SAMPLE_RATE as usize / 10 < samples.len())
            };
            match index {
                Some(index) => trials.add(ms(switched, times[index].0)),
                None => trials.missed += 1,
            }
        }
    }

    stop.store(true, Relaxed);
    let finished = output
        .join()
        .map_err(|_| "再生スレッドが異常終了しました")?;
    log.line("項目,回数,失敗,中央値ms,95%ms,最大ms,目標ms,判定");
    for trials in [sfx, key, cable, reading, on, off] {
        trials.report(&mut log);
    }
    log.note(format!(
        "出力側の先渡し: 平均{:.1}ms、音切れ{}回、ぎりぎり{}回、書き込みの最長間隔{:.1}ms、音声用の優先度: {}",
        mix_core::frames_to_ms(stats.average_queued_frames()),
        stats.underruns.load(Relaxed),
        stats.near_misses.load(Relaxed),
        stats.longest_wait.load(Relaxed) as f64 / 10_000.0,
        if stats.mmcss.load(Relaxed) {
            "有効"
        } else {
            "無効"
        },
    ));
    log.note("キーボード本体の遅延と、Discordより先の遅延は含みません");
    finished
}

pub struct Trials {
    name: &'static str,
    goal: f64,
    /// 目標と比べる位置(0.95なら95%の値、1.0なら最大値)
    judged_at: f64,
    pub values: Vec<f64>,
    pub missed: usize,
}

impl Trials {
    pub fn new(name: &'static str, goal: f64, judged_at: f64) -> Self {
        Self {
            name,
            goal,
            judged_at,
            values: Vec::new(),
            missed: 0,
        }
    }

    pub fn add(&mut self, value: f64) {
        self.values.push(value);
    }

    pub fn report(mut self, log: &mut Log) {
        self.values.sort_by(f64::total_cmp);
        if self.values.is_empty() {
            log.note(format!(
                "{}: 測定できませんでした(失敗{}回)",
                self.name, self.missed
            ));
            return;
        }
        let at = |ratio| percentile(&self.values, ratio);
        let verdict = if self.goal.is_nan() {
            "内訳"
        } else if self.missed == 0 && at(self.judged_at) <= self.goal {
            "合格"
        } else {
            "不合格"
        };
        println!(
            "{}: 中央値{:.1}ms / 95%値{:.1}ms / 最大{:.1}ms({}回、失敗{}回)→ {verdict}",
            self.name,
            at(0.5),
            at(0.95),
            at(1.0),
            self.values.len(),
            self.missed
        );
        log.line(format!(
            "{},{},{},{:.2},{:.2},{:.2},{},{verdict}",
            self.name.trim(),
            self.values.len(),
            self.missed,
            at(0.5),
            at(0.95),
            at(1.0),
            self.goal
        ));
    }
}
