use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ebur128::{EbuR128, Mode};
use mix_core::{
    BLOCK_FRAMES, BLOCK_SAMPLES, Delay, Gate, InputStats, InputWriter, Limiter, SAMPLE_RATE,
    TrackInput, db_to_gain, frames_to_ms, input_pair,
};
use mix_windows::device::{self, DeviceInfo};
use mix_windows::hotkey::{CtrlAltF, Hotkeys};
use mix_windows::stream::{self, Packet, RenderStats, Source};
use mix_windows::{Result, system};
use wasapi::{Direction, Role};

use crate::args::Args;
use crate::common::{CLICK, Log, Sink, Target, Worker, tree_audio};

/// 再生機器への先渡し量(初期値)
pub const QUEUE_MS: usize = 20;
/// 仕様書7.1のピークの上限(初期値)
pub const CEILING_DB: f32 = -3.0;
/// マイクとブラウザのバッファの目標残量
const INPUT_TARGET_MS: f64 = 20.0;

const QUIETER: CtrlAltF = CtrlAltF(7);
const LOUDER: CtrlAltF = CtrlAltF(8);
const GATE: CtrlAltF = CtrlAltF(9);
const SFX: CtrlAltF = CtrlAltF(10);

struct Shared {
    /// ブラウザの送出。起動直後は必ずOFF
    gate: AtomicBool,
    sfx: AtomicBool,
    browser_db_x10: AtomicU32,
}

impl Shared {
    fn browser_db(&self) -> f32 {
        self.browser_db_x10.load(Relaxed) as i32 as f32 / 10.0
    }

    fn change_browser_db(&self, by: i32) {
        let current = self.browser_db_x10.load(Relaxed) as i32;
        self.browser_db_x10
            .store((current + by).clamp(-600, 120) as u32, Relaxed);
    }
}

/// 1つの入力経路の、取り込み側の計測
#[derive(Default)]
struct Feed {
    age_sum: AtomicU64,
    age_count: AtomicU64,
    discontinuities: AtomicU32,
    /// 最後にデータが届いた時刻(無音を含む)
    last_packet: AtomicU64,
    /// 最後に無音でない音が届いた時刻
    last_sound: AtomicU64,
}

impl Feed {
    fn sink(self: &Arc<Self>, mut writer: InputWriter) -> Sink {
        let feed = self.clone();
        Arc::new(Mutex::new(move |packet: Packet| {
            writer.push(packet.samples);
            feed.last_packet.store(packet.arrived, Relaxed);
            if let Some(age) = packet.recorded.and_then(|r| packet.arrived.checked_sub(r)) {
                feed.age_sum.fetch_add(age, Relaxed);
                feed.age_count.fetch_add(1, Relaxed);
            }
            if packet.discontinuity {
                feed.discontinuities.fetch_add(1, Relaxed);
            }
            if packet.samples.iter().any(|s| s.abs() > 1e-5) {
                feed.last_sound.store(packet.arrived, Relaxed);
            }
        }))
    }

    /// 前回からの、録音された時刻と受け取った時刻の差の平均(ms)
    fn take_age_ms(&self) -> Option<f64> {
        let sum = self.age_sum.swap(0, Relaxed) as f64;
        let count = self.age_count.swap(0, Relaxed);
        (count > 0).then(|| sum / count as f64 / 10_000.0)
    }
}

