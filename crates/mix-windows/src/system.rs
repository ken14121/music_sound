use windows::Wdk::System::SystemServices::RtlGetVersion;
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Power::{ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState};
use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
use windows::Win32::System::Threading::{
    AvSetMmThreadCharacteristicsW, GetCurrentProcess, GetProcessTimes,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW, SW_SHOWNORMAL};
use windows::core::{PCWSTR, w};

/// プロセス単位ループバック録音の公式要件
pub const PROCESS_LOOPBACK_MIN_BUILD: u32 = 20348;

pub fn os_build() -> u32 {
    let mut info = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    let _ = unsafe { RtlGetVersion(&mut info) };
    info.dwBuildNumber
}

pub fn require_process_loopback() -> crate::Result<()> {
    let build = os_build();
    if build < PROCESS_LOOPBACK_MIN_BUILD {
        return Err(format!(
            "Windowsのビルドが古いため、ブラウザの音は取り込めません(必要:{PROCESS_LOOPBACK_MIN_BUILD}以上、現在:{build})"
        ));
    }
    Ok(())
}

/// WASAPIのタイムスタンプと同じ単位(100ナノ秒)の現在時刻
pub fn now_100ns() -> u64 {
    let (mut count, mut frequency) = (0i64, 0i64);
    unsafe {
        let _ = QueryPerformanceCounter(&mut count);
        let _ = QueryPerformanceFrequency(&mut frequency);
    }
    (count as i128 * 10_000_000 / frequency.max(1) as i128) as u64
}

/// 呼び出したスレッドを音声用の優先度にする。
pub fn use_audio_priority() -> bool {
    let mut index = 0;
    unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut index) }.is_ok()
}

/// 長時間測定の途中でPCが自動スリープしないようにする。プロセスの終了で元に戻る。
pub fn keep_awake() {
    unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
}

/// このプロセスが使ったCPU時間(秒)
pub fn cpu_seconds() -> f64 {
    let mut times = [FILETIME::default(); 4];
    let [created, exited, kernel, user] = &mut times;
    let _ = unsafe { GetProcessTimes(GetCurrentProcess(), created, exited, kernel, user) };
    (filetime(times[2]) + filetime(times[3])) as f64 / 1e7
}

/// このプロセスが確保しているメモリ(MB)
pub fn memory_mb() -> f64 {
    let mut counters = PROCESS_MEMORY_COUNTERS::default();
    let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    let _ = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size) };
    counters.PagefileUsage as f64 / 1_048_576.0
}

pub(crate) fn filetime(time: FILETIME) -> u64 {
    (time.dwHighDateTime as u64) << 32 | time.dwLowDateTime as u64
}

/// アプリの画面を出せないときに、理由を小さな窓で知らせる。
pub fn show_error(title: &str, text: &str) {
    let (title, text) = (crate::wide(title), crate::wide(text));
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(text.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_ICONERROR,
        )
    };
}

/// 既定のブラウザでページを開く。`https://` 以外は開かない。
pub fn open_url(url: &str) -> crate::Result<()> {
    if !url.starts_with("https://") {
        return Err("開けないアドレスです".into());
    }
    let url = crate::wide(url);
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(url.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    // 32以下は失敗を表す(Win32の決まり)
    if result.0 as isize > 32 {
        Ok(())
    } else {
        Err("ブラウザを開けませんでした".into())
    }
}
