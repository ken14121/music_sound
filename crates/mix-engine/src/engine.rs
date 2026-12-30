//! Windowsの機器とミキサーをつなぎ、抜き差しや開き直しから自動で復帰させる。

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use mix_core::{
    BLOCK_FRAMES, ClickOffset, Delay, InputStats, InputWriter, Limiter, SAMPLE_RATE, TrackInput,
    frames_to_ms, gain_to_db,
};
use mix_windows::browser::Browser;
use mix_windows::device::{self, DeviceInfo};
use mix_windows::hotkey::{Hotkey, Hotkeys};
use mix_windows::process::{self, ProcessTable};
use mix_windows::stream::{self, Packet, RenderStats, Source};
use mix_windows::{Result, system};
use serde::Serialize;
use wasapi::{Direction, Role};

use crate::apps::{AppClass, classify};
use crate::mixer::{MixCommand, Mixer, MixerHandle, MixerParts, RecordingState};
use crate::settings::{Action, EngineSettings, MixSettings, TargetSetting};
use crate::sfx::{Clip, SfxSource};
use crate::shortcut::Shortcut;

/// 再生機器への先渡し量(通常、遅延を優先)
const QUEUE_MS: usize = 20;
const LOW_LATENCY_QUEUE_MS: usize = 10;
const RETRY_FIRST: Duration = Duration::from_millis(200);
const RETRY_MAX: Duration = Duration::from_secs(2);

/// つながっている相手の状態
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum LinkState {
    /// 使わない設定になっている
    #[default]
    Off,
    Connecting,
    /// 対象がまだ動いていない
    Waiting,
    #[serde(rename_all = "camelCase")]
    Running {
        name: String,
    },
    #[serde(rename_all = "camelCase")]
    Failed {
        reason: String,
    },
}

