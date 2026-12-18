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

fn private_working_set(handle: HANDLE, page: u64) -> Option<u64> {
    // The buffer is NumberOfEntries followed by one Flags word per page.
    // It is sized from the working set, then retried larger, because the
    // working set can grow between sizing and querying.
    let mut counters = PROCESS_MEMORY_COUNTERS::default();
    counters.cb = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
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
        let size = (buffer.len() * size_of::<usize>()) as u32;
        let pointer = buffer.as_mut_ptr() as *mut core::ffi::c_void;
        let ok = unsafe { QueryWorkingSet(handle, pointer, size) };
        if ok.as_bool() {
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
    let handle = unsafe { OpenProcess(access, false, pid) }.ok()?;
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

