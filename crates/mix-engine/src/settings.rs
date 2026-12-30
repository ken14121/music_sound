use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::Shortcut;

/// 音量に関する設定。保存されるのはこの値で、音声スレッドへは [`MixParams`] にして渡す。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MixSettings {
    pub mic_db: f32,
    pub mic_muted: bool,
    pub browser_db: f32,
    pub browser_muted: bool,
    pub sfx_friends_db: f32,
    pub sfx_friends_muted: bool,
    pub sfx_self_db: f32,
    pub sfx_self_muted: bool,
    pub ducking: bool,
    pub ducking_depth_db: f32,
    /// ピークの上限(dBFS)
    pub ceiling_db: f32,
    /// ブラウザと効果音それぞれの、聞こえる大きさの上限(LUFS)
    pub loudness_cap_lufs: f32,
    /// ブラウザを声より何dB小さく抑えるか
    pub browser_below_voice_db: f32,
    /// 効果音を声より何dB小さく抑えるか
    pub sfx_below_voice_db: f32,
    /// 測定した声の大きさ(マイクの音量を掛ける前)。測っていなければ `None`
    pub voice_lufs: Option<f32>,
    /// マイクとのずれを打ち消すため、ブラウザの音を遅らせる量
    pub browser_delay_ms: f32,
}

impl Default for MixSettings {
    fn default() -> Self {
        Self {
            mic_db: 0.0,
            mic_muted: false,
            browser_db: -12.0,
            browser_muted: false,
            sfx_friends_db: 0.0,
            sfx_friends_muted: false,
            sfx_self_db: -12.0,
            sfx_self_muted: false,
            ducking: true,
            ducking_depth_db: -12.0,
            ceiling_db: -3.0,
            loudness_cap_lufs: -16.0,
            browser_below_voice_db: 6.0,
            sfx_below_voice_db: 0.0,
            voice_lufs: None,
            browser_delay_ms: 0.0,
        }
    }
}

impl MixSettings {
    /// 声の大きさの目安。マイクの音量はここに近づけるよう勧める。
    pub const RECOMMENDED_VOICE_LUFS: f32 = -20.0;

    /// 範囲外や壊れた値を直す。設定ファイルは手で書き換えられることもある。
    pub fn sanitized(mut self) -> Self {
        fn fix(value: &mut f32, min: f32, max: f32, default: f32) {
            *value = if value.is_finite() {
                value.clamp(min, max)
            } else {
                default
            };
        }
        let d = Self::default();
        fix(&mut self.mic_db, -60.0, 24.0, d.mic_db);
        fix(&mut self.browser_db, -60.0, 12.0, d.browser_db);
        fix(&mut self.sfx_friends_db, -60.0, 12.0, d.sfx_friends_db);
        fix(&mut self.sfx_self_db, -60.0, 12.0, d.sfx_self_db);
        fix(&mut self.ducking_depth_db, -40.0, 0.0, d.ducking_depth_db);
        fix(&mut self.ceiling_db, -20.0, -1.0, d.ceiling_db);
        fix(
            &mut self.loudness_cap_lufs,
            -40.0,
            -10.0,
            d.loudness_cap_lufs,
        );
        fix(
            &mut self.browser_below_voice_db,
            0.0,
            30.0,
            d.browser_below_voice_db,
        );
        fix(
            &mut self.sfx_below_voice_db,
            0.0,
            30.0,
            d.sfx_below_voice_db,
        );
        fix(&mut self.browser_delay_ms, 0.0, 200.0, 0.0);
        self.voice_lufs = self
            .voice_lufs
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(-70.0, 0.0));
        self
    }

    /// 測った声を目安の大きさにするための、マイクの音量
    pub fn recommended_mic_db(voice_lufs: f32) -> f32 {
        (Self::RECOMMENDED_VOICE_LUFS - voice_lufs)
            .clamp(-12.0, 24.0)
            .round()
    }

    pub(crate) fn params(&self) -> MixParams {
        let s = self.clone().sanitized();
        let gain = |db: f32, muted: bool| if muted { 0.0 } else { mix_core::db_to_gain(db) };
        // 2種類の上限のうち、厳しいほうを使う
        let cap = |below: f32| match s.voice_lufs {
            Some(voice) => s.loudness_cap_lufs.min(voice + s.mic_db - below),
            None => s.loudness_cap_lufs,
        };
        MixParams {
            mic_gain: gain(s.mic_db, s.mic_muted),
            browser_gain: gain(s.browser_db, s.browser_muted),
            sfx_friends_gain: gain(s.sfx_friends_db, s.sfx_friends_muted),
            sfx_self_gain: gain(s.sfx_self_db, s.sfx_self_muted),
            ceiling_db: s.ceiling_db,
            browser_cap_lufs: cap(s.browser_below_voice_db),
            sfx_cap_lufs: cap(s.sfx_below_voice_db),
            ducking: mix_core::DuckingSettings {
                enabled: s.ducking && !s.mic_muted,
                depth_db: s.ducking_depth_db,
                threshold_lufs: s.voice_lufs.map_or(-50.0, |voice| voice - 15.0),
            },
        }
    }
}

