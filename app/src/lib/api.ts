import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export type LinkState =
  | { kind: "off" | "connecting" | "waiting" }
  | { kind: "running"; name: string }
  | { kind: "failed"; reason: string };

export type Warning =
  | { kind: "browserVolumeLowered" | "cableVolumeLowered"; percent: number }
  | { kind: "mutedWhileSending" | "discordInBrowser" }
  | { kind: "watchFailed"; reason: string }
  | { kind: "hotkeysUnavailable"; keys: string[] };

export type Measurement =
  | { kind: "idle" }
  | { kind: "voice"; progress: number }
  | { kind: "voiceDone"; lufs: number; recommendedMicDb: number }
  | { kind: "alignment"; found: number }
  | { kind: "alignmentDone"; delayMs: number }
  | { kind: "failed"; reason: string };

export interface Mix {
  micDb: number;
  micMuted: boolean;
  browserDb: number;
  browserMuted: boolean;
  sfxFriendsDb: number;
  sfxFriendsMuted: boolean;
  sfxSelfDb: number;
  sfxSelfMuted: boolean;
  ducking: boolean;
  duckingDepthDb: number;
  ceilingDb: number;
  loudnessCapLufs: number;
  browserBelowVoiceDb: number;
  sfxBelowVoiceDb: number;
  voiceLufs: number | null;
  browserDelayMs: number;
}

export interface Diagnostics {
  micLatencyMs: number | null;
  browserLatencyMs: number | null;
  micFillMs: number;
  browserFillMs: number;
  micPpm: number;
  browserPpm: number;
  micGaps: number;
  browserGaps: number;
  droppedFrames: number;
  outputUnderruns: number;
  outputNearMisses: number;
  outputLongestWaitMs: number;
  micRestarts: number;
  browserRestarts: number;
}

export interface Snapshot {
  browserSupported: boolean;
  osBuild: number;
  cable: LinkState;
  mic: LinkState;
  headphones: LinkState;
  browser: LinkState;
  gateOpen: boolean;
  sendingMic: boolean;
  sendingBrowser: boolean;
  playing: { id: string; name: string }[];
  ducking: boolean;
  micPeakDb: number;
  browserPeakDb: number;
  sfxPeakDb: number;
  outPeakDb: number;
  micLufs: number;
  browserLufs: number;
  outLufs: number;
  browserCapDb: number;
  recording: "empty" | "recording" | "ready" | "playing";
  recordingSeconds: number;
  measurement: Measurement;
  warnings: Warning[];
  mix: Mix;
  diagnostics: Diagnostics;
}

export interface Notice {
  number: number;
  important: boolean;
  text: string;
}

export type StreamingUse = "unknown" | "allowed" | "forbidden";
export type Repeat = "restart" | "overlap" | "stop";

export interface Sfx {
  id: string;
  name: string;
  file: string;
  category: string;
  tags: string[];
  seconds: number;
  lufs: number;
  normalize: boolean;
  gainDb: number;
  repeat: Repeat;
  hotkey: string | null;
  rights: {
    sourceUrl: string;
    author: string;
    acquiredOn: string;
    license: string;
    credit: string;
    streaming: StreamingUse;
    memo: string;
  };
}

export type MusicBrowser = "chrome" | "edge";
export type GlobalAction = "toggleBrowser" | "stopSfx" | "panic" | "toggleMicMute";

export interface Settings {
  setupDone: boolean;
  mix: Mix;
  micId: string | null;
  headphoneId: string | null;
  musicBrowser: MusicBrowser;
  lowLatency: boolean;
  hotkeys: [GlobalAction, string][];
  blockedApps: string[];
}

export interface Initial {
  version: string;
  settings: Settings;
  sfx: Sfx[];
  chromeInstalled: boolean;
  edgeInstalled: boolean;
  problems: string[];
}

export interface Device {
  id: string;
  name: string;
}