/// 利用者に知らせる注意。同じものが続く間は出し続ける。
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum Warning {
    /// 音量ミキサーで対象が下げられている
    #[serde(rename_all = "camelCase")]
    BrowserVolumeLowered { percent: u32 },
    /// 自分には聞こえないのに、友人には流れ続けている
    MutedWhileSending,
    /// 対象のブラウザでWeb版Discordを開いている
    DiscordInBrowser,
    #[serde(rename_all = "camelCase")]
    CableVolumeLowered { percent: u32 },
    /// 混入の監視ができていない
    #[serde(rename_all = "camelCase")]
    WatchFailed { reason: String },
    #[serde(rename_all = "camelCase")]
    HotkeysUnavailable { keys: Vec<Shortcut> },
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Notice {
    pub number: u64,
    pub important: bool,
    pub text: String,
}

/// 測定(声の大きさ、マイクとブラウザのずれ)の状態
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum Measurement {
    #[default]
    Idle,
    #[serde(rename_all = "camelCase")]
    Voice { progress: f32 },
    #[serde(rename_all = "camelCase")]
    VoiceDone { lufs: f32, recommended_mic_db: f32 },
    #[serde(rename_all = "camelCase")]
    Alignment { found: usize },
    #[serde(rename_all = "camelCase")]
    AlignmentDone { delay_ms: f32 },
    #[serde(rename_all = "camelCase")]
    Failed { reason: String },
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Playing {
    pub id: String,
    pub name: String,
}

/// 画面に見せる現在の様子
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub browser_supported: bool,
    pub os_build: u32,
    pub cable: LinkState,
    pub mic: LinkState,
    pub headphones: LinkState,
    pub browser: LinkState,
    pub gate_open: bool,
    /// 実際に相手へ出ている音
    pub sending_mic: bool,
    pub sending_browser: bool,
    pub playing: Vec<Playing>,
    pub ducking: bool,
    pub mic_peak_db: f32,
    pub browser_peak_db: f32,
    pub sfx_peak_db: f32,
    pub out_peak_db: f32,
    pub mic_lufs: f32,
    pub browser_lufs: f32,
    pub out_lufs: f32,
    /// 聞こえる大きさの上限で下げている量(0以下)
    pub browser_cap_db: f32,
    pub recording: RecordingState,
    pub recording_seconds: f32,
    pub measurement: Measurement,
    pub warnings: Vec<Warning>,
    pub mix: MixSettings,
    pub diagnostics: Diagnostics,
}

/// 診断用の数値
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Diagnostics {
    /// VB-CABLE内部を含まない推定値
    pub mic_latency_ms: Option<f32>,
    pub browser_latency_ms: Option<f32>,
    pub mic_fill_ms: f32,
    pub browser_fill_ms: f32,
    pub mic_ppm: f32,
    pub browser_ppm: f32,
    pub mic_gaps: u32,
    pub browser_gaps: u32,
    pub dropped_frames: u64,
    pub output_underruns: u32,
    pub output_near_misses: u32,
    pub output_longest_wait_ms: f32,
    pub mic_restarts: u32,
    pub browser_restarts: u32,
}

/// 手動で選べるアプリの一覧の1行
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppEntry {
    pub pid: u32,
    pub started_at: u64,
    pub exe: String,
    pub class: AppClass,
    pub selectable: bool,
    pub active: bool,
}

#[derive(Default)]
struct Links {
    cable: LinkState,
    mic: LinkState,
    headphones: LinkState,
    browser: LinkState,
    warnings: Vec<Warning>,
    hotkeys_failed: Vec<Shortcut>,
    measurement: Measurement,
    diagnostics: Diagnostics,
    notices: VecDeque<Notice>,
    notice_count: u64,
}

struct Shared {
    settings: Mutex<EngineSettings>,
    links: Mutex<Links>,
    handle: MixerHandle,
    clips: Mutex<HashMap<String, Arc<Clip>>>,
    /// 再生中の番号と効果音の対応
    instances: Mutex<HashMap<u64, Playing>>,
    next_number: AtomicU64,
    measure: Mutex<Option<Measuring>>,
    quit: AtomicBool,
    /// 設定が変わったので、つなぎ直す
    reopen_output: AtomicBool,
    reopen_headphones: AtomicBool,
    /// ミキサーが止まっている間に届かなかった設定を、送り直す
    resend_mix: AtomicBool,
}

enum Measuring {
    Voice {
        meter: Box<ebur128::EbuR128>,
        frames: usize,
    },
    Alignment {
        clicks: ClickOffset,
        offsets: Vec<f64>,
        started: Instant,
        applied_ms: f32,
    },
}

fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // どこかのスレッドが異常終了しても、ほかの音は止めない
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared {
    fn settings(&self) -> EngineSettings {
        lock(&self.settings).clone()
    }

    fn notice(&self, important: bool, text: impl Into<String>) {
        let mut links = lock(&self.links);
        links.notice_count += 1;
        let number = links.notice_count;
        if links.notices.len() == 100 {
            links.notices.pop_front();
        }
        links.notices.push_back(Notice {
            number,
            important,
            text: text.into(),
        });
    }

    /// 送出を止め、理由を知らせる。
    fn close_gate(&self, reason: &str) {
        if self.handle.status.gate_open.swap(false, Relaxed) {
            self.notice(true, format!("ブラウザの送出をOFFにしました:{reason}"));
        }
    }

    fn act(&self, action: &Action) -> Result<()> {
        let status = &self.handle.status;
        match action {
            Action::ToggleBrowser => {
                status.gate_open.fetch_xor(true, Relaxed);
            }
            Action::StopSfx => {
                self.handle.send(MixCommand::StopAllSfx);
            }
            Action::Panic => {
                self.handle.set_gate(false);
                self.handle.send(MixCommand::StopAllSfx);
            }
            Action::ToggleMicMute => {
                let mut settings = lock(&self.settings);
                settings.mix.mic_muted ^= true;
                self.handle.send(MixCommand::Params(settings.mix.params()));
            }
            Action::PlaySfx { id } => self.play(id)?,
        }
        Ok(())
    }

    fn play(&self, id: &str) -> Result<()> {
        if !matches!(lock(&self.links).cable, LinkState::Running { .. }) {
            return Err("VB-CABLEにつながっていないため、効果音を鳴らせません".into());
        }
        let clip = lock(&self.clips)
            .get(id)
            .cloned()
            .ok_or("この効果音は、まだ読み込まれていません")?;
        let instance = self.next_number.fetch_add(1, Relaxed);
        {
            let mut instances = lock(&self.instances);
            if instances.len() > 1000 {
                instances.retain(|number, _| number + 100 > instance);
            }
            instances.insert(
                instance,
                Playing {
                    id: id.to_owned(),
                    name: clip.source.name.clone(),
                },
            );
        }
        self.handle
            .send(MixCommand::Play(clip.start(instance), clip.source.repeat));
        Ok(())
    }
}

/// 音声エンジン。破棄すると、すべてのスレッドが終わるまで待つ。
pub struct Engine {
    shared: Arc<Shared>,
    hotkeys: Mutex<Option<Hotkeys>>,
    threads: Vec<JoinHandle<()>>,
}

impl Engine {
    pub fn start(mut settings: EngineSettings) -> Self {
        settings.mix = settings.mix.sanitized();
        let MixerParts {
            mixer,
            handle,
            mic,
            browser,
            own,
            tap,
        } = Mixer::create(&settings.mix);
        let [mic_stats, browser_stats] = mixer.input_stats();
        let own_stats = own.stats();
        let shared = Arc::new(Shared {
            settings: Mutex::new(settings),
            links: Mutex::default(),
            handle,
            clips: Mutex::default(),
            instances: Mutex::default(),
            next_number: AtomicU64::new(1),
            measure: Mutex::default(),
            quit: AtomicBool::new(false),
            reopen_output: AtomicBool::new(false),
            reopen_headphones: AtomicBool::new(false),
            resend_mix: AtomicBool::new(false),
        });
        let render_stats = Arc::new(RenderStats::default());
        let monitor = Monitor {
            shared: shared.clone(),
            mic: Feed::new(mic, mic_stats),
            browser: Feed::new(browser, browser_stats),
            render_stats: render_stats.clone(),
            tap,
        };
        let threads = vec![
            {
                let shared = shared.clone();
                std::thread::spawn(move || run_output(&shared, mixer, &render_stats))
            },
            {
                let shared = shared.clone();
                std::thread::spawn(move || run_headphones(&shared, own, &own_stats))
            },
            std::thread::spawn(move || monitor.run()),
        ];
        let engine = Self {
            shared,
            hotkeys: Mutex::new(None),
            threads,
        };
        engine.resume_hotkeys();
        engine
    }

    pub fn settings(&self) -> EngineSettings {
        self.shared.settings()
    }

    /// 音量の設定を変える。音は途切れない。
    pub fn set_mix(&self, mix: MixSettings) {
        let mix = mix.sanitized();
        let mut settings = lock(&self.shared.settings);
        if settings.mix.browser_delay_ms != mix.browser_delay_ms {
            let delay = Delay::new(mix.browser_delay_ms as f64);
            self.shared.handle.send(MixCommand::Delay(delay));
        }
        self.shared.handle.send(MixCommand::Params(mix.params()));
        settings.mix = mix;
    }

    /// 機器、対象、ホットキーなどの設定を変える。変わったところだけつなぎ直す。
    pub fn update(&self, change: impl FnOnce(&mut EngineSettings)) {
        let (before, after) = {
            let mut settings = lock(&self.shared.settings);
            let before = settings.clone();
            change(&mut settings);
            (before, settings.clone())
        };
        if before.mix != after.mix {
            self.set_mix(after.mix.clone());
        }
        if before.low_latency != after.low_latency {
            self.shared.reopen_output.store(true, Relaxed);
        }
        if before.headphone_id != after.headphone_id {
            self.shared.reopen_headphones.store(true, Relaxed);
        }
        if before.target != after.target {
            // 前の対象でONにしたまま、別のアプリの音が流れ始めるのを防ぐ
            self.shared.close_gate("取り込む対象を変えたため");
        }
        if before.hotkeys != after.hotkeys {
            self.resume_hotkeys();
        }
    }

    /// キーの割り当て画面を開いている間、登録を外す。
    pub fn suspend_hotkeys(&self) {
        *lock(&self.hotkeys) = None;
    }

    pub fn resume_hotkeys(&self) {
        let mut hotkeys = lock(&self.hotkeys);
        *hotkeys = None; // 先に外さないと、自分自身と衝突する
        let table: Vec<(Hotkey, Action)> = self
            .shared
            .settings()
            .hotkeys
            .into_iter()
            .map(|(shortcut, action)| (to_hotkey(shortcut), action))
            .collect();
        let keys: Vec<Hotkey> = table.iter().map(|(key, _)| *key).collect();
        let failed = if keys.is_empty() {
            Vec::new()
        } else {
            let shared = self.shared.clone();
            let registered = Hotkeys::register(&keys, move |pressed| {
                if let Some((_, action)) = table.iter().find(|(key, _)| *key == pressed)
                    && let Err(reason) = shared.act(action)
                {
                    shared.notice(true, reason);
                }
            });
            let failed = registered.failed.clone();
            *hotkeys = Some(registered);
            failed
        };
        lock(&self.shared.links).hotkeys_failed = failed.into_iter().map(from_hotkey).collect();
    }

    pub fn act(&self, action: &Action) -> Result<()> {
        self.shared.act(action)
    }

    pub fn set_gate(&self, open: bool) {
        self.shared.handle.set_gate(open);
    }

    /// 効果音を読み込んで登録する。時間がかかるので、画面のスレッドから呼ばないこと。
    pub fn load_sfx(&self, source: SfxSource) -> Result<()> {
        let key = {
            let clips = lock(&self.shared.clips);
            match clips.get(&source.id) {
                // 名前や音量だけの変更なら、同じ音として扱う(再生中の判定に使うため)
                Some(clip) => clip.key,
                None => self.shared.next_number.fetch_add(1, Relaxed),
            }
        };
        let clip = Clip::load(source, key)?;
        lock(&self.shared.clips).insert(clip.source.id.clone(), Arc::new(clip));
        Ok(())
    }

    pub fn remove_sfx(&self, id: &str) {
        lock(&self.shared.clips).remove(id);
    }

    pub fn recording(&self, command: RecordingCommand) {
        self.shared.handle.send(match command {
            RecordingCommand::Start => MixCommand::StartRecording,
            RecordingCommand::Play => MixCommand::PlayRecording,
            RecordingCommand::Clear => MixCommand::ClearRecording,
        });
    }

    /// 普段どおりに10秒話してもらい、声の大きさを測る。
    pub fn measure_voice(&self) -> Result<()> {
        let meter = ebur128::EbuR128::new(2, SAMPLE_RATE, ebur128::Mode::I)
            .map_err(|e| format!("音量計を作れません: {e}"))?;
        *lock(&self.shared.measure) = Some(Measuring::Voice {
            meter: Box::new(meter),
            frames: 0,
        });
        lock(&self.shared.links).measurement = Measurement::Voice { progress: 0.0 };
        Ok(())
    }

    /// 専用ブラウザで鳴らした合図音をマイクで拾い、ずれを測る。
    pub fn measure_alignment(&self) {
        *lock(&self.shared.measure) = Some(Measuring::Alignment {
            clicks: ClickOffset::default(),
            offsets: Vec::new(),
            started: Instant::now(),
            applied_ms: self.shared.settings().mix.browser_delay_ms,
        });
        lock(&self.shared.links).measurement = Measurement::Alignment { found: 0 };
    }

    pub fn cancel_measurement(&self) {
        *lock(&self.shared.measure) = None;
        lock(&self.shared.links).measurement = Measurement::Idle;
    }

    /// 専用ブラウザを開き、取り込む対象にする。
    pub fn open_music_browser(&self, browser: Browser, page: Option<PathBuf>) -> Result<()> {
        system::require_process_loopback()?;
        let profile = self.shared.settings().browser_folder.join(browser.folder());
        browser.launch(&profile, page.as_deref())?;
        self.update(|settings| {
            settings.target = Some(match browser {
                Browser::Chrome => TargetSetting::MusicChrome,
                Browser::Edge => TargetSetting::MusicEdge,
            });
        });
        Ok(())
    }

    pub fn is_music_browser_running(&self, browser: Browser) -> bool {
        let profile = self.shared.settings().browser_folder.join(browser.folder());
        matches!(browser.dedicated_pid(&profile), Ok(Some(_)))
    }

    pub fn snapshot(&self) -> Snapshot {
        let status = &self.shared.handle.status;
        let settings = self.shared.settings();
        let links = lock(&self.shared.links);
        let db = |level: f32| gain_to_db(level).max(-100.0);
        // -60dBFS。部屋の雑音だけのときは「流れている」としない
        let audible = 1e-3;
        let connected = matches!(links.cable, LinkState::Running { .. });
        let playing = {
            let instances = lock(&self.shared.instances);
            status
                .voices
                .iter()
                .filter_map(|v| instances.get(&v.load(Relaxed)).cloned())
                .collect()
        };
        let mut warnings = links.warnings.clone();
        if !links.hotkeys_failed.is_empty() {
            warnings.push(Warning::HotkeysUnavailable {
                keys: links.hotkeys_failed.clone(),
            });
        }
        Snapshot {
            browser_supported: system::require_process_loopback().is_ok(),
            os_build: system::os_build(),
            cable: links.cable.clone(),
            mic: links.mic.clone(),
            headphones: links.headphones.clone(),
            browser: links.browser.clone(),
            gate_open: status.gate_open.load(Relaxed),
            sending_mic: connected && status.mic_peak.get() > audible,
            sending_browser: connected && status.browser_sent_peak.get() > audible,
            playing,
            ducking: status.ducking.load(Relaxed),
            mic_peak_db: db(status.mic_peak.get()),
            browser_peak_db: db(status.browser_peak.get()),
            sfx_peak_db: db(status.sfx_peak.get()),
            out_peak_db: db(status.out_peak.get()),
            mic_lufs: status.mic_lufs.get(),
            browser_lufs: status.browser_lufs.get(),
            out_lufs: status.out_lufs.get(),
            browser_cap_db: db(status.browser_cap_gain.get()),
            recording: status.recording(),
            recording_seconds: status.recording_frames.load(Relaxed) as f32 / SAMPLE_RATE as f32,
            measurement: links.measurement.clone(),
            warnings,
            mix: settings.mix,
            diagnostics: links.diagnostics.clone(),
        }
    }

    /// 利用者に知らせる出来事を加える。
    pub fn report(&self, text: String) {
        self.shared.notice(true, text);
    }

    /// `after` より後に起きた出来事
    pub fn notices(&self, after: u64) -> Vec<Notice> {
        let links = lock(&self.shared.links);
        let recent = links.notices.iter().filter(|n| n.number > after);
        recent.cloned().collect()
    }

    /// 音声セッションを持つアプリの一覧
    pub fn list_apps(&self) -> Result<Vec<AppEntry>> {
        device::init_com()?;
        let table = ProcessTable::snapshot()?;
        let own = std::env::current_exe()
            .ok()
            .and_then(|p| Some(p.file_name()?.to_string_lossy().into_owned()))
            .unwrap_or_default();
        let blocked = self.shared.settings().blocked_apps;
        let mut apps: Vec<AppEntry> = Vec::new();
        for session in device::sessions()? {
            let Some(root) = table.root_of(session.pid) else {
                continue;
            };
            if let Some(known) = apps.iter_mut().find(|a| a.pid == root.pid) {
                known.active |= session.active;
                continue;
            }
            // 開始時刻が分からないと、番号の使い回しを見分けられない
            let started_at = process::started_at(root.pid);
            let class = classify(&root.exe, &own, &blocked);
            apps.push(AppEntry {
                pid: root.pid,
                started_at: started_at.unwrap_or(0),
                exe: root.exe.clone(),
                class,
                selectable: class.selectable() && started_at.is_some(),
                active: session.active,
            });
        }
        apps.sort_by(|a, b| (!a.selectable, &a.exe).cmp(&(!b.selectable, &b.exe)));
        Ok(apps)
    }
}

pub enum RecordingCommand {
    Start,
    Play,
    Clear,
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.suspend_hotkeys();
        self.shared.quit.store(true, Relaxed);
        self.shared.reopen_output.store(true, Relaxed);
        self.shared.reopen_headphones.store(true, Relaxed);
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

/// マイクと再生機器の一覧。仮想ケーブルは選べないように除く。
pub fn list_devices(direction: Direction) -> Result<Vec<DeviceInfo>> {
    device::init_com()?;
    let mut devices = device::list(direction)?;
    devices.retain(|d| !d.is_virtual_cable());
    Ok(devices)
}

fn to_hotkey(s: Shortcut) -> Hotkey {
    Hotkey {
        ctrl: s.ctrl,
        alt: s.alt,
        shift: s.shift,
        key: s.key,
    }
}

fn from_hotkey(h: Hotkey) -> Shortcut {
    Shortcut {
        ctrl: h.ctrl,
        alt: h.alt,
        shift: h.shift,
        key: h.key,
    }
}

/// `body` を、終了まで繰り返す。すぐ失敗したら、間隔を延ばしながらやり直す。
fn keep_running(quit: &AtomicBool, reopen: &AtomicBool, mut body: impl FnMut() -> Result<()>) {
    let mut wait = RETRY_FIRST;
    while !quit.load(Relaxed) {
        reopen.store(false, Relaxed);
        let started = Instant::now();
        // 設定の変更による停止は、待たずにやり直す
        if body().is_ok() {
            continue;
        }
        if started.elapsed() > Duration::from_secs(5) {
            wait = RETRY_FIRST;
        }
        let until = Instant::now() + wait;
        while Instant::now() < until && !quit.load(Relaxed) && !reopen.load(Relaxed) {
            std::thread::sleep(Duration::from_millis(50));
        }
        wait = (wait * 2).min(RETRY_MAX);
    }
}

fn run_output(shared: &Shared, mut mixer: Mixer, stats: &RenderStats) {
    let mut connected_before = false;
    keep_running(&shared.quit, &shared.reopen_output, || {
        let result = (|| {
            device::init_com()?;
            let (cable, _) = device::find_cable(cable_names())?;
            let queue = if shared.settings().low_latency {
                LOW_LATENCY_QUEUE_MS
            } else {
                QUEUE_MS
            };
            if connected_before {
                shared.notice(false, "仮想ケーブルに再接続しました");
            }
            connected_before = true;
            shared.resend_mix.store(true, Relaxed);
            lock(&shared.links).cable = LinkState::Running {
                name: cable.name.clone(),
            };
            stream::render(
                &cable.id,
                queue,
                BLOCK_FRAMES,
                stats,
                &shared.reopen_output,
                |out| mixer.process(out),
            )
        })();
        if let Err(reason) = &result {
            let mut links = lock(&shared.links);
            links.cable = LinkState::Failed {
                reason: reason.clone(),
            };
        }
        result
    });
}

/// 動作確認で、別の名前の機器を仮想ケーブルの代わりに使うための設定。通常は使わない。
fn cable_names() -> Option<(&'static str, &'static str)> {
    use std::sync::OnceLock;
    static NAMES: OnceLock<Option<(String, String)>> = OnceLock::new();
    NAMES
        .get_or_init(|| {
            std::env::var("MIX_TEST_CABLE")
                .ok()?
                .split_once('|')
                .map(|(a, b)| (a.into(), b.into()))
        })
        .as_ref()
        .map(|(a, b)| (a.as_str(), b.as_str()))
}

fn run_headphones(shared: &Shared, mut own: TrackInput, own_stats: &InputStats) {
    let stats = RenderStats::default();
    keep_running(&shared.quit, &shared.reopen_headphones, || {
        let result = (|| {
            device::init_com()?;
            let chosen = shared.settings().headphone_id;
            let info = match chosen {
                Some(id) => device::list(Direction::Render)?
                    .into_iter()
                    .find(|d| d.id == id)
                    .ok_or("選んだヘッドホンが見つかりません")?,
                None => device::default(Direction::Render, Role::Console)?,
            };
            // CABLEに出すと、自分用の音が友人に届いてしまう
            if info.is_virtual_cable() {
                return Err("自分用の再生先が仮想ケーブルになっています。設定で普段のヘッドホンを選んでください".into());
            }
            lock(&shared.links).headphones = LinkState::Running {
                name: info.name.clone(),
            };
            own_stats.reconnected.store(true, Relaxed);
            stream::render(
                &info.id,
                QUEUE_MS,
                BLOCK_FRAMES,
                &stats,
                &shared.reopen_headphones,
                |out| {
                    own.read_block(out);
                },
            )
        })();
        if let Err(reason) = &result {
            lock(&shared.links).headphones = LinkState::Failed {
                reason: reason.clone(),
            };
        }
        result
    });
}

/// 1つの入力経路。録音スレッドは、止まっても作り直せる。
struct Feed {
    sink: Sink,
    shared: Arc<FeedStats>,
    stats: Arc<InputStats>,
    worker: Option<Worker>,
    restarts: u32,
}

type Sink = Arc<Mutex<dyn FnMut(Packet) + Send>>;

#[derive(Default)]
struct FeedStats {
    age_sum: AtomicU64,
    age_count: AtomicU64,
    last_packet: AtomicU64,
    last_sound: AtomicU64,
}

struct Worker {
    source: Source,
    started: u64,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<Result<()>>>,
}

impl Feed {
    fn new(mut writer: InputWriter, stats: Arc<InputStats>) -> Self {
        let shared = Arc::new(FeedStats::default());
        let feed = shared.clone();
        let sink: Sink = Arc::new(Mutex::new(move |packet: Packet| {
            writer.push(packet.samples);
            feed.last_packet.store(packet.arrived, Relaxed);
            if let Some(age) = packet.recorded.and_then(|r| packet.arrived.checked_sub(r)) {
                feed.age_sum.fetch_add(age, Relaxed);
                feed.age_count.fetch_add(1, Relaxed);
            }
            if packet.samples.iter().any(|s| s.abs() > 1e-5) {
                feed.last_sound.store(packet.arrived, Relaxed);
            }
        }));
        Self {
            sink,
            shared,
            stats,
            worker: None,
            restarts: 0,
        }
    }

    fn source(&self) -> Option<&Source> {
        self.worker.as_ref().map(|w| &w.source)
    }

    fn start(&mut self, source: Source) {
        self.stop();
        self.stats.reconnected.store(true, Relaxed);
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (source, stop, sink) = (source.clone(), stop.clone(), self.sink.clone());
            std::thread::spawn(move || {
                // 前の録音スレッドは終わっているので、ここで待たされることはない
                let mut sink = lock(&sink);
                stream::capture(&source, &stop, &mut *sink)
            })
        };
        self.worker = Some(Worker {
            source,
            started: system::now_100ns(),
            stop,
            thread: Some(thread),
        });
    }

    fn stop(&mut self) {
        if let Some(mut worker) = self.worker.take() {
            worker.stop.store(true, Relaxed);
            if let Some(thread) = worker.thread.take() {
                let _ = thread.join();
            }
        }
    }

    /// 自分から止まっていたら、その理由を返す。
    fn failure(&mut self) -> Option<String> {
        let worker = self.worker.as_mut()?;
        if !worker.thread.as_ref()?.is_finished() {
            return None;
        }
        let result = worker.thread.take()?.join();
        self.worker = None;
        Some(match result {
            Ok(Ok(())) => "録音が終わりました".into(),
            Ok(Err(reason)) => reason,
            Err(_) => "録音スレッドが異常終了しました".into(),
        })
    }

    /// 届いていたデータが途絶えてからの秒数。まだ一度も届いていなければ、開始からの秒数。
    fn quiet_seconds(&self) -> f64 {
        let started = self.worker.as_ref().map_or(0, |w| w.started);
        seconds_since(self.shared.last_packet.load(Relaxed).max(started))
    }

    fn has_received(&self) -> bool {
        let started = self.worker.as_ref().map_or(u64::MAX, |w| w.started);
        self.shared.last_packet.load(Relaxed) > started
    }

    fn latency_ms(&self) -> Option<f64> {
        let sum = self.shared.age_sum.swap(0, Relaxed) as f64;
        let count = self.shared.age_count.swap(0, Relaxed);
        let fill = frames_to_ms(self.stats.fill_frames.load(Relaxed) as f64);
        (count > 0).then(|| sum / count as f64 / 10_000.0 + fill)
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        self.stop();
    }
}

fn seconds_since(time: u64) -> f64 {
    system::now_100ns().saturating_sub(time) as f64 / 1e7
}

struct Monitor {
    shared: Arc<Shared>,
    mic: Feed,
    browser: Feed,
    render_stats: Arc<RenderStats>,
    tap: rtrb::Consumer<f32>,
}

/// 監視中だけ覚えておくこと
struct Watch {
    mic_lost: bool,
    mic_retry_at: Instant,
    /// 再生中なのに無音の状態が始まった時刻
    silent_since: Option<Instant>,
}

impl Monitor {
    fn run(mut self) {
        // ここで失敗しても、続く処理がそれぞれの理由を表示する
        let _ = device::init_com();
        let mut watch = Watch {
            mic_lost: false,
            mic_retry_at: Instant::now(),
            silent_since: None,
        };
        let mut last_tick = Instant::now();
        let mut next_slow = Instant::now();
        while !self.shared.quit.load(Relaxed) {
            std::thread::sleep(Duration::from_millis(50));
            // この間隔が大きく空くのは、PCがスリープしていたとき
            if last_tick.elapsed() > Duration::from_secs(10) {
                self.shared.close_gate("PCがスリープから復帰したため");
                self.shared.reopen_output.store(true, Relaxed);
                self.shared.reopen_headphones.store(true, Relaxed);
                self.mic.stop();
                self.browser.stop();
            }
            last_tick = Instant::now();
            self.measure();
            if Instant::now() < next_slow {
                continue;
            }
            next_slow = Instant::now() + Duration::from_millis(500);
            self.shared.handle.collect_trash();
            if self.shared.resend_mix.swap(false, Relaxed) {
                let mix = self.shared.settings().mix;
                let delay = Delay::new(mix.browser_delay_ms as f64);
                let sent = self.shared.handle.send(MixCommand::Delay(delay))
                    && self.shared.handle.send(MixCommand::Params(mix.params()));
                // まだ詰まっていれば、次の回に送る
                self.shared.resend_mix.store(!sent, Relaxed);
            }
            self.watch_mic(&mut watch);
            let mut warnings = self.watch_browser(&mut watch);
            warnings.extend(self.watch_cable());
            self.update_diagnostics();
            lock(&self.shared.links).warnings = warnings;
        }
    }

    fn watch_mic(&mut self, watch: &mut Watch) {
        let failure = self.mic.failure().or_else(|| {
            // マイクは無音でもデータが届き続ける。エラーなしで止まることもある
            let stalled = self.mic.worker.is_some() && self.mic.quiet_seconds() > 3.0;
            stalled.then(|| {
                self.mic.stop();
                "マイクからデータが届きません".to_string()
            })
        });
        if let Some(reason) = failure {
            if !watch.mic_lost {
                self.shared.notice(
                    true,
                    format!("マイクが止まりました。再接続を待っています({reason})"),
                );
            }
            watch.mic_lost = true;
            self.mic.restarts += 1;
            watch.mic_retry_at = Instant::now() + Duration::from_millis(500);
            lock(&self.shared.links).mic = LinkState::Failed { reason };
        }

        match self.choose_mic() {
            Ok(info) => {
                let source = Source::Device(info.id.clone());
                if self.mic.source() != Some(&source) && Instant::now() >= watch.mic_retry_at {
                    self.mic.start(source);
                }
                if self.mic.worker.is_some() && self.mic.has_received() {
                    if std::mem::take(&mut watch.mic_lost) {
                        self.shared.notice(false, "マイクが復帰しました");
                    }
                    lock(&self.shared.links).mic = LinkState::Running { name: info.name };
                }
            }
            Err(reason) => {
                self.mic.stop();
                watch.mic_lost = true;
                lock(&self.shared.links).mic = LinkState::Failed { reason };
            }
        }
    }

    /// 選んだマイクが抜けていても、別のマイクには切り替えない。
    fn choose_mic(&self) -> Result<DeviceInfo> {
        let info = match self.shared.settings().mic_id {
            Some(id) => device::list(Direction::Capture)?
                .into_iter()
                .find(|d| d.id == id)
                .ok_or("選んだマイクが見つかりません")?,
            None => device::default(Direction::Capture, Role::Communications)?,
        };
        if info.is_virtual_cable() {
            return Err(
                "マイクに仮想ケーブルが選ばれています。設定で実際のマイクを選んでください".into(),
            );
        }
        Ok(info)
    }

    fn watch_browser(&mut self, watch: &mut Watch) -> Vec<Warning> {
        let settings = self.shared.settings();
        let Some(target) = settings.target.clone() else {
            self.browser.stop();
            lock(&self.shared.links).browser = LinkState::Off;
            return Vec::new();
        };
        if let Err(reason) = system::require_process_loopback() {
            self.shared.close_gate(&reason);
            lock(&self.shared.links).browser = LinkState::Failed { reason };
            return Vec::new();
        }
        if let Some(reason) = self.browser.failure() {
            self.browser.restarts += 1;
            self.shared
                .notice(false, format!("ブラウザの取り込みをやり直します({reason})"));
        }

        let pid = match find_target(&target, &settings) {
            Ok(pid) => pid,
            Err(reason) => {
                self.browser.stop();
                self.shared.close_gate(&reason);
                lock(&self.shared.links).browser = LinkState::Failed { reason };
                return Vec::new();
            }
        };
        let Some(pid) = pid else {
            self.browser.stop();
            watch.silent_since = None;
            if let TargetSetting::App { exe, .. } = &target {
                // 専用ブラウザと違い、次に起動したものが同じ相手だとは確かめられない
                self.shared.close_gate(&format!("{exe} が終了したため"));
                lock(&self.shared.settings).target = None;
                self.shared.notice(
                    true,
                    format!("{exe} が終了しました。対象を選び直してください"),
                );
            }
            lock(&self.shared.links).browser = LinkState::Waiting;
            return Vec::new();
        };

        let source = Source::ProcessTree(pid);
        if self.browser.source() != Some(&source) {
            watch.silent_since = None;
            self.browser.start(source);
            lock(&self.shared.links).browser = LinkState::Connecting;
        }
        if self.browser.has_received() {
            lock(&self.shared.links).browser = LinkState::Running {
                name: target_name(&target),
            };
        }
        match self.inspect_tree(pid, watch) {
            Ok(warnings) => warnings,
            Err(reason) => vec![Warning::WatchFailed { reason }],
        }
    }

    /// 対象のプロセスツリーを調べ、混入と停止を見つける。
    fn inspect_tree(&mut self, pid: u32, watch: &mut Watch) -> Result<Vec<Warning>> {
        let table = ProcessTable::snapshot()?;
        let tree = table.tree(pid);
        let name = |pid| table.get(pid).map_or("", |p| p.exe.as_str());
        let mut warnings = Vec::new();
        let (mut expected_peak, mut mixer_level, mut muted) = (0f32, 1f32, false);
        for session in device::sessions()? {
            if !session.active || !tree.contains(&session.pid) {
                continue;
            }
            if name(session.pid) != name(pid) {
                self.shared.close_gate(&format!(
                    "ブラウザから起動した別のアプリ({})の音が混ざるため",
                    name(session.pid)
                ));
            }
            expected_peak = expected_peak.max(session.peak * session.mixer_level);
            mixer_level = mixer_level.min(session.mixer_level);
            muted |= session.endpoint_muted;
        }
        if mixer_level < 0.995 {
            warnings.push(Warning::BrowserVolumeLowered {
                percent: (mixer_level * 100.0).round() as u32,
            });
        }
        if muted && self.shared.handle.status.gate_open.load(Relaxed) {
            warnings.push(Warning::MutedWhileSending);
        }
        if process::any_window_title_contains(&tree, "Discord") {
            warnings.push(Warning::DiscordInBrowser);
        }

        // 無音の間もデータは届き続ける。途絶えたら故障
        let stopped = self.browser.has_received() && self.browser.quiet_seconds() > 3.0;
        // データは届くが中身が無音の場合。音量ミキサーのミュートとは区別する
        let silent = if expected_peak < 1e-3 {
            watch.silent_since = None;
            false
        } else {
            let since = watch.silent_since.get_or_insert_with(Instant::now);
            let last_sound = self.browser.shared.last_sound.load(Relaxed);
            since.elapsed() > Duration::from_secs(10) && seconds_since(last_sound) > 10.0
        };
        if stopped || silent {
            self.shared.notice(
                false,
                "ブラウザの音が届かなくなったため、取り込みをやり直します",
            );
            self.browser.restarts += 1;
            watch.silent_since = None;
            self.browser.stop();
        }
        Ok(warnings)
    }

    fn watch_cable(&self) -> Option<Warning> {
        let (_, output) = device::find_cable(cable_names()).ok()?;
        let (level, muted) = device::endpoint_volume(&output.id).ok()?;
        let level = if muted { 0.0 } else { level };
        (level < 0.995).then(|| Warning::CableVolumeLowered {
            percent: (level * 100.0).round() as u32,
        })
    }

    fn update_diagnostics(&self) {
        let render = &self.render_stats;
        let after_input = frames_to_ms(Limiter::LOOKAHEAD as f64 + render.average_queued_frames());
        let fill = |s: &InputStats| frames_to_ms(s.fill_frames.load(Relaxed) as f64) as f32;
        let ppm = |s: &InputStats| s.ppm_x10.load(Relaxed) as f32 / 10.0;
        let lost =
            |s: &InputStats| s.dropped_frames.load(Relaxed) + s.overflow_frames.load(Relaxed);
        let delay = self.shared.settings().mix.browser_delay_ms as f64;
        let (mic, browser) = (&*self.mic.stats, &*self.browser.stats);
        let diagnostics = Diagnostics {
            mic_latency_ms: self.mic.latency_ms().map(|ms| (ms + after_input) as f32),
            browser_latency_ms: self
                .browser
                .latency_ms()
                .map(|ms| (ms + after_input + delay) as f32),
            mic_fill_ms: fill(mic),
            browser_fill_ms: fill(browser),
            mic_ppm: ppm(mic),
            browser_ppm: ppm(browser),
            mic_gaps: mic.short_gaps.load(Relaxed),
            browser_gaps: browser.short_gaps.load(Relaxed),
            dropped_frames: lost(mic) + lost(browser),
            output_underruns: render.underruns.load(Relaxed),
            output_near_misses: render.near_misses.load(Relaxed),
            output_longest_wait_ms: render.longest_wait.load(Relaxed) as f32 / 10_000.0,
            mic_restarts: self.mic.restarts,
            browser_restarts: self.browser.restarts,
        };
        lock(&self.shared.links).diagnostics = diagnostics;
    }

    /// 写し取った音を読み出す。測定中でなければ捨てる。
    fn measure(&mut self) {
        let available = self.tap.slots() / 4 * 4;
        let Ok(chunk) = self.tap.read_chunk(available) else {
            return;
        };
        let mut guard = lock(&self.shared.measure);
        let Some(measuring) = guard.as_mut() else {
            chunk.commit_all();
            return;
        };
        let samples: Vec<f32> = chunk.into_iter().collect();
        let result = match measuring {
            Measuring::Voice { meter, frames } => {
                let voice: Vec<f32> = samples.chunks_exact(4).flat_map(|f| [f[0], f[1]]).collect();
                *frames += voice.len() / 2;
                let _ = meter.add_frames_f32(&voice);
                let progress = *frames as f32 / (10 * SAMPLE_RATE) as f32;
                if progress < 1.0 {
                    Measurement::Voice { progress }
                } else {
                    voice_result(meter)
                }
            }
            Measuring::Alignment {
                clicks,
                offsets,
                started,
                applied_ms,
            } => {
                let mono = |at: usize| -> Vec<f32> {
                    let frames = samples.chunks_exact(4);
                    frames.map(|f| (f[at] + f[at + 1]) / 2.0).collect()
                };
                offsets.extend(clicks.push(&mono(0), &mono(2)));
                alignment_result(offsets, *applied_ms, started.elapsed())
            }
        };
        let finished = !matches!(
            result,
            Measurement::Voice { .. } | Measurement::Alignment { .. }
        );
        if finished {
            *guard = None;
        }
        drop(guard);
        lock(&self.shared.links).measurement = result;
    }
}

fn voice_result(meter: &ebur128::EbuR128) -> Measurement {
    match meter.loudness_global() {
        // これより小さいと、声ではなく部屋の雑音を測っている可能性が高い
        Ok(lufs) if lufs.is_finite() && lufs > -60.0 => Measurement::VoiceDone {
            lufs: lufs as f32,
            recommended_mic_db: MixSettings::recommended_mic_db(lufs as f32),
        },
        _ => Measurement::Failed {
            reason: "声が聞こえませんでした。マイクがミュートになっていないか確かめてください"
                .into(),
        },
    }
}

/// 5回分がそろったら中央値を採用する。今の補正量に、測れたずれを足す。
fn alignment_result(offsets: &[f64], applied_ms: f32, elapsed: Duration) -> Measurement {
    if offsets.len() >= 5 {
        let mut sorted = offsets.to_vec();
        sorted.sort_by(f64::total_cmp);
        let median = sorted[sorted.len() / 2];
        // 雑音を合図音と取り違えていないか。実測では幅0.4ms前後だった
        let steady = sorted.iter().filter(|o| (*o - median).abs() < 5.0).count();
        if steady >= 5 {
            return Measurement::AlignmentDone {
                delay_ms: (applied_ms + median as f32).clamp(0.0, 200.0),
            };
        }
    }
    if elapsed > Duration::from_secs(40) {
        return Measurement::Failed {
            reason: "合図音を測れませんでした。専用ブラウザで合図音を鳴らし、ヘッドホンをマイクに近づけてください".into(),
        };
    }
    Measurement::Alignment {
        found: offsets.len(),
    }
}

/// 対象の、現在の親プロセス。動いていなければ `None`
fn find_target(target: &TargetSetting, settings: &EngineSettings) -> Result<Option<u32>> {
    let dedicated =
        |browser: Browser| browser.dedicated_pid(&settings.browser_folder.join(browser.folder()));
    match target {
        TargetSetting::MusicChrome => dedicated(Browser::Chrome),
        TargetSetting::MusicEdge => dedicated(Browser::Edge),
        TargetSetting::App {
            pid,
            started_at,
            exe,
        } => {
            let table = ProcessTable::snapshot()?;
            let same = process::started_at(*pid) == Some(*started_at)
                && table.get(*pid).is_some_and(|p| p.exe == *exe);
            // 画面を通さずに設定された場合でも、VCアプリは取り込まない
            if same && !classify(exe, "", &settings.blocked_apps).selectable() {
                return Err(format!("{exe} は取り込めません(友人の声が本人に返るため)"));
            }
            Ok(same.then_some(*pid))
        }
    }
}

fn target_name(target: &TargetSetting) -> String {
    match target {
        TargetSetting::MusicChrome => "専用Chrome".into(),
        TargetSetting::MusicEdge => "専用Edge".into(),
        TargetSetting::App { exe, .. } => exe.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alignment_needs_five_consistent_clicks() {
        let short = Duration::from_secs(5);
        let running = |m| matches!(m, Measurement::Alignment { .. });
        assert!(running(alignment_result(&[74.6; 4], 0.0, short)));
        assert!(running(alignment_result(
            &[74.0, -300.0, 74.5, 200.0, 75.0],
            0.0,
            short
        )));
        // すでに70ms遅らせている状態で、残り4.6msが測れた
        assert_eq!(
            alignment_result(&[4.6; 5], 70.0, short),
            Measurement::AlignmentDone { delay_ms: 74.6 }
        );
        let long = Duration::from_secs(41);
        assert!(matches!(
            alignment_result(&[], 0.0, long),
            Measurement::Failed { .. }
        ));
    }
}
