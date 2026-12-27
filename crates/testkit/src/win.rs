//! Windows helpers for test processes.
//! Every `unsafe` block of the crate lives here and is listed in `docs/unsafe.md`.
#![allow(unsafe_code)]

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

use windows::Win32::Foundation::{ERROR_SUCCESS, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1, SE_KERNEL_OBJECT,
    SetSecurityInfo,
};
use windows::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl, PROTECTED_DACL_SECURITY_INFORMATION,
    PSECURITY_DESCRIPTOR, TOKEN_ACCESS_MASK,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::{
    Foundation::HWND,
    System::Console::GetConsoleWindow,
    UI::WindowsAndMessaging::{GA_ROOTOWNER, GetAncestor, IsWindowVisible},
};
use windows::core::PCWSTR;

/// Checks the window the user sees for this process's console, including a minimized one. Under
/// a terminal such as Windows Terminal the console window is a hidden pseudo window owned by the
/// terminal's window, so the root owner counts too.
pub fn console_window_visible() -> bool {
    // SAFETY: these calls only read the current console's window handle, its root owner and
    // their visibility; a stale or null handle makes them return null or false.
    unsafe {
        seen_window_visible(
            GetConsoleWindow(),
            |window| GetAncestor(window, GA_ROOTOWNER),
            |window| IsWindowVisible(window).as_bool(),
        )
    }
}

fn seen_window_visible(
    console: HWND,
    root_owner: impl Fn(HWND) -> HWND,
    visible: impl Fn(HWND) -> bool,
) -> bool {
    if console.is_invalid() {
        return false;
    }
    let owner = root_owner(console);
    visible(console) || (!owner.is_invalid() && owner != console && visible(owner))
}

#[cfg(test)]
mod tests {
    use super::{HWND, seen_window_visible};

    const NONE: HWND = HWND(std::ptr::null_mut());
    const CONSOLE: HWND = HWND(std::ptr::without_provenance_mut(1));
    const TERMINAL: HWND = HWND(std::ptr::without_provenance_mut(2));

    fn check(console: HWND, owner: HWND, shown: &[HWND]) -> bool {
        seen_window_visible(
            console,
            |window| if window == console { owner } else { NONE },
            |window| shown.contains(&window),
        )
    }

    #[test]
    fn no_console_window_is_not_visible() {
        assert!(!check(NONE, NONE, &[NONE]));
    }

    #[test]
    fn visible_classic_console_is_visible() {
        assert!(check(CONSOLE, CONSOLE, &[CONSOLE]));
    }

    #[test]
    fn hidden_pseudo_window_of_a_visible_terminal_is_visible() {
        assert!(check(CONSOLE, TERMINAL, &[TERMINAL]));
    }

    #[test]
    fn hidden_console_without_a_visible_owner_is_not_visible() {
        assert!(!check(CONSOLE, CONSOLE, &[]));
        assert!(!check(CONSOLE, NONE, &[]));
        assert!(!check(CONSOLE, TERMINAL, &[]));
    }
}

/// Memory the system allocated for the caller, released with `LocalFree` when dropped.
struct LocalMemory(*mut core::ffi::c_void);

impl Drop for LocalMemory {
    fn drop(&mut self) {
        // SAFETY: the pointer came from a call documented to be released with `LocalFree`
        // and is released only here.
        let _ = unsafe { LocalFree(Some(HLOCAL(self.0))) };
    }
}

/// The system error with the whole `HRESULT` as its code. The conversion `windows` offers keeps
/// only the Win32 part, which changes the number and the kind callers see.
fn hresult_error(error: windows::core::Error) -> io::Error {
    io::Error::from_raw_os_error(error.code().0)
}

/// What `restrict_own_process` closes to every other process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Restricted {
    /// The process object: opening it to query fails.
    Process,
    /// Its token: opening it to read the user fails.
    Token,
}

/// Replaces the access list of this process, or of its token, with one that lets in only the
/// system account. Other processes of the same user can then no longer open it, as with a
/// server of another account; handles opened before keep working. Run it only in a child
/// process made for that (`HelperProcess`), never in the test process itself.
pub fn restrict_own_process(part: Restricted) -> io::Result<()> {
    /// `WRITE_DAC`: the only access needed to replace the list.
    const WRITE_DAC: TOKEN_ACCESS_MASK = TOKEN_ACCESS_MASK(0x0004_0000);

    let rule: Vec<u16> = "D:P(A;;GA;;;SY)".encode_utf16().chain([0]).collect();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: `rule` is a terminated wide string alive during the call; `descriptor` receives
    // a new allocation.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(rule.as_ptr()),
            SDDL_REVISION_1,
            &raw mut descriptor,
            None,
        )
    }
    .map_err(hresult_error)?;
    let _memory = LocalMemory(descriptor.0);
    let mut present = windows::core::BOOL::default();
    let mut defaulted = windows::core::BOOL::default();
    let mut list: *mut ACL = std::ptr::null_mut();
    // SAFETY: `descriptor` is allocated until `_memory` drops; `list` receives a pointer into it.
    unsafe {
        GetSecurityDescriptorDacl(
            descriptor,
            &raw mut present,
            &raw mut list,
            &raw mut defaulted,
        )
    }
    .map_err(hresult_error)?;

    // SAFETY: the call only returns the pseudo handle of the current process, always valid.
    let current = unsafe { GetCurrentProcess() };
    let token;
    let target = match part {
        Restricted::Process => current,
        Restricted::Token => {
            let mut raw = HANDLE::default();
            // SAFETY: the pseudo handle is always valid; `raw` outlives the call.
            unsafe { OpenProcessToken(current, WRITE_DAC, &raw mut raw) }.map_err(hresult_error)?;
            // SAFETY: `raw` was just opened, is valid and has no other owner.
            token = unsafe { OwnedHandle::from_raw_handle(raw.0) };
            HANDLE(token.as_raw_handle())
        }
    };
    // SAFETY: `target` stays open during the call; `list` points into `descriptor`, still
    // allocated, and the call copies it.
    let status = unsafe {
        SetSecurityInfo(
            target,
            SE_KERNEL_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(list.cast_const()),
            None,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(status.0 as i32));
    }
    Ok(())
}
