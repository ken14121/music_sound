//! 音声スレッドで動くミキサー。メモリ確保、ロック、ファイル操作をしない。

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use mix_core::{
    AudioProcessor, BLOCK_FRAMES, BLOCK_SAMPLES, CHANNELS, Delay, Ducker, Gate, InputWriter,
    Limiter, LoudnessCap, LoudnessMeter, SAMPLE_RATE, SmoothGain, TrackInput, input_pair,
};
use rtrb::{Consumer, Producer, RingBuffer};
use serde::Serialize;

use crate::settings::{MixParams, MixSettings};
use crate::sfx::{Repeat, Voice};

/// 同時に鳴らす数の上限
pub const MAX_VOICES: usize = 16;
/// マイクとブラウザのバッファの目標残量
pub const INPUT_TARGET_MS: f64 = 20.0;
/// 確認録音の長さ
pub const RECORDING_SECONDS: usize = 10;
/// 録音を再生せずに置いておく上限
const RECORDING_KEEP_SECONDS: usize = 60;

pub enum MixCommand {
    Params(MixParams),
    Delay(Delay),
    Play(Voice, Repeat),
    StopAllSfx,
    StartRecording,
    PlayRecording,
    ClearRecording,
    /// マイクの音を加工する部品を差し替える
    Processor(Option<Box<dyn AudioProcessor>>),
}

/// 音声スレッドで不要になったもの。片付けにはメモリの解放が伴うので、外で捨てる。
enum Trash {
    Voice(#[allow(dead_code)] Voice),
    Delay(#[allow(dead_code)] Delay),
    Processor(#[allow(dead_code)] Option<Box<dyn AudioProcessor>>),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RecordingState {
    #[default]
    Empty,
    Recording,
    Ready,
    Playing,
}

/// f32を入れるアトミック変数
#[derive(Default)]
pub struct Level(AtomicU32);

impl Level {
    fn set(&self, value: f32) {
        self.0.store(value.to_bits(), Relaxed);
    }

    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Relaxed))
    }

    /// 上がるときはすぐ、下がるときはゆっくり(メーターを読みやすくする)
    fn follow_peak(&self, block: &[f32], gain: f32) {
        let peak = block.iter().fold(0f32, |peak, s| peak.max(s.abs())) * gain;
        self.set(peak.max(self.get() * 0.97));
    }
}

/// ミキサーの現在の様子。音声スレッドが書き、画面などが読む。
#[derive(Default)]
pub struct MixStatus {
    /// ブラウザの送出。起動直後は必ずOFF
    pub gate_open: AtomicBool,
    pub mic_peak: Level,
    /// 送出する前の、ブラウザの音
    pub browser_peak: Level,
    /// 実際に送出しているブラウザの音
    pub browser_sent_peak: Level,
    pub sfx_peak: Level,
    pub out_peak: Level,
    pub mic_lufs: Level,
    pub browser_lufs: Level,
    pub out_lufs: Level,
    pub ducking: AtomicBool,
    /// 聞こえる大きさの上限で下げている量(倍率)
    pub browser_cap_gain: Level,
    /// 鳴っている効果音の番号。0は空き
    pub voices: [AtomicU64; MAX_VOICES],
    recording: AtomicU8,
    /// 録音または再生の進み具合(フレーム)
    pub recording_frames: AtomicU64,
}

impl MixStatus {
    pub fn recording(&self) -> RecordingState {
        match self.recording.load(Relaxed) {
            1 => RecordingState::Recording,
            2 => RecordingState::Ready,
            3 => RecordingState::Playing,
            _ => RecordingState::Empty,
        }
    }

    fn set_recording(&self, state: RecordingState) {
        self.recording.store(state as u8, Relaxed);
    }
}

/// ミキサーへの命令口。どのスレッドからでも使える。
pub struct MixerHandle {
    commands: Mutex<(Producer<MixCommand>, Consumer<Trash>)>,
    pub status: Arc<MixStatus>,
}

impl MixerHandle {
    pub fn send(&self, command: MixCommand) -> bool {
        let mut guard = self.commands.lock().unwrap_or_else(|e| e.into_inner());
        let (commands, trash) = &mut *guard;
        while trash.pop().is_ok() {}
        commands.push(command).is_ok()
    }

