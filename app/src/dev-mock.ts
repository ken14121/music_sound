// 画面の開発とスクリーンショット用の見本。製品版には含まれない。
import { mockIPC } from "@tauri-apps/api/mocks";
import type { AppEntry, Initial, Mix, Sfx, Snapshot } from "./lib/api";

export function installMock() {
  const query = new URLSearchParams(location.search);
  let mix: Mix = {
    micDb: 12, micMuted: false, browserDb: -12, browserMuted: false,
    sfxFriendsDb: 0, sfxFriendsMuted: false, sfxSelfDb: -12, sfxSelfMuted: false,
    ducking: true, duckingDepthDb: -12, ceilingDb: -3, loudnessCapLufs: -16,
    browserBelowVoiceDb: 6, sfxBelowVoiceDb: 0,
    voiceLufs: query.has("voice") ? -32 : null, browserDelayMs: 0,
  };
  const sfx = (id: string, name: string, category: string, hotkey: string | null, seconds: number): Sfx => ({
    id, name, file: `${id}.wav`, category, tags: [], seconds, lufs: -18, normalize: true, gainDb: 0,
    repeat: "restart", hotkey,
    rights: { sourceUrl: "", author: "", acquiredOn: "", license: "自作", credit: id === "1" ? "効果音:見本" : "", streaming: "unknown", memo: "" },
  });
  const list = query.has("empty") ? [] : [
    sfx("1", "拍手", "リアクション", "Ctrl+Alt+1", 3.2),
    sfx("2", "ドアをノックする音", "生活", "Ctrl+Alt+2", 1.1),
    sfx("3", "とても長い名前の効果音がここに入ったときの表示を確かめるための見本", "", null, 95),
  ];
  let gate = query.has("on");
  const initial: Initial = {
    version: "0.1.0", sfx: list, chromeInstalled: true, edgeInstalled: true, problems: [],
    settings: {
      setupDone: !query.has("setup"), mix, micId: null, headphoneId: null, musicBrowser: "chrome",
      lowLatency: false, blockedApps: [],
      hotkeys: [["toggleBrowser", "Ctrl+Alt+F9"], ["stopSfx", "Ctrl+Alt+F10"], ["panic", "Ctrl+Alt+F11"]],
    },
  };
  let measurement: Snapshot["measurement"] = query.has("voicedone")
    ? { kind: "voiceDone", lufs: -41, recommendedMicDb: 21 } : { kind: "idle" };
  const snapshot = (): Snapshot => ({
    browserSupported: !query.has("old"), osBuild: query.has("old") ? 19045 : 26300,
    cable: query.has("nocable") ? { kind: "failed", reason: "仮想ケーブルが見つかりません" } : { kind: "running", name: "CABLE Input" },
    mic: { kind: "running", name: "見本のマイク" }, headphones: { kind: "running", name: "見本のヘッドホン" },
    browser: { kind: "running", name: "専用Chrome" },
    gateOpen: gate, sendingMic: true, sendingBrowser: gate,
    playing: query.has("play") ? [{ id: "1", name: "拍手" }] : [], ducking: false,
    micPeakDb: -18, browserPeakDb: -22, sfxPeakDb: query.has("play") ? -14 : -100, outPeakDb: -12,
    micLufs: -24, browserLufs: -20, outLufs: -21, browserCapDb: query.has("cap") ? -5 : 0,
    recording: "empty", recordingSeconds: 0, measurement,
    warnings: query.has("warn") ? [{ kind: "mutedWhileSending" }, { kind: "browserVolumeLowered", percent: 50 }] : [],
    mix,
    diagnostics: {
      micLatencyMs: 62.8, browserLatencyMs: 54.3, micFillMs: 20.1, browserFillMs: 20, micPpm: 12, browserPpm: -3,
      micGaps: 0, browserGaps: 1, droppedFrames: 0, outputUnderruns: 0, outputNearMisses: 1,
      outputLongestWaitMs: 12.2, micRestarts: 0, browserRestarts: 0,
    },
  });
  const app = (exe: string, kind: AppEntry["class"], pid: number): AppEntry => ({
    pid, startedAt: 1, exe, class: kind, active: pid % 2 === 1, selectable: ["browser", "music", "unknown"].includes(kind),
  });
  const calls: unknown[] = [];
  Object.assign(window, { mockCalls: calls });
  mockIPC(
    (command, payload) => {
      const args = payload as { mix: Mix; open: boolean; entry: Sfx; text: string; shortcut: string };
      if (command !== "snapshot") calls.push([command, args]);
      switch (command) {
        case "initial": return initial;
        case "snapshot": return { snapshot: snapshot(), notices: [] };
        case "set_mix": mix = args.mix; return;
        case "set_gate": gate = args.open; return;
        case "panic_stop": gate = false; return;
        case "cancel_measurement": measurement = { kind: "idle" }; return;
        case "list_devices": return { microphones: [{ id: "m", name: "見本のマイク" }], headphones: [{ id: "h", name: "見本のヘッドホン" }] };
        case "list_apps": return [app("chrome.exe", "browser", 11), app("spotify.exe", "music", 12), app("game.exe", "unknown", 13), app("discord.exe", "voiceChat", 15)];
        case "update_sfx": return args.entry;
        case "check_shortcut": {
          const text = String(args.text);
          if (text.endsWith("F12")) throw "F12はWindowsが使うため登録できません";
          return { stealsTyping: !text.includes("Ctrl") && !text.includes("Alt") };
        }
        case "set_global_hotkey": throw `${String(args.shortcut)} は、効果音「拍手」で使っています`;
        case "pick_sfx": return { added: [sfx("9", "追加した音", "", null, 0.5)], failed: ["movie.mp4: 対応していない形式です(WAV、MP3、FLAC、OGG)"] };
      }
    },
    { shouldMockEvents: true },
  );
}
