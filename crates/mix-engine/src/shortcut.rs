use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// 「Ctrl+Alt+F9」のような、キーの組み合わせ
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Shortcut {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// Windowsの仮想キー番号
    pub key: u16,
}

/// 文字と数字とF1〜F24以外で使えるキー
const NAMED_KEYS: &[(&str, u16)] = &[
    ("Space", 0x20),
    ("PageUp", 0x21),
    ("PageDown", 0x22),
    ("End", 0x23),
    ("Home", 0x24),
    ("Left", 0x25),
    ("Up", 0x26),
    ("Right", 0x27),
    ("Down", 0x28),
    ("Insert", 0x2D),
    ("Delete", 0x2E),
    ("NumMultiply", 0x6A),
    ("NumAdd", 0x6B),
    ("NumSubtract", 0x6D),
    ("NumDecimal", 0x6E),
    ("NumDivide", 0x6F),
    ("Pause", 0x13),
    ("ScrollLock", 0x91),
];

impl Shortcut {
    /// ゲームなどの入力を奪いやすい組み合わせ。登録はできるが、画面で警告する。
    pub fn steals_typing(&self) -> bool {
        !self.ctrl && !self.alt && !(0x70..=0x87).contains(&self.key)
    }
}

impl fmt::Display for Shortcut {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        for (used, name) in [
            (self.ctrl, "Ctrl"),
            (self.alt, "Alt"),
            (self.shift, "Shift"),
        ] {
            if used {
                write!(f, "{name}+")?;
            }
        }
        match self.key {
            0x30..=0x39 | 0x41..=0x5A => write!(f, "{}", self.key as u8 as char),
            0x60..=0x69 => write!(f, "Num{}", self.key - 0x60),
            0x70..=0x87 => write!(f, "F{}", self.key - 0x6F),
            key => match NAMED_KEYS.iter().find(|(_, k)| *k == key) {
                Some((name, _)) => f.write_str(name),
                None => write!(f, "?{key}"),
            },
        }
    }
}

impl FromStr for Shortcut {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let mut shortcut = Self {
            ctrl: false,
            alt: false,
            shift: false,
            key: 0,
        };
        let mut parts = text.split('+').peekable();
        while let Some(part) = parts.next() {
            if parts.peek().is_some() {
                match part {
                    "Ctrl" => shortcut.ctrl = true,
                    "Alt" => shortcut.alt = true,
                    "Shift" => shortcut.shift = true,
                    _ => return Err(format!("使えない修飾キーです: {part}")),
                }
                continue;
            }
            let number = |prefix: &str| part.strip_prefix(prefix)?.parse::<u16>().ok();
            shortcut.key = match part.as_bytes() {
                [c @ (b'0'..=b'9' | b'A'..=b'Z')] => *c as u16,
                _ => match (number("F"), number("Num")) {
                    // F12はWindowsのデバッガー用に予約されている
                    (Some(12), _) => return Err("F12はWindowsが使うため登録できません".into()),
                    (Some(n @ 1..=24), _) => 0x6F + n,
                    (_, Some(n @ 0..=9)) => 0x60 + n,
                    _ => NAMED_KEYS
                        .iter()
                        .find(|(name, _)| *name == part)
                        .map(|(_, key)| *key)
                        .ok_or_else(|| format!("使えないキーです: {part}"))?,
                },
            };
        }
        Ok(shortcut)
    }
}

impl TryFrom<String> for Shortcut {
    type Error = String;
    fn try_from(text: String) -> Result<Self, String> {
        text.parse()
    }
}

impl From<Shortcut> for String {
    fn from(shortcut: Shortcut) -> Self {
        shortcut.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_round_trips() {
        for text in [
            "Ctrl+Alt+F9",
            "Shift+A",
            "Num0",
            "Ctrl+NumAdd",
            "F24",
            "Alt+PageUp",
            "7",
        ] {
            assert_eq!(text.parse::<Shortcut>().unwrap().to_string(), text);
        }
        assert_eq!("Ctrl+Alt+F9".parse::<Shortcut>().unwrap().key, 0x78);
    }

    #[test]
    fn unusable_keys_are_rejected_with_a_reason() {
        for text in ["", "Ctrl+", "Ctrl+F12", "Win+A", "F25", "Ctrl+あ"] {
            assert!(text.parse::<Shortcut>().is_err(), "{text}");
        }
    }

    #[test]
    fn plain_letters_are_flagged() {
        assert!("A".parse::<Shortcut>().unwrap().steals_typing());
        assert!("Shift+A".parse::<Shortcut>().unwrap().steals_typing());
        assert!(!"F9".parse::<Shortcut>().unwrap().steals_typing());
        assert!(!"Ctrl+A".parse::<Shortcut>().unwrap().steals_typing());
    }
}