    /// 片付けだけをする。命令がない間も、鳴り終わった音のメモリを返すため。
    pub fn collect_trash(&self) {
        let mut guard = self.commands.lock().unwrap_or_else(|e| e.into_inner());
        while guard.1.pop().is_ok() {}
    }

    pub fn set_gate(&self, open: bool) {
        self.status.gate_open.store(open, Relaxed);
    }
}

/// ミキサーと、つながる相手に渡す口
pub struct MixerParts {
    pub mixer: Mixer,
    pub handle: MixerHandle,
    pub mic: InputWriter,
    pub browser: InputWriter,
    /// 自分のヘッドホンで鳴らす音
    pub own: TrackInput,
    /// 測定用。マイク(音量を掛ける前)LR、ブラウザ(遅延を足した後)LRの順
    pub tap: Consumer<f32>,
}

pub struct Mixer {
    commands: Consumer<MixCommand>,
    trash: Producer<Trash>,
    status: Arc<MixStatus>,
    params: MixParams,

    mic: TrackInput,
    processor: Option<Box<dyn AudioProcessor>>,
    mic_gain: SmoothGain,

    browser: TrackInput,
    browser_delay: Delay,
    browser_gain: SmoothGain,
    browser_cap: LoudnessCap,
    ducker: Ducker,
    gate: Gate,

    voices: Vec<Voice>,
    own: InputWriter,
    own_limiter: Limiter,

    limiter: Limiter,
    mic_meter: LoudnessMeter,
    out_meter: LoudnessMeter,
    recorder: Recorder,
    tap: Producer<f32>,
}

impl Mixer {
    pub fn create(settings: &MixSettings) -> MixerParts {
        let (commands, command_queue) = RingBuffer::new(256);
        let (trash, trash_queue) = RingBuffer::new(256);
        let (mic_writer, mic) = input_pair(INPUT_TARGET_MS);
        let (browser_writer, browser) = input_pair(INPUT_TARGET_MS);
        let (own_writer, own) = input_pair(INPUT_TARGET_MS);
        // 1秒分。読み手が止まっていれば捨てる
        let (tap, tapped) = RingBuffer::new(SAMPLE_RATE as usize * 4);
        let status = Arc::new(MixStatus::default());
        let params = settings.params();
        let mixer = Self {
            commands: command_queue,
            trash,
            status: status.clone(),
            params,
            mic,
            processor: None,
            mic_gain: SmoothGain::new(params.mic_gain),
            browser,
            browser_delay: Delay::new(settings.clone().sanitized().browser_delay_ms as f64),
            browser_gain: SmoothGain::new(params.browser_gain),
            browser_cap: LoudnessCap::new(),
            ducker: Ducker::new(),
            gate: Gate::closed(),
            voices: Vec::with_capacity(MAX_VOICES * 2),
            own: own_writer,
            own_limiter: Limiter::new(-3.0),
            limiter: Limiter::new(params.ceiling_db),
            mic_meter: LoudnessMeter::new(1.0),
            out_meter: LoudnessMeter::new(1.0),
            recorder: Recorder::new(),
            tap,
        };
        MixerParts {
            mixer,
            handle: MixerHandle {
                commands: Mutex::new((commands, trash_queue)),
                status,
            },
            mic: mic_writer,
            browser: browser_writer,
            own,
            tap: tapped,
        }
    }

    /// 入力側の統計(遅延の推定と診断に使う)
    pub fn input_stats(&self) -> [Arc<mix_core::InputStats>; 2] {
        [self.mic.stats(), self.browser.stats()]
    }

