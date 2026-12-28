//! The few Windows calls the app needs: restarting elevated, opening a file
//! with its default program, and launching an installer (with its own UAC
//! prompt if it asks for one) while keeping a handle to wait on.

use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::Threading::{INFINITE, WaitForSingleObject};
use windows_sys::Win32::UI::Shell::{
    SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW, ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    s.encode_wide().chain([0]).collect()
}

/// Starts this program again as administrator. True if it started; the
/// caller should then close this window.
pub fn restart_elevated() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let verb = wide("runas".as_ref());
    let file = wide(exe.as_os_str());
    // SAFETY: null-terminated strings that outlive the call.
    let r = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    r as usize > 32
}

/// Opens a file with its default program (a report in the browser).
pub fn open(path: &Path) {
    let verb = wide("open".as_ref());
    let file = wide(path.as_os_str());
    // SAFETY: as above.
    unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        );
    }
}

/// A launched program.
pub struct Process(usize);

impl Process {
    /// Waits until it ends.
    pub fn wait(self) {
        let h = self.0 as HANDLE;
        // SAFETY: a process handle owned by this value, closed once.
        unsafe {
            WaitForSingleObject(h, INFINITE);
            CloseHandle(h);
        }
    }
}

/// Launches a program the way Explorer would, so installers that need
/// administrator rights get their own UAC prompt.
pub fn launch(path: &Path) -> Option<Process> {
    let verb = wide("open".as_ref());
    let file = wide(path.as_os_str());
    // SAFETY: a zeroed SHELLEXECUTEINFOW is valid; the strings outlive the call.
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS;
    info.lpVerb = verb.as_ptr();
    info.lpFile = file.as_ptr();
    info.nShow = SW_SHOWNORMAL;
    // SAFETY: `info` is filled in as the call expects.
    let ok = unsafe { ShellExecuteExW(&mut info) } != 0;
    (ok && !info.hProcess.is_null()).then_some(Process(info.hProcess as usize))
}
