//! `RegisterHotKey` によるグローバルホットキー。画面のスレッドを通さない。

use std::sync::mpsc;
use std::thread::JoinHandle;

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, MOD_ALT, MOD_CONTROL,
    MOD_NOREPEAT, RegisterHotKey, SendInput, UnregisterHotKey, VIRTUAL_KEY, VK_CONTROL, VK_F1,
    VK_MENU,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_HOTKEY, WM_QUIT,
};

/// Ctrl+Alt+F(番号)
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CtrlAltF(pub u16);

impl CtrlAltF {
    fn key(self) -> VIRTUAL_KEY {
        VIRTUAL_KEY(VK_F1.0 + self.0 - 1)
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
        let keys = [VK_CONTROL, VK_MENU, self.key()];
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
    pub failed: Vec<CtrlAltF>,
}

impl Hotkeys {
    pub fn register(keys: &[CtrlAltF], mut pressed: impl FnMut(CtrlAltF) + Send + 'static) -> Self {
        let keys = keys.to_vec();
        let (ready, wait) = mpsc::channel();
        let thread = std::thread::spawn(move || unsafe {
            let mut message = MSG::default();
            // メッセージの受け口を先に作っておかないと、終了の合図を取りこぼす
            let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
            let mut failed = Vec::new();
            for key in &keys {
                let modifiers = MOD_CONTROL | MOD_ALT | MOD_NOREPEAT;
                if RegisterHotKey(None, key.0 as i32, modifiers, key.key().0 as u32).is_err() {
                    failed.push(*key);
                }
            }
            let _ = ready.send((GetCurrentThreadId(), failed));
            while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                if message.message == WM_HOTKEY {
                    pressed(CtrlAltF(message.wParam.0 as u16));
                }
            }
            for key in &keys {
                let _ = UnregisterHotKey(None, key.0 as i32);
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
