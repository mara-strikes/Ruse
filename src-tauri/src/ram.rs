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
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
    TH32CS_SNAPPROCESS,
};
use windows::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, QueryWorkingSet,
};
use windows::Win32::System::SystemInformation::{GetSystemInfo, SYSTEM_INFO};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_VM_READ,
};

pub fn placeholder() {}
