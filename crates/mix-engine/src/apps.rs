//! 手動で選ぶアプリの分類(仕様書5.3)

use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AppClass {
    /// ブラウザ。全タブの音が流れるので毎回警告する
    Browser,
    Music,
    /// ゲームなど、判別できないもの。確認してから選ぶ
    Unknown,
    /// 友人の声が本人に返るため選べない
    VoiceChat,
    /// 利用者が選べないようにしたもの
    BlockedByUser,
    /// このアプリ自身
    Itself,
}

impl AppClass {
    pub fn selectable(self) -> bool {
        matches!(self, Self::Browser | Self::Music | Self::Unknown)
    }
}

const BROWSERS: &[&str] = &[
    "chrome.exe",
    "msedge.exe",
    "firefox.exe",
    "brave.exe",
    "opera.exe",
    "vivaldi.exe",
];
const MUSIC: &[&str] = &[
    "spotify.exe",
    "itunes.exe",
    "applemusic.exe",
    "amazon music.exe",
    "musicbee.exe",
    "foobar2000.exe",
    "vlc.exe",
    "aimp.exe",
    "wmplayer.exe",
    "microsoft.media.player.exe",
];
/// 名前の先頭で判定する(discordcanary.exe などの別版を含めるため)
const VOICE_CHAT: &[&str] = &[
    "discord",
    "vesktop",
    "ts3client",
    "teamspeak",
    "mumble",
    "zoom",
    "skype",
    "ms-teams",
    "teams",
    "slack",
    "line.exe",
    "guilded",
    "webex",
];

pub fn classify(exe: &str, own_exe: &str, blocked: &[String]) -> AppClass {
    let exe = exe.to_lowercase();
    if exe == own_exe.to_lowercase() || exe == "msedgewebview2.exe" {
        AppClass::Itself
    } else if VOICE_CHAT.iter().any(|name| exe.starts_with(name)) {
        AppClass::VoiceChat
    } else if blocked.iter().any(|b| b.to_lowercase() == exe) {
        AppClass::BlockedByUser
    } else if BROWSERS.contains(&exe.as_str()) {
        AppClass::Browser
    } else if MUSIC.contains(&exe.as_str()) {
        AppClass::Music
    } else {
        AppClass::Unknown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_chat_and_itself_can_never_be_selected() {
        let blocked = vec!["Game.exe".to_string()];
        let class = |exe| classify(exe, "vc-mixer.exe", &blocked);
        for exe in [
            "Discord.exe",
            "DiscordCanary.exe",
            "vc-mixer.exe",
            "game.exe",
            "ms-teams.exe",
        ] {
            assert!(!class(exe).selectable(), "{exe}");
        }
        assert_eq!(class("CHROME.EXE"), AppClass::Browser);
        assert_eq!(class("spotify.exe"), AppClass::Music);
        assert_eq!(class("something.exe"), AppClass::Unknown);
    }
}
