//! `RegisterHotKey` によるグローバルホットキー。画面のスレッドを通さない。

use std::sync::mpsc;
use std::thread::JoinHandle;

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, MOD_ALT, MOD_CONTROL,
    MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey, SendInput, UnregisterHotKey, VIRTUAL_KEY, VK_CONTROL,
    VK_F1, VK_MENU, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_HOTKEY, WM_QUIT,
};

/// 修飾キーと、Windowsの仮想キー番号の組
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Hotkey {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub key: u16,
}

impl Hotkey {
    /// Ctrl+Alt+F(番号)
    pub const fn ctrl_alt_f(number: u16) -> Self {
        Self {
            ctrl: true,
            alt: true,
            shift: false,
            key: VK_F1.0 + number - 1,
        }
    }

    /// キー操作を合成する。遅延の測定だけに使う。
    pub fn press_for_test(self) -> bool {
        let event = |key, up| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: key,
                    dwFlags: if up {
                        KEYEVENTF_KEYUP
                    } else {
                        Default::default()
                    },
                    ..Default::default()
                },
            },
        };
        let mut keys = Vec::new();
        for (used, key) in [
            (self.ctrl, VK_CONTROL),
            (self.alt, VK_MENU),
            (self.shift, VK_SHIFT),
        ] {
            if used {
                keys.push(key);
            }
        }
        keys.push(VIRTUAL_KEY(self.key));
        let down = keys.iter().map(|k| event(*k, false));
        let up = keys.iter().rev().map(|k| event(*k, true));
        let inputs: Vec<INPUT> = down.chain(up).collect();
        unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) == inputs.len() as u32 }
    }
}

pub struct Hotkeys {
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
    /// ほかのアプリが使っているなどの理由で登録できなかったキー
    pub failed: Vec<Hotkey>,
}

impl Hotkeys {
    pub fn register(keys: &[Hotkey], mut pressed: impl FnMut(Hotkey) + Send + 'static) -> Self {
        let keys = keys.to_vec();
        let (ready, wait) = mpsc::channel();
        let thread = std::thread::spawn(move || unsafe {
            let mut message = MSG::default();
            // メッセージの受け口を先に作っておかないと、終了の合図を取りこぼす
            let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
            let mut failed = Vec::new();
            for (id, key) in keys.iter().enumerate() {
                let mut modifiers = MOD_NOREPEAT;
                for (used, flag) in [
                    (key.ctrl, MOD_CONTROL),
                    (key.alt, MOD_ALT),
                    (key.shift, MOD_SHIFT),
                ] {
                    if used {
                        modifiers |= flag;
                    }
                }
                if RegisterHotKey(None, id as i32, modifiers, key.key as u32).is_err() {
                    failed.push(*key);
                }
            }
            let _ = ready.send((GetCurrentThreadId(), failed));
            while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                if message.message == WM_HOTKEY
                    && let Some(key) = keys.get(message.wParam.0)
                {
                    pressed(*key);
                }
            }
            for id in 0..keys.len() {
                let _ = UnregisterHotKey(None, id as i32);
            }
        });
        let (thread_id, failed) = wait.recv().expect("ホットキーのスレッドが起動しない");
        Self {
            thread_id,
            thread: Some(thread),
            failed,
        }
    }
}

impl Drop for Hotkeys {
    fn drop(&mut self) {
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
