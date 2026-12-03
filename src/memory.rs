//! Memory saving for tabs you can't see.
//!
//! Three steps, lightest first:
//! 1. Hidden tab -> WebView2 "low memory" target: it drops caches and keeps
//!    less in RAM (instant, the page keeps running).
//! 2. Hidden for SUSPEND_AFTER -> suspended: scripts and timers stop and more
//!    memory is freed; it wakes instantly when shown again.
//! 3. Hidden for the "sleep" time from the settings -> the webview is closed
//!    completely and the page reloads when clicked (see main.rs).

use std::time::Duration;
use wry::WebView;

/// How long a hidden tab stays fully running before it is suspended.
/// LARP_SUSPEND_SECS overrides it (for testing).
pub fn suspend_after() -> Duration {
    std::env::var("LARP_SUSPEND_SECS")
        .ok()
        .and_then(|s| s.parse().ok())
        .map(Duration::from_secs)
        .unwrap_or(Duration::from_secs(30))
}

#[cfg(windows)]
mod win {
    use super::*;
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2_19, ICoreWebView2_3, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
    };
    use webview2_com::TrySuspendCompletedHandler;
    use windows::core::Interface;
    use wry::WebViewExtWindows;

    /// Tell WebView2 to keep as little in memory as it can (true) or go back to normal.
    pub fn set_low_memory(view: &WebView, low: bool) {
        unsafe {
            if let Ok(core) = view.webview().cast::<ICoreWebView2_19>() {
                let level = if low {
                    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
                } else {
                    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
                };
                let _ = core.SetMemoryUsageTargetLevel(level);
            }
        }
    }

    /// Freezes a hidden tab (only works while it is not visible).
    pub fn suspend(view: &WebView) {
        unsafe {
            if let Ok(core) = view.webview().cast::<ICoreWebView2_3>() {
                let done = TrySuspendCompletedHandler::create(Box::new(|_hr, _ok| Ok(())));
                let _ = core.TrySuspend(&done);
            }
        }
    }

    pub fn resume(view: &WebView) {
        unsafe {
            if let Ok(core) = view.webview().cast::<ICoreWebView2_3>() {
                let _ = core.Resume();
            }
        }
    }
}

#[cfg(windows)]
pub use win::{resume, set_low_memory, suspend};

/// RAM Larp uses right now, in MB: this process plus every WebView2 process
/// it started (pages, GPU, network...), counted like Task Manager does
/// ("private working set" = memory only Larp is using).
#[cfg(windows)]
pub fn usage_mb() -> u64 {
    process_list().iter().map(|p| p.mb).sum()
}

/// One process of Larp (for the task manager).
#[derive(serde::Serialize)]
pub struct ProcessInfo {
    pub pid: u32,
    pub name: String,
    /// Private working set in MB (like Task Manager)
    pub mb: u64,
}

/// Larp and every process it started, with memory use.
#[cfg(windows)]
pub fn process_list() -> Vec<ProcessInfo> {
    use std::collections::{HashMap, HashSet};
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2};
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

    unsafe {
        // parent -> children for all processes
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return Vec::new() };
        let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
        let mut names: HashMap<u32, String> = HashMap::new();
        let mut entry = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                children.entry(entry.th32ParentProcessID).or_default().push(entry.th32ProcessID);
                let n = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
                names.insert(entry.th32ProcessID, String::from_utf16_lossy(&entry.szExeFile[..n]));
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);

        // walk down from Larp
        let mut tree = vec![std::process::id()];
        let mut seen = HashSet::new();
        let mut i = 0;
        while i < tree.len() {
            let pid = tree[i];
            if let Some(kids) = children.get(&pid) {
                for &k in kids {
                    if k != pid && seen.insert(k) {
                        tree.push(k);
                    }
                }
            }
            i += 1;
        }

        let mut out = Vec::new();
        for pid in tree {
            let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { continue };
            let mut c = PROCESS_MEMORY_COUNTERS_EX2 { cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32, ..Default::default() };
            if GetProcessMemoryInfo(h, &mut c as *mut _ as *mut PROCESS_MEMORY_COUNTERS, c.cb).is_ok() {
                out.push(ProcessInfo {
                    pid,
                    name: names.get(&pid).cloned().unwrap_or_default(),
                    mb: c.PrivateWorkingSetSize as u64 / (1024 * 1024),
                });
            }
            let _ = CloseHandle(h);
        }
        out
    }
}

#[cfg(not(windows))]
pub fn usage_mb() -> u64 {
    0
}

#[cfg(not(windows))]
pub fn process_list() -> Vec<ProcessInfo> {
    Vec::new()
}

#[cfg(not(windows))]
pub fn set_low_memory(_view: &WebView, _low: bool) {}
#[cfg(not(windows))]
pub fn suspend(_view: &WebView) {}
#[cfg(not(windows))]
pub fn resume(_view: &WebView) {}