pub fn run(mut args: Args) -> Result<()> {
    let target = args
        .value("--target")?
        .map(|t| Target::parse(&t))
        .transpose()?;
    let mic_name = args.value("--mic")?;
    let mic_gain = db_to_gain(args.number("--mic-db")?.unwrap_or(0.0) as f32);
    let browser_db = args.number("--browser-db")?.unwrap_or(-12.0);
    let limit = args
        .number("--minutes")?
        .map(|m| Duration::from_secs_f64(m * 60.0));
    let clicks = args.flag("--clicks");
    let browser_delay = args.number("--browser-delay-ms")?.unwrap_or(0.0);
    let queue_ms = args
        .number("--queue-ms")?
        .map_or(QUEUE_MS, |ms| ms as usize);
    let names = (args.value("--cable-in")?, args.value("--cable-out")?);
    args.finish()?;
    if target.is_some() {
        system::require_process_loopback()?;
    }
    // Discordなど取り込めない対象は、始める前に断る
    if let Some(target) = &target {
        target.resolve()?;
    }

    let (cable_in, cable_out) = device::find_cable(names.0.as_deref().zip(names.1.as_deref()))?;
    let mic = choose_mic(mic_name.as_deref())?;
    println!("マイク: {}", mic.name);
    println!(
        "出力先: {}(Discordでは「{}」をマイクに選ぶ)",
        cable_in.name, cable_out.name
    );
    if matches!(target, Some(Target::Exe(_) | Target::Pid { .. })) {
        println!(
            "注意: 対象アプリの音がすべて流れます。Web版Discordなどの通話を開いていると、友人の声が本人に返ります"
        );
    }
    let mut log = Log::create("run")?;
    log.line(format!(
        "# 先渡し {queue_ms}ms、ブラウザの遅延 {browser_delay}ms"
    ));
    system::keep_awake();

    let shared = Arc::new(Shared {
        gate: AtomicBool::new(false),
        sfx: AtomicBool::new(false),
        browser_db_x10: AtomicU32::new((browser_db * 10.0) as i32 as u32),
    });
    let _hotkeys = register_hotkeys(&shared);

    let (mic_writer, mic_track) = input_pair(INPUT_TARGET_MS);
    let (browser_writer, browser_track) = input_pair(INPUT_TARGET_MS);
    let (mic_stats, browser_stats) = (mic_track.stats(), browser_track.stats());
    let fixed_delay = mic_track.resampler_delay() + Limiter::LOOKAHEAD;
    let (mic_feed, browser_feed) = (Arc::new(Feed::default()), Arc::new(Feed::default()));
    let mic_sink = mic_feed.sink(mic_writer);
    let browser_sink = browser_feed.sink(browser_writer);

    // 測定用に、マイクとブラウザの音を同じ時間軸で写し取る
    let (tap, mut tapped) = rtrb::RingBuffer::new(SAMPLE_RATE as usize * 4);
    let render_stats = Arc::new(RenderStats::default());
    let stop = Arc::new(AtomicBool::new(false));
    let output = {
        let mixer = Mixer {
            mic: mic_track,
            browser: browser_track,
            mic_gain,
            shared: shared.clone(),
            browser_delay: Delay::new(browser_delay),
            gate: Gate::closed(),
            limiter: Limiter::new(CEILING_DB),
            sfx_position: None,
            tap,
        };
        let (stats, stop) = (render_stats.clone(), stop.clone());
        std::thread::spawn(move || {
            let mut mixer = mixer;
            stream::render(&cable_in.id, queue_ms, BLOCK_FRAMES, &stats, &stop, |out| {
                mixer.process(out)
            })
        })
    };

    log.line("経過秒,送出,マイクLUFS,ブラウザLUFS,マイク遅延推定ms,ブラウザ遅延推定ms,マイク残量ms,ブラウザ残量ms,\
マイク補正ppm,ブラウザ補正ppm,マイク音切れ,ブラウザ音切れ,ブラウザ無音区間,マイク破棄,ブラウザ破棄,\
機器側の抜け,出力音切れ,出力ぎりぎり,出力最長間隔ms,マイク作り直し,ブラウザ作り直し,CPU%,メモリMB");
    let mic_source = Source::Device(mic.id);
    let mut mic_worker = Worker::start(mic_source.clone(), mic_sink.clone());
    let (mut mic_started, mut mic_lost) = (Instant::now(), false);
    let mut browser_worker: Option<Worker> = None;
    let (mut mic_restarts, mut browser_restarts) = (0, 0);
    let mut browser_sounding_since: Option<Instant> = None;
    let mut browser_started = 0;
    let mut mixer_level = None;
    let mut watch_failed = false;
    let mut waiting = false;
    let mut analysis = Analysis::new(clicks)?;
    let mut history: Vec<Sample> = Vec::new();
    let mut cable_volume = None;
    let start = Instant::now();
    let cores = std::thread::available_parallelism().map_or(1, usize::from) as f64;
    let (mut cpu_at, mut cpu_used) = (Instant::now(), system::cpu_seconds());
    let mut second = 0u64;

    while limit.is_none_or(|limit| start.elapsed() < limit) {
        std::thread::sleep(Duration::from_millis(100));
        analysis.drain(&mut tapped, &mut log);
        if output.is_finished() {
            break;
        }
        if start.elapsed().as_secs() == second {
            continue;
        }
        second = start.elapsed().as_secs();

        let mic_quiet = seconds_since(mic_feed.last_packet.load(Relaxed));
        if mic_lost && mic_quiet < 1.0 {
            log.note(format!("{second}秒: マイクが復帰しました"));
            mic_lost = false;
        }
        // マイクは無音でもデータが届き続ける。エラーなしで止まった場合も作り直す
        let failure = mic_worker.failure().or_else(|| {
            let stalled = mic_quiet > 3.0 && mic_started.elapsed() > Duration::from_secs(3);
            stalled.then(|| "データが届きません".to_string())
        });
        if let Some(reason) = failure {
            if !mic_lost {
                log.note(format!(
                    "{second}秒: マイクが止まりました({reason})。再接続を試みます"
                ));
            }
            mic_lost = true;
            mic_restarts += 1;
            mic_worker.stop();
            mic_worker = Worker::start(mic_source.clone(), mic_sink.clone());
            mic_started = Instant::now();
            mic_stats.reconnected.store(true, Relaxed);
        }

        if let Some(target) = &target {
            // 機器やプロセスの変化で一時的に調べられなくても、測定は続ける
            let source = target.resolve().unwrap_or(None).map(Source::ProcessTree);
            if let Some(reason) = browser_worker.as_mut().and_then(Worker::failure) {
                log.note(format!(
                    "{second}秒: ブラウザの取り込みが止まりました({reason})"
                ));
                browser_restarts += 1;
                browser_worker = None;
            }
            if browser_worker.as_ref().map(|w| &w.source) != source.as_ref() {
                drop(browser_worker.take());
                browser_sounding_since = None;
                if source.is_some() {
                    log.note(format!("{second}秒: 対象を見つけました"));
                }
                browser_started = system::now_100ns();
                browser_stats.reconnected.store(true, Relaxed);
                browser_worker = source.map(|s| Worker::start(s, browser_sink.clone()));
            }
            if browser_worker.is_none() && !waiting {
                log.note(format!("{second}秒: 対象が動いていません。待機します"));
                // 専用ブラウザなら開き直しても同じ対象だと分かるが、手動で選んだアプリは分からない
                if !matches!(target, Target::Music(_)) && shared.gate.swap(false, Relaxed) {
                    log.note("手動で選んだアプリが終了したため、送出をOFFにしました");
                }
            }
            waiting = browser_worker.is_none();

            let audio = match browser_worker.as_ref().map(|w| &w.source) {
                Some(Source::ProcessTree(pid)) => Some(tree_audio(*pid)),
                _ => None,
            };
            if let Some(Err(reason)) = &audio
                && !watch_failed
            {
                log.note(format!(
                    "{second}秒: {reason}。混入と停止の監視が働きません"
                ));
                watch_failed = true;
            }
            if let Some(Ok(audio)) = audio {
                if !audio.strangers.is_empty() && shared.gate.swap(false, Relaxed) {
                    log.note(format!(
                        "{second}秒: ブラウザ以外の音({})が混ざるため、送出をOFFにしました",
                        audio.strangers.join(" ")
                    ));
                }
                if let Some(level) = audio.mixer_level
                    && mixer_level != Some(level)
                {
                    if level < 1.0 {
                        log.note(format!(
                            "{second}秒: 音量ミキサーで対象が{:.0}%です。相手に届く音も小さくなります",
                            level * 100.0
                        ));
                    } else if mixer_level.is_some() {
                        log.note(format!("{second}秒: 音量ミキサーが100%に戻りました"));
                    }
                    mixer_level = Some(level);
                }

                // 実機では、無音の間もデータが毎秒約100回届いた。届いていたものが止まったら故障
                let packet_at = browser_feed.last_packet.load(Relaxed);
                let stopped = packet_at > browser_started && seconds_since(packet_at) > 3.0;
                // データは届くが中身が無音のままの場合。ミキサーのミュートと取り違えない
                let silent = if audio.expected_peak < 1e-3 {
                    browser_sounding_since = None;
                    false
                } else {
                    let since = browser_sounding_since.get_or_insert_with(Instant::now);
                    since.elapsed() > Duration::from_secs(10)
                        && seconds_since(browser_feed.last_sound.load(Relaxed)) > 10.0
                };
                if stopped || silent {
                    let reason = if stopped {
                        "データが止まりました"
                    } else {
                        "再生中なのに無音です"
                    };
                    log.note(format!("{second}秒: {reason}。取り込みを作り直します"));
                    browser_restarts += 1;
                    browser_sounding_since = None;
                    drop(browser_worker.take());
                }
            }
        }

        if !second.is_multiple_of(10) {
            continue;
        }
        if let Ok(volume) = device::endpoint_volume(&cable_out.id) {
            if cable_volume.is_some_and(|before| before != volume) {
                log.note(format!(
                    "{second}秒: CABLE Outputの音量が変わりました(V15:検出できる)"
                ));
            }
            cable_volume = Some(volume);
        }
        let elapsed = cpu_at.elapsed().as_secs_f64();
        let used = system::cpu_seconds();
        let cpu = (used - cpu_used) / elapsed / cores * 100.0;
        (cpu_at, cpu_used) = (Instant::now(), used);
        let after_input = frames_to_ms(fixed_delay as f64 + render_stats.average_queued_frames());
        let path = |feed: &Feed, stats: &InputStats| {
            feed.take_age_ms()
                .map(|age| age + frames_to_ms(stats.fill_frames.load(Relaxed) as f64) + after_input)
        };
        let sample = Sample {
            second,
            mic_ms: path(&mic_feed, &mic_stats),
            browser_ms: path(&browser_feed, &browser_stats).map(|ms| ms + browser_delay),
            memory: system::memory_mb(),
            cpu,
        };
        let (mic_lufs, browser_lufs) = analysis.loudness();
        let gate = shared.gate.load(Relaxed);
        let show = |value: Option<f64>| value.map_or("-".into(), |v| format!("{v:.1}"));
        println!(
            "{:>6}秒 送出{} 声{} 音楽{} LUFS | 遅延推定 マイク{} ブラウザ{}ms | 音切れ {}/{}/{} | CPU{:.1}% {:.1}MB",
            second,
            if gate { "ON " } else { "OFF" },
            show(mic_lufs),
            show(browser_lufs),
            show(sample.mic_ms),
            show(sample.browser_ms),
            mic_stats.short_gaps.load(Relaxed),
            browser_stats.short_gaps.load(Relaxed),
            render_stats.underruns.load(Relaxed),
            cpu,
            sample.memory,
        );
        let fill = |s: &InputStats| frames_to_ms(s.fill_frames.load(Relaxed) as f64);
        let ppm = |s: &InputStats| s.ppm_x10.load(Relaxed) as f64 / 10.0;
        let lost =
            |s: &InputStats| s.dropped_frames.load(Relaxed) + s.overflow_frames.load(Relaxed);
        log.line(format!(
            "{second},{},{},{},{},{},{:.1},{:.1},{:.1},{:.1},{},{},{},{},{},{},{},{},{:.1},{mic_restarts},{browser_restarts},{cpu:.2},{:.2}",
            if gate { "ON" } else { "OFF" },
            show(mic_lufs), show(browser_lufs), show(sample.mic_ms), show(sample.browser_ms),
            fill(&mic_stats), fill(&browser_stats), ppm(&mic_stats), ppm(&browser_stats),
            mic_stats.short_gaps.load(Relaxed), browser_stats.short_gaps.load(Relaxed),
            browser_stats.idle_gaps.load(Relaxed), lost(&mic_stats), lost(&browser_stats),
            mic_feed.discontinuities.load(Relaxed) + browser_feed.discontinuities.load(Relaxed),
            render_stats.underruns.load(Relaxed), render_stats.near_misses.load(Relaxed),
            render_stats.longest_wait.swap(0, Relaxed) as f64 / 10_000.0, sample.memory,
        ));
        history.push(sample);
    }

    stop.store(true, Relaxed);
    let result = output
        .join()
        .map_err(|_| "再生スレッドが異常終了しました")?;
    summarize(&history, &mut log);
    analysis.summarize(&mut log);
    result
}

