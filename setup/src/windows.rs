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

/// Returns `true` when the user started this program "as administrator". An account that always has
/// these rights, without a question, is not meant: it has no other way.
#[cfg(windows)]
#[must_use]
pub fn is_elevated() -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{
        GetTokenInformation, TOKEN_ELEVATION_TYPE, TOKEN_QUERY, TokenElevationType,
        TokenElevationTypeFull,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    let mut token: HANDLE = std::ptr::null_mut();
    let mut kind: TOKEN_ELEVATION_TYPE = 0;
    let mut length = 0;
    // SAFETY: the handle and the two values live longer than the calls, and the size is the one of
    // the value.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) == 0 {
            return false;
        }
        let read = GetTokenInformation(
            token,
            TokenElevationType,
            (&raw mut kind).cast(),
            u32::try_from(size_of::<TOKEN_ELEVATION_TYPE>()).unwrap_or(0),
            &raw mut length,
        );
        CloseHandle(token);
        read != 0 && kind == TokenElevationTypeFull
    }
}

#[cfg(not(windows))]
#[must_use]
pub fn is_elevated() -> bool {
    false
}