    /// 1ブロック(5ms)分の、VCへ送る音を作る。
    pub fn process(&mut self, out: &mut [f32]) {
        debug_assert_eq!(out.len(), BLOCK_SAMPLES);
        while let Ok(command) = self.commands.pop() {
            self.apply(command);
        }
        let params = self.params;
        let status = self.status.clone();

        // マイク。ダッキングと測定には、音量を掛ける前の音を使う
        self.mic.read_block(out);
        let mut voice = [0f32; BLOCK_SAMPLES];
        voice.copy_from_slice(out);
        if let Some(processor) = &mut self.processor {
            processor.process(out);
        }
        self.mic_gain.process(out, params.mic_gain);
        status.mic_peak.follow_peak(out, 1.0);
        self.mic_meter.process(out);
        status.mic_lufs.set(self.mic_meter.lufs());

        // ブラウザ。上限はOFFの間も測り続け、ONにした瞬間から効くようにする
        let mut browser = [0f32; BLOCK_SAMPLES];
        self.browser.read_block(&mut browser);
        self.browser_delay.process(&mut browser);
        self.write_tap(&voice, &browser);
        self.browser_gain.process(&mut browser, params.browser_gain);
        self.browser_cap
            .process(&mut browser, params.browser_cap_lufs);
        status.browser_peak.follow_peak(&browser, 1.0);
        status.browser_lufs.set(self.browser_cap.input_lufs());
        status.browser_cap_gain.set(self.browser_cap.gain());
        self.ducker.process(&voice, &mut browser, &params.ducking);
        status.ducking.store(self.ducker.is_ducking(), Relaxed);
        self.gate
            .process(&mut browser, status.gate_open.load(Relaxed));
        status.browser_sent_peak.follow_peak(&browser, 1.0);

        // 効果音
        let mut friends = [0f32; BLOCK_SAMPLES];
        let mut own = [0f32; BLOCK_SAMPLES];
        self.mix_voices(&mut friends, &mut own);
        status.sfx_peak.follow_peak(&friends, 1.0);

        for ((out, browser), friends) in out.iter_mut().zip(&browser).zip(&friends) {
            *out += browser + friends;
        }
        self.limiter.process(out);
        status.out_peak.follow_peak(out, 1.0);
        self.out_meter.process(out);
        status.out_lufs.set(self.out_meter.lufs());

        self.recorder.process(out, &mut own, &status);
        self.own_limiter.process(&mut own);
        self.own.push(&own);
    }

    fn apply(&mut self, command: MixCommand) {
        match command {
            MixCommand::Params(params) => {
                self.params = params;
                self.limiter.set_ceiling_db(params.ceiling_db);
            }
            MixCommand::Delay(delay) => {
                let old = std::mem::replace(&mut self.browser_delay, delay);
                let _ = self.trash.push(Trash::Delay(old));
            }
            MixCommand::Play(voice, repeat) => self.play(voice, repeat),
            MixCommand::StopAllSfx => self.voices.iter_mut().for_each(Voice::fade_out),
            MixCommand::StartRecording => self.recorder.start(),
            MixCommand::PlayRecording => self.recorder.play(),
            MixCommand::ClearRecording => self.recorder.clear(),
            MixCommand::Processor(processor) => {
                let old = std::mem::replace(&mut self.processor, processor);
                let _ = self.trash.push(Trash::Processor(old));
            }
        }
    }

    fn play(&mut self, voice: Voice, repeat: Repeat) {
        let mut was_playing = false;
        if repeat != Repeat::Overlap {
            for playing in &mut self.voices {
                if playing.key == voice.key && !playing.is_fading() {
                    playing.fade_out();
                    was_playing = true;
                }
            }
        }
        if repeat == Repeat::Stop && was_playing {
            let _ = self.trash.push(Trash::Voice(voice));
            return;
        }
        if self.voices.iter().filter(|v| !v.is_fading()).count() >= MAX_VOICES
            && let Some(oldest) = self.voices.iter_mut().find(|v| !v.is_fading())
        {
            oldest.fade_out();
        }
        // フェード中の音まで含めて満杯なら、一番古いものを切る(配列を伸ばさないため)
        if self.voices.len() == self.voices.capacity() {
            let oldest = self.voices.remove(0);
            let _ = self.trash.push(Trash::Voice(oldest));
        }
        self.voices.push(voice);
    }

    fn mix_voices(&mut self, friends: &mut [f32], own: &mut [f32]) {
        let params = self.params;
        let mut index = 0;
        while index < self.voices.len() {
            let voice = &mut self.voices[index];
            let gain = voice.friends_gain(params.sfx_friends_gain, params.sfx_cap_lufs);
            if voice.mix_into(friends, own, gain, params.sfx_self_gain) {
                index += 1;
            } else {
                let voice = self.voices.remove(index);
                let _ = self.trash.push(Trash::Voice(voice));
            }
        }
        let mut playing = self.voices.iter().filter(|v| !v.is_fading());
        for slot in &self.status.voices {
            slot.store(playing.next().map_or(0, |v| v.instance), Relaxed);
        }
    }

    fn write_tap(&mut self, voice: &[f32], browser: &[f32]) {
        // 満杯なら1ブロック丸ごと捨てる。2つの経路の時間軸はずれない
        if let Ok(chunk) = self.tap.write_chunk_uninit(BLOCK_SAMPLES * 2) {
            let pairs = voice.chunks_exact(2).zip(browser.chunks_exact(2));
            chunk.fill_from_iter(pairs.flat_map(|(v, b)| [v[0], v[1], b[0], b[1]]));
        }
    }
}