fn seconds_since(time: u64) -> f64 {
    system::now_100ns().saturating_sub(time) as f64 / 1e7
}

fn choose_mic(name: Option<&str>) -> Result<DeviceInfo> {
    let mic = match name {
        Some(part) => device::list(Direction::Capture)?
            .into_iter()
            .find(|d| d.name.contains(part))
            .ok_or_else(|| format!("「{part}」を含むマイクがありません"))?,
        None => device::default(Direction::Capture, Role::Communications)?,
    };
    if mic.is_virtual_cable() {
        return Err(
            "マイクに仮想ケーブルが選ばれています。--mic で実際のマイクを指定してください".into(),
        );
    }
    Ok(mic)
}

fn register_hotkeys(shared: &Arc<Shared>) -> Hotkeys {
    let shared = shared.clone();
    let hotkeys = Hotkeys::register(&[QUIETER, LOUDER, GATE, SFX], move |key| match key {
        GATE => {
            let open = !shared.gate.fetch_xor(true, Relaxed);
            println!(
                "ブラウザの送出: {}",
                if open { "ON(VCに流れます)" } else { "OFF" }
            );
        }
        SFX => shared.sfx.store(true, Relaxed),
        _ => {
            shared.change_browser_db(if key == LOUDER { 30 } else { -30 });
            println!("ブラウザの音量: {:+.0}dB", shared.browser_db());
        }
    });
    println!("Ctrl+Alt+F9 送出ON/OFF、F10 テスト音、F7/F8 ブラウザの音量 -3/+3dB、Ctrl+C で終了");
    for key in &hotkeys.failed {
        println!(
            "Ctrl+Alt+F{} は登録できません。ほかのアプリが使用中の可能性があります",
            key.0
        );
    }
    hotkeys
}

