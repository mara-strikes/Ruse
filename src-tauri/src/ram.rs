//! The memory number in the tray menu, and the warning that can follow it.
//!
//! The number is the private working set of the shell process tree: the
//! shell plus its WebView2 descendants, resident pages that are neither
//! shared nor sharable. That is the same figure the measurement script
//! reports as WorkingSetPrivate, counted here from QueryWorkingSet page
//! flags instead of a performance counter query. The tree is walked by
//! ancestry with a creation-time guard, again matching the script, so a
//! reused PID cannot pull an unrelated process into the total.
//!
//! Nothing here reads the page. The warning offers Destroy now through
//! the existing gate and never destroys on its own.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager};

use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, QueryWorkingSet, PROCESS_MEMORY_COUNTERS,
};
use windows::Win32::System::SystemInformation::{GetSystemInfo, SYSTEM_INFO};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_VM_READ,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcInfo {
    pub pid: u32,
    pub parent_pid: u32,
    pub created: u64,
}

pub fn tree_pids(root: u32, procs: &[ProcInfo]) -> Vec<u32> {
    let mut out = Vec::new();
    let mut q = VecDeque::new();
    let mut seen = HashSet::new();
    let mut by_parent: HashMap<u32, Vec<&ProcInfo>> = HashMap::new();
    for proc in procs {
        by_parent.entry(proc.parent_pid).or_default().push(proc);
    }
    q.push_back(root);
    seen.insert(root);
    while let Some(pid) = q.pop_front() {
        out.push(pid);
        if let Some(children) = by_parent.get(&pid) {
            let parent_created = procs
                .iter()
                .find(|proc| proc.pid == pid)
                .map(|proc| proc.created)
                .unwrap_or(0);
            for child in children {
                // A child created before its parent is a reused PID wearing
                // a stale parent link, not a descendant.
                if child.created != 0 && parent_created != 0 && child.created < parent_created {
                    continue;
                }
                if seen.insert(child.pid) {
                    q.push_back(child.pid);
                }
            }
        }
    }
    out
}

pub fn count_private_pages(flags: &[usize]) -> usize {
    flags.iter().filter(|&&w| (w & (1 << 8)) == 0).count()
}

pub fn format_mib(bytes: u64) -> String {
    let mib = (bytes + 524_288) / 1_048_576;
    format!("{mib} MiB")
}

pub struct Crossing {
    above: bool,
}

impl Crossing {
    pub const fn new() -> Self {
        Self { above: false }
    }

    /// True exactly once when the total crosses from at or below the
    /// threshold to above it. Dropping back rearms it. A threshold of 0
    /// is off: it never fires.
    pub fn observe(&mut self, mib: u64, threshold_mib: u32) -> bool {
        if threshold_mib == 0 {
            self.above = false;
            return false;
        }
        let now_above = mib > u64::from(threshold_mib);
        let crossed = !self.above && now_above;
        self.above = now_above;
        crossed
    }
}

struct OwnedHandle(HANDLE);

impl OwnedHandle {
    fn new(handle: HANDLE) -> Self {
        Self(handle)
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn creation_ticks(handle: HANDLE) -> u64 {
    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    let read = unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) };
    read.map_or(0, |_| {
        (u64::from(creation.dwHighDateTime) << 32) | u64::from(creation.dwLowDateTime)
    })
}

fn page_size() -> u64 {
    let mut info = SYSTEM_INFO::default();
    unsafe { GetSystemInfo(&mut info) };
    let size = info.dwPageSize as u64;
    if size == 0 {
        4096
    } else {
        size
    }
}

fn snapshot_processes() -> Option<Vec<ProcInfo>> {
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()? };
    let _guard = OwnedHandle::new(snapshot);
    let mut entry = PROCESSENTRY32W::default();
    entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
    if unsafe { Process32FirstW(snapshot, &mut entry) }.is_err() {
        return None;
    }
    let mut vec = Vec::new();
    loop {
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let pid = entry.th32ProcessID;
        let parent = entry.th32ParentProcessID;
        let created = if pid == std::process::id() {
            creation_ticks(unsafe { GetCurrentProcess() })
        } else {
            match unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) } {
                Ok(handle) => {
                    let owned = OwnedHandle::new(handle);
                    creation_ticks(owned.0)
                }
                Err(_) => 0,
            }
        };
        vec.push(ProcInfo { pid, parent_pid: parent, created });
        if unsafe { Process32NextW(snapshot, &mut entry) }.is_err() {
            break;
        }
    }
    if vec.is_empty() {
        None
    } else {
        Some(vec)
    }
}
