//! Windows desktop behind Explorer's icons.

mod layout;

mod native;
#[cfg(windows)]
pub(crate) use native::diagnose_desktop;
#[cfg(windows)]
pub use native::run;

#[cfg(windows)]
pub(crate) fn reserve() -> Result<std::os::windows::io::OwnedHandle, crate::Error> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, SetLastError};
    use windows_sys::Win32::System::Threading::CreateMutexW;

    // Explorer's desktop is session-local (including fast user switching).
    // No thread takes the mutex: its kernel object lifetime is the reservation.
    let name: Vec<_> = r"Local\asciimural-wallpaper-owner"
        .encode_utf16()
        .chain([0])
        .collect();
    // SAFETY: name is NUL terminated. Null attributes make this handle
    // non-inheritable with the token's default DACL.
    let (handle, error) = unsafe {
        SetLastError(0);
        let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        (handle, GetLastError())
    };
    if handle.is_null() {
        let error = std::io::Error::from_raw_os_error(error as i32);
        return Err(crate::Error::Failed(format!(
            "can't reserve this desktop: {error}. Check whether another asciimural copy is running with different permissions."
        )));
    }
    // SAFETY: CreateMutexW returned an owned, non-null handle.
    let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
    if error == ERROR_ALREADY_EXISTS {
        return Err(crate::Error::DesktopOwned);
    }
    Ok(handle)
}