/// 音声スレッドへ渡す値
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MixParams {
    pub(crate) mic_gain: f32,
    pub(crate) browser_gain: f32,
    pub(crate) sfx_friends_gain: f32,
    pub(crate) sfx_self_gain: f32,
    pub(crate) ceiling_db: f32,
    pub(crate) browser_cap_lufs: f32,
    pub(crate) sfx_cap_lufs: f32,
    pub(crate) ducking: mix_core::DuckingSettings,
}

/// 取り込む対象。手動で選んだアプリは、次回の起動では同じ番号にならないので保存しない。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum TargetSetting {
    MusicChrome,
    MusicEdge,
    #[serde(rename_all = "camelCase")]
    App {
        pid: u32,
        started_at: u64,
        exe: String,
    },
}

/// ホットキーで行う操作
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum Action {
    ToggleBrowser,
    StopSfx,
    /// 効果音を止め、ブラウザの送出もOFFにする
    Panic,
    ToggleMicMute,
    PlaySfx {
        id: String,
    },
}

#[derive(Clone, Debug)]
pub struct EngineSettings {
    pub mix: MixSettings,
    /// `None` は、Windowsの既定の通信用マイク
    pub mic_id: Option<String>,
    pub headphone_id: Option<String>,
    pub target: Option<TargetSetting>,
    /// 再生機器への先渡しを半分にする
    pub low_latency: bool,
    pub hotkeys: Vec<(Shortcut, Action)>,
    /// 専用プロファイルを置くフォルダー
    pub browser_folder: PathBuf,
    /// 利用者が「選択不可」にした実行ファイル
    pub blocked_apps: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stricter_of_the_two_caps_is_used() {
        let mut s = MixSettings::default();
        assert_eq!(s.params().browser_cap_lufs, -16.0);
        s.voice_lufs = Some(-40.0);
        s.mic_db = 20.0; // 声は -20LUFS で届く
        assert_eq!(s.params().browser_cap_lufs, -26.0);
        assert_eq!(s.params().sfx_cap_lufs, -20.0);
        s.voice_lufs = Some(-10.0);
        s.mic_db = 0.0;
        assert_eq!(s.params().browser_cap_lufs, -16.0);
    }

    #[test]
    fn broken_values_are_repaired() {
        let s = MixSettings {
            mic_db: f32::NAN,
            ceiling_db: 40.0,
            voice_lufs: Some(f32::INFINITY),
            ..Default::default()
        }
        .sanitized();
        assert_eq!((s.mic_db, s.ceiling_db, s.voice_lufs), (0.0, -1.0, None));
    }

    #[test]
    fn quiet_voice_gets_a_recommended_gain() {
        assert_eq!(MixSettings::recommended_mic_db(-43.0), 23.0);
        assert_eq!(MixSettings::recommended_mic_db(-60.0), 24.0);
    }
}
