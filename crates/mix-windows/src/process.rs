//! プロセスの一覧と親子関係。OSの一覧取得機能だけを使い、メモリは読まない。

use std::collections::{HashMap, HashSet};

use windows::Win32::Foundation::{CloseHandle, FILETIME, HWND, LPARAM};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
};
use windows::core::BOOL;

use crate::{Context, Result};

#[derive(Clone)]
pub struct Process {
    pub pid: u32,
    pub parent: u32,
    /// 実行ファイル名(小文字)
    pub exe: String,
}

pub struct ProcessTable(HashMap<u32, Process>);

impl ProcessTable {
    pub fn snapshot() -> Result<Self> {
        let mut table = HashMap::new();
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)
                .context("プロセスの一覧を取得できません")?;
            let mut entry = PROCESSENTRY32W {
                dwSize: size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            let mut next = Process32FirstW(snapshot, &mut entry);
            while next.is_ok() {
                let len = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(0);
                table.insert(
                    entry.th32ProcessID,
                    Process {
                        pid: entry.th32ProcessID,
                        parent: entry.th32ParentProcessID,
                        exe: String::from_utf16_lossy(&entry.szExeFile[..len]).to_lowercase(),
                    },
                );
                next = Process32NextW(snapshot, &mut entry);
            }
            let _ = CloseHandle(snapshot);
        }
        Ok(Self(table))
    }

    pub fn get(&self, pid: u32) -> Option<&Process> {
        self.0.get(&pid)
    }

    /// 実行ファイル名が同じ間だけ親をたどり、アプリの親プロセスを返す。
    pub fn root_of(&self, pid: u32) -> Option<&Process> {
        let mut current = self.get(pid)?;
        let mut seen = HashSet::from([pid]);
        while let Some(parent) = self.get(current.parent) {
            if parent.exe != current.exe
                || !seen.insert(parent.pid)
                || !is_older(parent.pid, current.pid)
            {
                break;
            }
            current = parent;
        }
        Some(current)
    }

    /// その実行ファイルの親プロセス(複数のプロファイルが動いていれば複数)
    pub fn roots_of_exe(&self, exe: &str) -> Vec<u32> {
        let exe = exe.to_lowercase();
        let mut roots: Vec<u32> = self
            .0
            .values()
            .filter(|p| p.exe == exe)
            .filter_map(|p| self.root_of(p.pid))
            .map(|p| p.pid)
            .collect();
        roots.sort_unstable();
        roots.dedup();
        roots
    }

    /// `root` とその子孫。取り込みの対象になる範囲の目安。
    pub fn tree(&self, root: u32) -> HashSet<u32> {
        let mut tree = HashSet::from([root]);
        let mut frontier = vec![root];
        while let Some(parent) = frontier.pop() {
            for process in self.0.values() {
                if process.parent == parent
                    && !tree.contains(&process.pid)
                    && is_older(parent, process.pid)
                {
                    tree.insert(process.pid);
                    frontier.push(process.pid);
                }
            }
        }
        tree
    }
}

/// プロセスの開始時刻。番号の使い回しを見分けるために使う。
pub fn started_at(pid: u32) -> Option<u64> {
    let mut times = [FILETIME::default(); 4];
    let [created, exited, kernel, user] = &mut times;
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let result = GetProcessTimes(process, created, exited, kernel, user);
        let _ = CloseHandle(process);
        result.ok()?;
    }
    Some(crate::system::filetime(times[0]))
}

/// 親の番号が使い回されていると、子より新しい「親」が見つかる。調べられない場合は親と見なす。
fn is_older(parent: u32, child: u32) -> bool {
    match (started_at(parent), started_at(child)) {
        (Some(parent), Some(child)) => parent <= child,
        _ => true,
    }
}

/// `pids` のプロセスが開いている窓の題名に、`word` を含むものがあるか。
/// 題名は記録も表示もせず、その場で調べるだけにする。
pub fn any_window_title_contains(pids: &HashSet<u32>, word: &str) -> bool {
    struct Search<'a> {
        pids: &'a HashSet<u32>,
        word: &'a str,
        found: bool,
    }
    unsafe extern "system" fn visit(window: HWND, search: LPARAM) -> BOOL {
        let search = unsafe { &mut *(search.0 as *mut Search) };
        let mut pid = 0;
        let mut title = [0u16; 512];
        unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
        if search.pids.contains(&pid) && unsafe { IsWindowVisible(window) }.as_bool() {
            let len = unsafe { GetWindowTextW(window, &mut title) }.max(0) as usize;
            search.found |= String::from_utf16_lossy(&title[..len]).contains(search.word);
        }
        BOOL::from(!search.found)
    }
    let mut search = Search {
        pids,
        word,
        found: false,
    };
    // 途中で打ち切るとエラーが返るが、結果は `found` で分かる
    let _ = unsafe { EnumWindows(Some(visit), LPARAM(&raw mut search as isize)) };
    search.found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tree_contains_grandchildren_but_not_parent() {
        let mut child = std::process::Command::new("cmd")
            .args(["/c", "ping -n 6 127.0.0.1 >nul"])
            .spawn()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_secs(2));
        let table = ProcessTable::snapshot().unwrap();
        let me = std::process::id();
        let from_child = table.tree(child.id());
        let from_me = table.tree(me);
        let _ = child.wait();

        let grandchild = from_child
            .iter()
            .find(|pid| table.get(**pid).is_some_and(|p| p.exe == "ping.exe"))
            .expect("孫プロセスが見つからない");
        assert!(from_me.contains(grandchild));
        assert!(!from_child.contains(&me));
        // 実行ファイル名が違う親へは、さかのぼらない
        assert_eq!(table.root_of(*grandchild).unwrap().pid, *grandchild);
    }
}
