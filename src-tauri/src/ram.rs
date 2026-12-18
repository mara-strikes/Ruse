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
        vec.push(ProcInfo {
            pid,
            parent_pid: parent,
            created,
        });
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

fn private_working_set(handle: HANDLE, page: u64) -> Option<u64> {
    let mut counters = PROCESS_MEMORY_COUNTERS::default();
    counters.cb = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    // The buffer is NumberOfEntries followed by one Flags word per page.
    // It is sized from the working set, then retried larger, because the
    // working set can grow between sizing and querying.
    let sized = unsafe { GetProcessMemoryInfo(handle, &mut counters, counters.cb) }.is_ok();
    let mut entries = if sized {
        (counters.WorkingSetSize as u64 / page.max(1)).max(1) + 1024
    } else {
        8192
    };
    entries = entries.max(8192);
    for _ in 0..4 {
        let mut buffer = vec![0usize; entries as usize + 1];
        let ok = unsafe {
            QueryWorkingSet(
                handle,
                buffer.as_mut_ptr() as *mut core::ffi::c_void,
                (buffer.len() * size_of::<usize>()) as u32,
            )
        };
        if ok.as_bool() {
            let reported = buffer[0].min(buffer.len().saturating_sub(1));
            let slice = &buffer[1..1 + reported];
            return Some(count_private_pages(slice) as u64 * page);
        }
        let needed = buffer[0];
        if needed > entries as usize {
            entries = (needed + 1024) as u64;
            continue;
        }
        return None;
    }
    None
}

pub fn read_tree_private_working_set() -> Option<u64> {
    let start = Instant::now();
    let procs = snapshot_processes()?;
    let root = std::process::id();
    let pids = tree_pids(root, &procs);
    let created: HashMap<u32, u64> = procs.iter().map(|proc| (proc.pid, proc.created)).collect();
    let page = page_size();
    let mut total: u64 = 0;
    let mut read_any = false;
    let mut root_read = false;
    for pid in &pids {
        let bytes = if *pid == root {
            private_working_set(unsafe { GetCurrentProcess() }, page)
        } else {
            unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, false, *pid) }
                .ok()
                .and_then(|handle| {
                    let owned = OwnedHandle::new(handle);
                    // The snapshot and the read are not atomic. If this PID
                    // was reused in between, its creation time no longer
                    // matches and it is not part of the tree any more.
                    let expected = created.get(pid).copied().unwrap_or(0);
                    if expected != 0 && creation_ticks(owned.0) != expected {
                        return None;
                    }
                    private_working_set(owned.0, page)
                })
        };
        match bytes {
            Some(b) => {
                total += b;
                read_any = true;
                if *pid == root {
                    root_read = true;
                }
            }
            // A descendant that exits mid-read is skipped. The root is
            // different: a shell-only number would mislead, so it fails
            // the whole read below.
            None => log::debug!("memory read skipped pid {pid}"),
        }
    }
    if !root_read || !read_any {
        log::warn!("memory read failed: the shell process could not be read");
        return None;
    }
    // The elapsed time is the measured cost of a read, logged every time
    // so the refresh cadence can be judged from real numbers.
    log::info!(
        "private working set {} across {} processes, read in {:.1} ms",
        format_mib(total),
        pids.len(),
        start.elapsed().as_secs_f64() * 1000.0
    );
    Some(total)
}

static REFRESHING: AtomicBool = AtomicBool::new(false);
static CROSSING: Mutex<Crossing> = Mutex::new(Crossing::new());