struct Mixer {
    mic: TrackInput,
    browser: TrackInput,
    mic_gain: f32,
    shared: Arc<Shared>,
    browser_delay: Delay,
    gate: Gate,
    limiter: Limiter,
    sfx_position: Option<usize>,
    tap: rtrb::Producer<f32>,
}

impl Mixer {
    fn process(&mut self, out: &mut [f32]) {
        let mut browser = [0f32; BLOCK_SAMPLES];
        self.mic.read_block(out);
        self.browser.read_block(&mut browser);
        self.browser_delay.process(&mut browser);
        let browser_gain = db_to_gain(self.shared.browser_db());
        for (mic, browser) in out.iter_mut().zip(&mut browser) {
            *mic *= self.mic_gain;
            *browser *= browser_gain;
        }

        // 満杯なら1ブロック丸ごと捨てる。2つの経路の時間軸はずれない
        if let Ok(chunk) = self.tap.write_chunk_uninit(BLOCK_FRAMES * 2) {
            let pairs = out.chunks_exact(2).zip(browser.chunks_exact(2));
            chunk.fill_from_iter(
                pairs.flat_map(|(m, b)| [(m[0] + m[1]) / 2.0, (b[0] + b[1]) / 2.0]),
            );
        }

        self.gate
            .process(&mut browser, self.shared.gate.load(Relaxed));
        if self.shared.sfx.swap(false, Relaxed) {
            self.sfx_position = Some(0);
        }
        for (frame, browser) in out.chunks_exact_mut(2).zip(browser.chunks_exact(2)) {
            let sfx = self.next_test_sound();
            frame[0] += browser[0] + sfx;
            frame[1] += browser[1] + sfx;
        }
        self.limiter.process(out);
    }