/// 相手に届く音の確認録音。メモリだけに置き、使い終わったら消す。
struct Recorder {
    buffer: Vec<f32>,
    length: usize,
    position: usize,
    state: RecordingState,
    kept_frames: usize,
}

impl Recorder {
    fn new() -> Self {
        Self {
            buffer: vec![0.0; RECORDING_SECONDS * SAMPLE_RATE as usize * CHANNELS],
            length: 0,
            position: 0,
            state: RecordingState::Empty,
            kept_frames: 0,
        }
    }

    fn start(&mut self) {
        self.clear();
        self.state = RecordingState::Recording;
    }

    fn play(&mut self) {
        if self.state == RecordingState::Ready {
            self.position = 0;
            self.state = RecordingState::Playing;
        }
    }

    fn clear(&mut self) {
        self.buffer.fill(0.0);
        (self.length, self.position, self.kept_frames) = (0, 0, 0);
        self.state = RecordingState::Empty;
    }

    fn process(&mut self, sent: &[f32], own: &mut [f32], status: &MixStatus) {
        match self.state {
            RecordingState::Empty => {}
            RecordingState::Recording => {
                let end = (self.length + sent.len()).min(self.buffer.len());
                let take = end - self.length;
                self.buffer[self.length..end].copy_from_slice(&sent[..take]);
                self.length = end;
                if end == self.buffer.len() {
                    self.state = RecordingState::Ready;
                }
            }
            RecordingState::Ready => {
                self.kept_frames += BLOCK_FRAMES;
                if self.kept_frames > RECORDING_KEEP_SECONDS * SAMPLE_RATE as usize {
                    self.clear();
                }
            }
            RecordingState::Playing => {
                let end = (self.position + own.len()).min(self.length);
                for (own, recorded) in own.iter_mut().zip(&self.buffer[self.position..end]) {
                    *own += recorded;
                }
                self.position = end;
                if end == self.length {
                    self.clear();
                }
            }
        }
        status.set_recording(self.state);
        let progress = match self.state {
            RecordingState::Playing => self.position,
            _ => self.length,
        };
        status
            .recording_frames
            .store((progress / CHANNELS) as u64, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::tests::{sine, temp, write_wav};
    use crate::sfx::{Clip, SfxSource};

    struct Rig {
        parts: MixerParts,
        phase: [usize; 2],
    }

    impl Rig {
        fn new(settings: &MixSettings) -> Self {
            Self {
                parts: Mixer::create(settings),
                phase: [0; 2],
            }
        }

        /// 指定した振幅の声(300Hz)と音楽(1000Hz)を流し、VCへ出る音を返す。
        fn run(&mut self, seconds: f64, voice: f32, music: f32) -> Vec<f32> {
            let mut sent = Vec::new();
            for _ in 0..(seconds * 200.0) as usize {
                for (n, (hz, level)) in [(300.0, voice), (1000.0, music)].into_iter().enumerate() {
                    let mut block = [0.0; BLOCK_SAMPLES];
                    for frame in block.chunks_exact_mut(2) {
                        let t = self.phase[n] as f64 / 48_000.0;
                        frame.fill(level * (std::f64::consts::TAU * hz * t).sin() as f32);
                        self.phase[n] += 1;
                    }
                    if n == 0 {
                        self.parts.mic.push(&block);
                    } else {
                        self.parts.browser.push(&block);
                    }
                }
                let mut out = [0.0; BLOCK_SAMPLES];
                self.parts.mixer.process(&mut out);
                sent.extend(out.chunks_exact(2).map(|f| f[0]));
            }
            sent
        }

        fn command(&self, command: MixCommand) {
            assert!(self.parts.handle.send(command));
        }

        fn own_peak(&mut self) -> f32 {
            let mut peak = 0f32;
            let mut block = [0.0; BLOCK_SAMPLES];
            while self.parts.own.read_block(&mut block) {
                peak = block.iter().fold(peak, |p, s| p.max(s.abs()));
            }
            peak
        }
    }

    fn level(samples: &[f32], hz: f64) -> f32 {
        let tail = &samples[samples.len() - 9600..];
        mix_core::goertzel_amplitude(tail, hz, 48_000.0)
    }

    fn quiet_settings() -> MixSettings {
        MixSettings {
            browser_db: 0.0,
            ducking: false,
            ..Default::default()
        }
    }

    fn sfx(name: &str, seconds: f64, repeat: Repeat) -> Clip {
        let path = temp(name);
        write_wav(&path, 48_000, 1, &sine(3000.0, 0.2, 48_000, seconds));
        let source = SfxSource {
            id: name.into(),
            name: name.into(),
            path,
            lufs: -14.0,
            normalize: false,
            gain_db: 0.0,
            repeat,
        };
        Clip::load(source, 7).unwrap()
    }

    #[test]
    fn browser_is_silent_until_the_gate_opens_and_never_reaches_headphones() {
        let mut rig = Rig::new(&quiet_settings());
        let sent = rig.run(1.0, 0.1, 0.1);
        assert!(level(&sent, 1000.0) < 1e-5, "起動直後はOFF");
        assert!((level(&sent, 300.0) - 0.1).abs() < 0.005, "声は届く");

        rig.parts.handle.set_gate(true);
        let sent = rig.run(0.5, 0.1, 0.1);
        assert!((level(&sent, 1000.0) - 0.1).abs() < 0.005);
        assert_eq!(rig.own_peak(), 0.0, "ブラウザもマイクも自分には返さない");

        rig.parts.handle.set_gate(false);
        let sent = rig.run(0.5, 0.1, 0.1);
        // 切替から40ms後には完全に消えている
        assert!(mix_core::goertzel_amplitude(&sent[1920..], 1000.0, 48_000.0) < 1e-5);
    }

    #[test]
    fn everything_loud_at_once_stays_under_the_ceiling() {
        let mut settings = quiet_settings();
        settings.mic_db = 24.0;
        settings.sfx_friends_db = 12.0;
        let mut rig = Rig::new(&settings);
        rig.parts.handle.set_gate(true);
        for instance in 1..=20 {
            let voice = sfx("loud.wav", 1.0, Repeat::Overlap).start(instance);
            rig.command(MixCommand::Play(voice, Repeat::Overlap));
        }
        let sent = rig.run(1.0, 0.9, 0.9);
        let ceiling = mix_core::db_to_gain(-3.0);
        assert!(sent.iter().all(|s| s.abs() <= ceiling));
        settings.ceiling_db = -12.0;
        rig.command(MixCommand::Params(settings.params()));
        let sent = rig.run(0.5, 0.9, 0.9);
        assert!(
            sent.iter()
                .all(|s| s.abs() <= mix_core::db_to_gain(-12.0) + 1e-6)
        );
    }

    #[test]
    fn music_stays_quieter_than_a_measured_voice() {
        // 声は -30LUFS。音楽は -36LUFS 以下に抑えられる
        let settings = MixSettings {
            voice_lufs: Some(-30.0),
            ..quiet_settings()
        };
        let mut rig = Rig::new(&settings);
        // OFFの間に上限が効いているので、ONにした直後から大きくならない
        rig.run(2.0, 0.0, 0.8);
        rig.parts.handle.set_gate(true);
        let sent = rig.run(1.0, 0.0, 0.8);
        let amplitude = |lufs: f32| mix_core::db_to_gain(lufs);
        let loudest = sent.iter().fold(0f32, |p, s| p.max(s.abs()));
        assert!(
            loudest < amplitude(-35.0),
            "{}",
            mix_core::gain_to_db(loudest)
        );
        assert!(level(&sent, 1000.0) > amplitude(-37.0));
    }

    #[test]
    fn ducking_uses_the_voice_and_not_the_sound_effects() {
        let settings = MixSettings {
            ducking: true,
            ..quiet_settings()
        };
        let mut rig = Rig::new(&settings);
        rig.parts.handle.set_gate(true);
        let voice = sfx("duck.wav", 2.0, Repeat::Overlap).start(1);
        rig.command(MixCommand::Play(voice, Repeat::Overlap));
        assert!((level(&rig.run(1.0, 0.0, 0.1), 1000.0) - 0.1).abs() < 0.01);
        let ducked = level(&rig.run(1.0, 0.1, 0.1), 1000.0);
        assert!((mix_core::gain_to_db(ducked / 0.1) + 12.0).abs() < 1.0);
    }

    #[test]
    fn sound_effects_go_to_friends_and_own_headphones_with_separate_volumes() {
        let settings = MixSettings {
            sfx_self_db: -20.0,
            ..quiet_settings()
        };
        let mut rig = Rig::new(&settings);
        let clip = sfx("both.wav", 0.5, Repeat::Overlap);
        rig.command(MixCommand::Play(clip.start(42), Repeat::Overlap));
        let sent = rig.run(0.3, 0.0, 0.0);
        // 上限(-16LUFS)のため、-14LUFSの音は2dB下がる
        let expected = 0.2 * mix_core::db_to_gain(-2.0);
        assert!((level(&sent, 3000.0) - expected).abs() < 0.01);
        assert_eq!(rig.parts.handle.status.voices[0].load(Relaxed), 42);
        let own = rig.own_peak();
        assert!((own - 0.02).abs() < 0.003, "自分用 {own}");
        rig.run(0.5, 0.0, 0.0);
        assert_eq!(rig.parts.handle.status.voices[0].load(Relaxed), 0);
    }

    #[test]
    fn pressing_the_same_key_again_follows_the_chosen_behaviour() {
        for (repeat, expected) in [
            (Repeat::Restart, 1),
            (Repeat::Overlap, 2),
            (Repeat::Stop, 0),
        ] {
            let mut rig = Rig::new(&quiet_settings());
            let clip = sfx("repeat.wav", 1.0, repeat);
            for instance in 1..=2 {
                rig.command(MixCommand::Play(clip.start(instance), repeat));
                rig.run(0.1, 0.0, 0.0);
            }
            let playing = |rig: &Rig| {
                let voices = &rig.parts.handle.status.voices;
                voices.iter().filter(|v| v.load(Relaxed) != 0).count()
            };
            assert_eq!(playing(&rig), expected, "{repeat:?}");
            rig.command(MixCommand::StopAllSfx);
            let sent = rig.run(0.1, 0.0, 0.0);
            assert_eq!(playing(&rig), 0);
            assert!(sent[2400..].iter().all(|s| s.abs() < 1e-6), "20msで止まる");
        }
    }

    #[test]
    fn check_recording_plays_to_the_user_only_and_is_erased() {
        let mut rig = Rig::new(&quiet_settings());
        let state = |rig: &Rig| rig.parts.handle.status.recording();
        rig.command(MixCommand::StartRecording);
        rig.run(1.0, 0.1, 0.0);
        assert_eq!(state(&rig), RecordingState::Recording);
        rig.run(9.2, 0.1, 0.0);
        assert_eq!(state(&rig), RecordingState::Ready);
        rig.own_peak();

        rig.command(MixCommand::PlayRecording);
        let sent = rig.run(0.5, 0.0, 0.0);
        assert_eq!(state(&rig), RecordingState::Playing);
        assert!(
            sent[4800..].iter().all(|s| s.abs() < 1e-4),
            "再生は相手に流れない"
        );
        assert!((rig.own_peak() - 0.1).abs() < 0.01);
        rig.run(10.0, 0.0, 0.0);
        assert_eq!(state(&rig), RecordingState::Empty);
        assert!(rig.parts.mixer.recorder.buffer.iter().all(|s| *s == 0.0));

        // 再生しなくても、60秒後には消える
        rig.command(MixCommand::StartRecording);
        rig.run(10.2, 0.1, 0.0);
        assert_eq!(state(&rig), RecordingState::Ready);
        rig.run(60.5, 0.1, 0.0);
        assert_eq!(state(&rig), RecordingState::Empty);
        assert!(rig.parts.mixer.recorder.buffer.iter().all(|s| *s == 0.0));
    }

    #[test]
    fn a_processor_can_be_plugged_into_the_voice_path_only() {
        struct Mute;
        impl AudioProcessor for Mute {
            fn prepare(&mut self, _: u32, _: usize, _: usize) {}
            fn process(&mut self, buffer: &mut [f32]) {
                buffer.fill(0.0);
            }
            fn latency_frames(&self) -> usize {
                0
            }
            fn reset(&mut self) {}
        }
        let mut rig = Rig::new(&quiet_settings());
        rig.parts.handle.set_gate(true);
        rig.command(MixCommand::Processor(Some(Box::new(Mute))));
        let sent = rig.run(1.0, 0.1, 0.1);
        assert!(level(&sent, 300.0) < 1e-4 && level(&sent, 1000.0) > 0.09);
    }
}