pub fn refresh(app: &AppHandle) {
    if REFRESHING.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    let spawned = thread::Builder::new()
        .name("ram-refresh".into())
        .spawn(move || {
            // Reset even if the read or the dialog panics, so one bad
            // refresh cannot disable the memory line for the session.
            struct ResetOnDrop;
            impl Drop for ResetOnDrop {
                fn drop(&mut self) {
                    REFRESHING.store(false, Ordering::SeqCst);
                }
            }
            let _reset = ResetOnDrop;
            let result = read_tree_private_working_set();
            // A failed read clears the line: no stale or zero number.
            crate::tray::set_memory_line(&app, result);
            if let Some(bytes) = result {
                let config = app.state::<crate::state::AppCore>().config_snapshot();
                let mib = (bytes + 512 * 1024) / (1024 * 1024);
                let crossed = CROSSING
                    .lock()
                    .map(|mut crossing| crossing.observe(mib, config.ram_warning_threshold_mib))
                    .unwrap_or(false);
                // The dialog blocks, so it runs here on the worker thread.
                // Destroy happens only on an explicit yes, through the
                // existing gate, which refuses while Enable destroy is off.
                if crossed
                    && crate::dialogs::ask_destroy_for_memory(
                        mib,
                        config.ram_warning_threshold_mib,
                        config.destroy_enabled,
                    )
                {
                    crate::windowing::destroy_now(&app);
                }
            }
        });
    if let Err(error) = spawned {
        REFRESHING.store(false, Ordering::SeqCst);
        log::warn!("could not spawn the memory refresh thread: {error}");
    }
}

pub fn start_watch(app: AppHandle) {
    // Refresh on menu open and on this slow timer only. Each read logs
    // its own elapsed time, so the cost stays measurable.
    let spawned = thread::Builder::new()
        .name("ram-watch".into())
        .spawn(move || {
            thread::sleep(Duration::from_secs(5));
            refresh(&app);
            loop {
                thread::sleep(Duration::from_secs(60));
                refresh(&app);
            }
        });
    if let Err(error) = spawned {
        log::warn!("could not spawn the memory watch thread: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proc(pid: u32, parent_pid: u32, created: u64) -> ProcInfo {
        ProcInfo { pid, parent_pid, created }
    }

    #[test]
    fn descendants_included_unrelated_excluded() {
        let procs = &[
            proc(1, 0, 10),
            proc(2, 1, 20),
            proc(3, 1, 30),
            proc(4, 2, 40),
            proc(8, 0, 50),
            proc(9, 8, 60),
        ];
        let mut res = tree_pids(1, procs);
        res.sort();
        assert_eq!(res, vec![1, 2, 3, 4]);
    }

    #[test]
    fn pid_reuse_guard_excludes_older_child() {
        let procs = &[
            proc(1, 0, 100),
            proc(2, 1, 50),
            proc(3, 2, 60),
        ];
        let res = tree_pids(1, procs);
        assert_eq!(res, vec![1]);
    }

    #[test]
    fn cycle_does_not_loop() {
        let mut v = tree_pids(1, &[proc(1, 2, 10), proc(2, 1, 10)]);
        v.sort();
        assert_eq!(v, vec![1, 2]);
    }

        #[test]
        fn root_absent_returns_root_only() {
        assert_eq!(tree_pids(7, &[]), vec![7]);
    }

        #[test]
        fn count_private_pages_counts_only_unshared() {
        assert_eq!(count_private_pages(&[0, 1 << 8, 0b101, (1 << 8) | 7]), 2);
        assert_eq!(count_private_pages(&[]), 0);
    }

    #[test]
    fn format_mib_rounds_to_nearest() {
        assert_eq!(format_mib(0), "0 MiB");
        assert_eq!(format_mib(1_048_576), "1 MiB");
        assert_eq!(format_mib(1_572_864), "2 MiB");
        assert_eq!(format_mib(1_572_863), "1 MiB");
    }

    #[test]
    fn crossing_fires_once_and_rearms() {
        let mut c = Crossing::new();
        assert!(!c.observe(90, 100));
        assert!(c.observe(101, 100));
        assert!(!c.observe(150, 100));
        assert!(!c.observe(100, 100));
        assert!(c.observe(101, 100));
    }

    #[test]
    fn crossing_off_at_zero_threshold() {
        let mut c = Crossing::new();
        assert!(!c.observe(10_000, 0));
        assert!(!c.observe(0, 0));
    }
}