    /// 0.2秒の「ポン」
    fn next_test_sound(&mut self) -> f32 {
        const LENGTH: usize = SAMPLE_RATE as usize / 5;
        let Some(position) = self.sfx_position else {
            return 0.0;
        };
        self.sfx_position = (position + 1 < LENGTH).then_some(position + 1);
        let fade = 1.0 - position as f32 / LENGTH as f32;
        let phase = std::f32::consts::TAU * 880.0 * position as f32 / SAMPLE_RATE as f32;
        0.25 * fade * phase.sin()
    }
}

/// 写し取った音から、聞こえる大きさと、マイクとブラウザのずれを求める。
struct Analysis {
    mic: EbuR128,
    browser: EbuR128,
    clicks: Option<Clicks>,
}

#[derive(Default)]
struct Clicks {
    mic: Vec<f32>,
    browser: Vec<f32>,
    offsets: Vec<f64>,
}

impl Analysis {
    fn new(clicks: bool) -> Result<Self> {
        let meter = || {
            EbuR128::new(1, SAMPLE_RATE, Mode::S).map_err(|e| format!("音量計を作れません: {e}"))
        };
        Ok(Self {
            mic: meter()?,
            browser: meter()?,
            clicks: clicks.then(Clicks::default),
        })
    }

    fn drain(&mut self, tapped: &mut rtrb::Consumer<f32>, log: &mut Log) {
        let available = tapped.slots() / 2 * 2;
        let Ok(chunk) = tapped.read_chunk(available) else {
            return;
        };
        let (mut mic, mut browser) = (Vec::new(), Vec::new());
        for (index, sample) in chunk.into_iter().enumerate() {
            if index % 2 == 0 {
                mic.push(sample)
            } else {
                browser.push(sample)
            }
        }
        let _ = self.mic.add_frames_f32(&mic);
        let _ = self.browser.add_frames_f32(&browser);
        if let Some(clicks) = &mut self.clicks {
            clicks.mic.extend(mic);
            clicks.browser.extend(browser);
            while let Some(measured) = clicks.next() {
                if let Some(offset) = measured {
                    println!("ずれ: {offset:+.1}ms");
                    log.line(format!("# ずれ {offset:+.1}"));
                    clicks.offsets.push(offset);
                }
            }
        }
    }

