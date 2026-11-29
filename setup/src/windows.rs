//! What only Windows gives, and only through its C interface.
#![allow(unsafe_code, reason = "the functions of Windows have no safe form")]

/// Lets this process load libraries from the directory of the system only. Without it, a library
/// beside the program, for example in the download directory, would come first.
#[cfg(windows)]
pub fn load_from_system_only() {
    use windows_sys::Win32::System::LibraryLoader::{
        LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories,
    };
    // SAFETY: it takes a flag and no pointer. Windows 8 and later have it.
    unsafe {
        SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32);
    }
}

#[cfg(not(windows))]
pub fn load_from_system_only() {}

/// The work area of a screen of Windows: without the taskbar.
#[cfg(windows)]
#[must_use]
pub fn work_area(monitor: isize) -> Option<crate::fit::Area> {
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITORINFO};
    let mut info = MONITORINFO {
        cbSize: u32::try_from(size_of::<MONITORINFO>()).unwrap_or(0),
        ..MONITORINFO::default()
    };
    // SAFETY: the value lives longer than the call, and has its size. An unknown monitor gives 0.
    let known = unsafe { GetMonitorInfoW(monitor as *mut _, &raw mut info) };
    if known == 0 {
        return None;
    }
    let work = info.rcWork;
    let length = |from: i32, to: i32| u32::try_from(to.saturating_sub(from)).ok();
    Some(crate::fit::Area {
        x: work.left,
        y: work.top,
        width: length(work.left, work.right)?,
        height: length(work.top, work.bottom)?,
    })
}

/// Returns `true` while the user holds a button of the mouse. Windows swaps the buttons for some users:
/// either counts.
#[cfg(windows)]
#[must_use]
pub fn is_mouse_held() -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON,
    };
    // SAFETY: it takes a number and no pointer. The sign is "now down".
    unsafe { GetAsyncKeyState(VK_LBUTTON.into()) < 0 || GetAsyncKeyState(VK_RBUTTON.into()) < 0 }
}

#[cfg(not(windows))]
#[must_use]
pub fn is_mouse_held() -> bool {
    false
}

/// How the rights of this process came. Windows numbers the kinds.
const ELEVATION_FULL: i32 = 2;

/// Returns `true` when a start with these rights is refused: the process has the rights of an
/// administrator, and the same user also has a token without them. So it was started "as
/// administrator", and can be started without. An account that always has these rights, because UAC is
/// off or it is the built-in administrator, has the default kind and no other way: it works as usual.
/// An unknown kind is not a reason to refuse.
#[must_use]
pub fn is_refused(elevation: Option<i32>) -> bool {
    elevation == Some(ELEVATION_FULL)
}

/// Returns `true` when this process was started "as administrator", see [`is_refused`].
#[must_use]
pub fn is_start_refused() -> bool {
    is_refused(elevation())
}

#[cfg(windows)]
fn elevation() -> Option<i32> {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{
        GetTokenInformation, TOKEN_ELEVATION_TYPE, TOKEN_QUERY, TokenElevationType,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    let mut token: HANDLE = std::ptr::null_mut();
    let mut kind: TOKEN_ELEVATION_TYPE = 0;
    let mut length = 0;
    // SAFETY: the handle and the two values live longer than the calls, and the size is the one of
    // the value.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) == 0 {
            return None;
        }
        let read = GetTokenInformation(
            token,
            TokenElevationType,
            (&raw mut kind).cast(),
            u32::try_from(size_of::<TOKEN_ELEVATION_TYPE>()).unwrap_or(0),
            &raw mut length,
        );
        CloseHandle(token);
        (read != 0).then_some(kind)
    }
}

#[cfg(not(windows))]
fn elevation() -> Option<i32> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_start_as_administrator_is_refused() {
        // TokenElevationTypeDefault: UAC is off, the built-in administrator, or a usual account
        // without a second token.
        assert!(!is_refused(Some(1)));
        // TokenElevationTypeFull: "as administrator".
        assert!(is_refused(Some(2)));
        // TokenElevationTypeLimited: the usual start of an administrator.
        assert!(!is_refused(Some(3)));
        assert!(!is_refused(Some(0)) && !is_refused(None));
    }

    #[cfg(windows)]
    #[test]
    fn the_numbers_are_those_of_windows() {
        use windows_sys::Win32::Security::{
            TokenElevationTypeDefault, TokenElevationTypeFull, TokenElevationTypeLimited,
        };
        assert_eq!(TokenElevationTypeFull, ELEVATION_FULL);
        assert!(!is_refused(Some(TokenElevationTypeDefault)));
        assert!(!is_refused(Some(TokenElevationTypeLimited)));
        // The call works in this process.
        assert!(elevation().is_some());
    }
}
