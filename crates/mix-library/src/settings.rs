use std::path::Path;

use mix_engine::{MixSettings, Shortcut, TargetSetting};
use serde::{Deserialize, Serialize};

use crate::storage::{self, Loaded};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MusicBrowser {
    #[default]
    Chrome,
    Edge,
}

impl MusicBrowser {
    pub fn target(self) -> TargetSetting {
        match self {
            Self::Chrome => TargetSetting::MusicChrome,
            Self::Edge => TargetSetting::MusicEdge,
        }
    }
}

/// 効果音ごとではない、全体のホットキー
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GlobalAction {
    ToggleBrowser,
    StopSfx,
    Panic,
    ToggleMicMute,
}

/// 保存する設定。送出のON/OFFと、手動で選んだアプリは保存しない(起動直後は必ずOFFにするため)。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppSettings {
    pub setup_done: bool,
    pub mix: MixSettings,
    pub mic_id: Option<String>,
    pub headphone_id: Option<String>,
    pub music_browser: MusicBrowser,
    pub low_latency: bool,
    pub hotkeys: Vec<(GlobalAction, Shortcut)>,
    pub blocked_apps: Vec<String>,
}

impl Default for AppSettings {
    fn default() -> Self {
        let key = |text: &str| text.parse().expect("初期値のホットキーは正しい");
        Self {
            setup_done: false,
            mix: MixSettings::default(),
            mic_id: None,
            headphone_id: None,
            music_browser: MusicBrowser::default(),
            low_latency: false,
            hotkeys: vec![
                (GlobalAction::ToggleBrowser, key("Ctrl+Alt+F9")),
                (GlobalAction::StopSfx, key("Ctrl+Alt+F10")),
                (GlobalAction::Panic, key("Ctrl+Alt+F11")),
            ],
            blocked_apps: Vec::new(),
        }
    }
}

impl AppSettings {
    /// (設定, 壊れていて初期値に戻したか)
    pub fn load(folder: &Path) -> Result<(Self, bool), String> {
        Ok(
            match storage::load::<Self>(&folder.join("settings.json"))? {
                Loaded::Missing => (Self::default(), false),
                Loaded::Broken => (Self::default(), true),
                Loaded::Ok(mut settings) => {
                    settings.mix = settings.mix.sanitized();
                    // 前回ミュートのまま終わると、声が出ない理由に気づきにくい
                    settings.mix.mic_muted = false;
                    (settings, false)
                }
            },
        )
    }

    pub fn save(&self, folder: &Path) -> Result<(), String> {
        storage::save(&folder.join("settings.json"), self)
    }
}