    /// 直近3秒の大きさ。無音なら `None`
    fn loudness(&self) -> (Option<f64>, Option<f64>) {
        let read = |meter: &EbuR128| meter.loudness_shortterm().ok().filter(|l| *l > -70.0);
        (read(&self.mic), read(&self.browser))
    }

    fn summarize(self, log: &mut Log) {
        let Some(Clicks { mut offsets, .. }) = self.clicks else {
            return;
        };
        if offsets.is_empty() {
            log.note(
                "V5 ずれ: 測定できませんでした。ヘッドホンをマイクに近づけ、音量を確認してください",
            );
            return;
        }
        offsets.sort_by(f64::total_cmp);
        let at = |ratio| crate::common::percentile(&offsets, ratio);
        log.note(format!(
            "V5 ずれ(プラスはマイクが遅い): 中央値{:+.1}ms、範囲{:+.1}〜{:+.1}ms、{}回",
            at(0.5),
            offsets[0],
            at(1.0),
            offsets.len()
        ));
    }
}

impl Clicks {
    /// マイク側を前後0.4秒の範囲で探す
    const SEARCH: usize = SAMPLE_RATE as usize * 2 / 5;
    /// 合図音の間隔(2秒)
    const HOP: usize = SAMPLE_RATE as usize * 2;