export type AppClass =
  | "browser"
  | "music"
  | "unknown"
  | "voiceChat"
  | "blockedByUser"
  | "itself";

export interface AppEntry {
  pid: number;
  startedAt: number;
  exe: string;
  class: AppClass;
  selectable: boolean;
  active: boolean;
}

export interface Added {
  added: Sfx[];
  failed: string[];
}

export const api = {
  initial: () => invoke<Initial>("initial"),
  snapshot: (after: number) =>
    invoke<{ snapshot: Snapshot; notices: Notice[] }>("snapshot", { after }),
  setMix: (mix: Mix, save: boolean) => invoke<void>("set_mix", { mix, save }),
  listDevices: () =>
    invoke<{ microphones: Device[]; headphones: Device[] }>("list_devices"),
  setDevices: (micId: string | null, headphoneId: string | null) =>
    invoke<void>("set_devices", { micId, headphoneId }),
  setLowLatency: (enabled: boolean) => invoke<void>("set_low_latency", { enabled }),
  listApps: () => invoke<AppEntry[]>("list_apps"),
  selectApp: (app: AppEntry) =>
    invoke<void>("select_app", { pid: app.pid, startedAt: app.startedAt }),
  setAppBlocked: (exe: string, blocked: boolean) =>
    invoke<void>("set_app_blocked", { exe, blocked }),
  useMusicBrowser: (browser: MusicBrowser) =>
    invoke<void>("use_music_browser", { browser }),
  openMusicBrowser: (browser: MusicBrowser) =>
    invoke<void>("open_music_browser", { browser }),
  deleteBrowserProfile: (browser: MusicBrowser) =>
    invoke<void>("delete_browser_profile", { browser }),
  setGate: (open: boolean) => invoke<void>("set_gate", { open }),
  panic: () => invoke<void>("panic_stop"),
  stopSfx: () => invoke<void>("stop_sfx"),
  pickSfx: () => invoke<Added>("pick_sfx"),
  addSfx: (paths: string[]) => invoke<Added>("add_sfx", { paths }),
  updateSfx: (entry: Sfx) => invoke<Sfx>("update_sfx", { entry }),
  removeSfx: (id: string) => invoke<void>("remove_sfx", { id }),
  playSfx: (id: string) => invoke<void>("play_sfx", { id }),
  setGlobalHotkey: (action: GlobalAction, shortcut: string | null) =>
    invoke<Settings>("set_global_hotkey", { action, shortcut }),
  checkShortcut: (text: string) =>
    invoke<{ stealsTyping: boolean }>("check_shortcut", { text }),
  suspendHotkeys: () => invoke<void>("suspend_hotkeys"),
  resumeHotkeys: () => invoke<void>("resume_hotkeys"),
  startRecording: () => invoke<void>("start_recording"),
  playRecording: () => invoke<void>("play_recording"),
  clearRecording: () => invoke<void>("clear_recording"),
  measureVoice: () => invoke<void>("measure_voice"),
  measureAlignment: () => invoke<void>("measure_alignment"),
  cancelMeasurement: () => invoke<void>("cancel_measurement"),
  finishSetup: () => invoke<void>("finish_setup"),
  openLink: (name: "vbCable" | "vbCableLicense") => invoke<void>("open_link", { name }),
  quit: () => invoke<void>("quit"),
};

/** トレイの「終了」が押されたとき */
export const onConfirmQuit = (run: () => void) => listen("confirm-quit", run);

/** ファイルが窓に落とされたとき。`over` は上に乗っている間だけ true */
export async function onFilesDropped(
  over: (hovering: boolean) => void,
  drop: (paths: string[]) => void,
) {
  await listen("tauri://drag-enter", () => over(true));
  await listen("tauri://drag-leave", () => over(false));
  await listen<{ paths: string[] }>("tauri://drag-drop", (event) => {
    over(false);
    drop(event.payload.paths);
  });
}
