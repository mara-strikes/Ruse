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

/// What one more live window is expected to cost, in MiB of private
/// working set. A live window measures roughly 600 MiB (issue #7), so
/// the guard prices a new window at that figure instead of letting it
/// open and warning after the memory is already spent.
pub const PER_WINDOW_ESTIMATE_MIB: u64 = 600;

/// Whether another profile window may open under the memory guard.
/// The guard reuses the warning threshold the user already set: a
/// threshold of 0 is off and admits, matching `Crossing`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admission {
    Allow,
    /// The profile already has a live window. Focus it instead of
    /// building a second one on the same data directory.
    AlreadyOpen,
    /// The watchdog has not produced a measurement yet, so there is
    /// nothing honest to price the new window against. The first
    /// window is never gated this way, only additional ones.
    RefuseUnmeasured,
    /// Opening the window is projected to cross the threshold.
    RefuseMemory {
        projected_mib: u64,
        threshold_mib: u32,
    },
}

/// Prices one additional window against the latest process-tree
/// measurement. Pure, so the guard can be tested without a WebView.
pub fn admit_additional_window(
    already_open: bool,
    current_mib: Option<u64>,
    threshold_mib: u32,
) -> Admission {
    if already_open {
        return Admission::AlreadyOpen;
    }
    if threshold_mib == 0 {
        return Admission::Allow;
    }
    let Some(current_mib) = current_mib else {
        return Admission::RefuseUnmeasured;
    };
    let projected_mib = current_mib.saturating_add(PER_WINDOW_ESTIMATE_MIB);
    if projected_mib > u64::from(threshold_mib) {
        Admission::RefuseMemory {
            projected_mib,
            threshold_mib,
        }
    } else {
        Admission::Allow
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
    if read.is_err() {
        return 0;
    }
    (u64::from(creation.dwHighDateTime) << 32) | u64::from(creation.dwLowDateTime)
}

fn page_size() -> u64 {
    let mut info = SYSTEM_INFO::default();
    unsafe { GetSystemInfo(&mut info) };
    u64::from(info.dwPageSize).max(4096)
}

fn snapshot_processes() -> Option<Vec<ProcInfo>> {
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()? };
    let _guard = OwnedHandle::new(snapshot);
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    if unsafe { Process32FirstW(snapshot, &mut entry) }.is_err() {
        return None;
    }
    let mut vec = Vec::new();
    loop {
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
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
    // The buffer is NumberOfEntries followed by one Flags word per page.
    // It is sized from the working set, then retried larger, because the
    // working set can grow between sizing and querying.
    let mut counters = PROCESS_MEMORY_COUNTERS {
        cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    let sized = unsafe { GetProcessMemoryInfo(handle, &mut counters, counters.cb) };
    if sized.is_err() {
        return None;
    }
    let pages = counters.WorkingSetSize as u64 / page.max(1);
    let mut entries = pages + 1024;
    if entries < 8192 {
        entries = 8192;
    }
    for _ in 0..4 {
        let mut buffer: Vec<usize> = vec![0; entries as usize + 1];
        let size = (buffer.len() * std::mem::size_of::<usize>()) as u32;
        let pointer = buffer.as_mut_ptr() as *mut core::ffi::c_void;
        let ok = unsafe { QueryWorkingSet(handle, pointer, size) };
        if ok.is_ok() {
            let reported = buffer[0].min(buffer.len() - 1);
            let private = count_private_pages(&buffer[1..1 + reported]);
            return Some(private as u64 * page);
        }
        let needed = buffer[0] as u64;
        if needed <= entries {
            return None;
        }
        entries = needed + 1024;
    }
    None
}

fn descendant_working_set(pid: u32, expected_created: u64, page: u64) -> Option<u64> {
    let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ;
    let opened = unsafe { OpenProcess(access, false, pid) };
    let handle = opened.ok()?;
    let owned = OwnedHandle::new(handle);
    // The snapshot and the read are not atomic. If this PID was reused in
    // between, its creation time no longer matches and it is not part of
    // the tree any more.
    if expected_created != 0 && creation_ticks(owned.0) != expected_created {
        return None;
    }
    private_working_set(owned.0, page)
}

pub fn read_tree_private_working_set() -> Option<u64> {
    let start = Instant::now();
    let procs = snapshot_processes()?;
    let root = std::process::id();
    let pids = tree_pids(root, &procs);
    let mut created: HashMap<u32, u64> = HashMap::new();
    for proc in &procs {
        created.insert(proc.pid, proc.created);
    }
    let page = page_size();
    let mut total: u64 = 0;
    let mut root_read = false;
    for pid in &pids {
        let bytes = if *pid == root {
            private_working_set(unsafe { GetCurrentProcess() }, page)
        } else {
            let expected = created.get(pid).copied().unwrap_or(0);
            descendant_working_set(*pid, expected, page)
        };
        match bytes {
            Some(bytes) => {
                total += bytes;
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
    if !root_read {
        log::warn!("memory read failed: the shell process could not be read");
        return None;
    }
    // The elapsed time is the measured cost of a read, logged every time
    // so the refresh cadence can be judged from real numbers.
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
    log::info!(
        "private working set {} across {} processes, read in {elapsed_ms:.1} ms",
        format_mib(total),
        pids.len()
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
                let core = app.state::<crate::state::AppCore>();
                let config = core.config_snapshot();
                let mib = (bytes + 512 * 1024) / (1024 * 1024);
                // The latest measurement is what the additional-window
                // guard prices against (issue #7). Log a refusal while
                // no second window exists yet, so the estimate can be
                // judged against real numbers before it gates anyone.
                core.set_last_ram_mib(mib);
                if let Admission::RefuseMemory {
                    projected_mib,
                    threshold_mib,
                } = admit_additional_window(false, Some(mib), config.ram_warning_threshold_mib)
                {
                    log::info!(
                        "memory guard would refuse an additional profile window: \
                         {mib} MiB across {} live window(s) now, about \
                         {projected_mib} MiB projected, threshold {threshold_mib} MiB",
                        core.live_window_count()
                    );
                }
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
        ProcInfo {
            pid,
            parent_pid,
            created,
        }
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
        let procs = &[proc(1, 0, 100), proc(2, 1, 50), proc(3, 2, 60)];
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

    #[test]
    fn admission_focuses_a_profile_that_is_already_open() {
        assert_eq!(
            admit_additional_window(true, Some(100), 10_000),
            Admission::AlreadyOpen
        );
    }

    #[test]
    fn admission_is_off_at_zero_threshold() {
        assert_eq!(
            admit_additional_window(false, Some(10_000), 0),
            Admission::Allow
        );
        assert_eq!(admit_additional_window(false, None, 0), Admission::Allow);
    }

    #[test]
    fn admission_refuses_until_the_watchdog_has_measured() {
        assert_eq!(
            admit_additional_window(false, None, 2_000),
            Admission::RefuseUnmeasured
        );
    }

    #[test]
    fn admission_prices_the_new_window_before_opening_it() {
        // 900 MiB now plus the 600 MiB estimate fits a 1500 MiB budget
        // exactly and crosses a 1499 MiB one.
        assert_eq!(
            admit_additional_window(false, Some(900), 1_500),
            Admission::Allow
        );
        assert_eq!(
            admit_additional_window(false, Some(900), 1_499),
            Admission::RefuseMemory {
                projected_mib: 1_500,
                threshold_mib: 1_499,
            }
        );
    }
}