    /// 2秒分を調べる。音が足りなければ `None`、合図音が見つからなければ `Some(None)`
    fn next(&mut self) -> Option<Option<f64>> {
        if self.browser.len() < Self::HOP + 2 * Self::SEARCH {
            return None;
        }
        let rate = SAMPLE_RATE as f64;
        let window = &self.browser[Self::SEARCH..Self::SEARCH + Self::HOP];
        let offset = mix_core::burst_onset(window, CLICK, rate).and_then(|onset| {
            // windowの先頭はSEARCHずれているので、onsetがそのままマイク側の探し始めになる
            let nearby = &self.mic[onset..onset + 2 * Self::SEARCH];
            let found = mix_core::burst_onset(nearby, CLICK, rate)?;
            Some((found as f64 - Self::SEARCH as f64) * 1000.0 / rate)
        });
        self.browser.drain(..Self::HOP);
        self.mic.drain(..Self::HOP);
        Some(offset)
    }
}

struct Sample {
    second: u64,
    mic_ms: Option<f64>,
    browser_ms: Option<f64>,
    memory: f64,
    cpu: f64,
}

/// 落ち着いた後(10分後、短い測定なら1分後)と終了時を比べる。
fn summarize(history: &[Sample], log: &mut Log) {
    let Some(last) = history.last() else { return };
    let settled = if last.second > 1200 { 600 } else { 60 };
    let Some(first) = history
        .iter()
        .find(|s| s.second >= settled && s.second < last.second)
    else {
        log.note("測定時間が短いため、増加の判定はできません(2分以上必要)");
        return;
    };
    let change = |from: Option<f64>, to: Option<f64>| match (from, to) {
        (Some(from), Some(to)) => format!("{from:.1} → {to:.1}ms({:+.1})", to - from),
        _ => "測定なし".into(),
    };
    log.note(format!(
        "--- {}秒と{}秒の比較 ---",
        first.second, last.second
    ));
    log.note(format!(
        "マイク遅延推定(VB-CABLEを除く): {}",
        change(first.mic_ms, last.mic_ms)
    ));
    log.note(format!(
        "ブラウザ遅延推定(VB-CABLEを除く): {}",
        change(first.browser_ms, last.browser_ms)
    ));
    log.note(format!(
        "メモリ: {:.1} → {:.1}MB({:+.1})",
        first.memory,
        last.memory,
        last.memory - first.memory
    ));
    let average = history.iter().map(|s| s.cpu).sum::<f64>() / history.len() as f64;
    let peak = history.iter().map(|s| s.cpu).fold(0.0, f64::max);
    log.note(format!(
        "CPU(PC全体に対する割合): 平均{average:.2}%、最大{peak:.2}%"
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn click_offset_is_measured_with_sign() {
        let track = |delay: isize, level: f32| -> Vec<f32> {
            let mut samples = vec![0.0; SAMPLE_RATE as usize * 11];
            for click in 0..5isize {
                let start = 30_000 + click * 96_000 + delay;
                for i in 0..960 {
                    let phase = std::f64::consts::TAU * CLICK * i as f64 / SAMPLE_RATE as f64;
                    samples[start as usize + i] = level * phase.sin() as f32;
                }
            }
            samples
        };
        for (delay, expected) in [(1200, 25.0), (-720, -15.0)] {
            let mut clicks = Clicks {
                browser: track(0, 0.3),
                mic: track(delay, 0.02),
                offsets: Vec::new(),
            };
            let measured: Vec<f64> = std::iter::from_fn(|| clicks.next()).flatten().collect();
            assert!(measured.len() >= 4);
            assert!(
                measured.iter().all(|m| (m - expected).abs() < 1.0),
                "{measured:?}"
            );
        }
    }
}
