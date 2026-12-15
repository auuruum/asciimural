use std::fs::{self, File, OpenOptions};
use std::mem::{MaybeUninit, size_of};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr::null_mut;

use interprocess::local_socket::{GenericNamespaced, ToNsName};
use interprocess::os::windows::{
    local_socket::ListenerOptionsExt, named_pipe::local_socket::tokio::Stream as PipeStream,
    security_descriptor::SecurityDescriptor,
};
use sha2::{Digest, Sha256};
use widestring::{U16CStr, U16CString};
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_PIPE_BUSY, INVALID_HANDLE_VALUE, LocalFree,
};
use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, GetSecurityInfo, SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, OWNER_SECURITY_INFORMATION, PSID, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, OPEN_EXISTING, SECURITY_IDENTIFICATION,
    SECURITY_SQOS_PRESENT,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use super::*;

pub(super) fn default_directory() -> io::Result<PathBuf> {
    directories::ProjectDirs::from("", "", "asciimural")
        .map(|dirs| dirs.data_local_dir().join("ipc"))
        .ok_or_else(|| io::Error::other("can't find the user data directory"))
}

pub(super) fn portable_runtime_base() -> io::Result<PathBuf> {
    directories::BaseDirs::new()
        .map(|dirs| dirs.data_local_dir().join("asciimural"))
        .ok_or_else(|| io::Error::other("can't find the user runtime directory"))
}

pub(super) fn portable_directory(base: &Path, name: &str) -> PathBuf {
    base.with_file_name(name)
}

pub(super) fn open_lock_file(dir: &Path, name: &str) -> io::Result<File> {
    fs::create_dir_all(dir)?;
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join(name))
}

fn sid_string(sid: PSID) -> io::Result<String> {
    if sid.is_null() {
        return Err(denied("the IPC pipe has no owner SID"));
    }
    let mut text = null_mut();
    // SAFETY: the caller keeps the Windows buffer containing the SID alive.
    unsafe {
        if ConvertSidToStringSidW(sid, &mut text) == 0 {
            return Err(io::Error::last_os_error());
        }
        let result = U16CStr::from_ptr_str(text).to_string_lossy();
        LocalFree(text.cast());
        Ok(result)
    }
}

fn user_sid() -> io::Result<String> {
    // SAFETY: output pointers are writable and the token is owned from a
    // successful OpenProcessToken. The buffer is aligned for TOKEN_USER and
    // GetTokenInformation writes at most `bytes` including SID storage.
    unsafe {
        let mut token = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let token = OwnedHandle::from_raw_handle(token);
        let mut bytes = 0;
        GetTokenInformation(token.as_raw_handle(), TokenUser, null_mut(), 0, &mut bytes);
        if (bytes as usize) < size_of::<TOKEN_USER>() {
            return Err(io::Error::last_os_error());
        }
        let mut data = vec![
            MaybeUninit::<TOKEN_USER>::uninit();
            (bytes as usize).div_ceil(size_of::<TOKEN_USER>())
        ];
        if GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            data.as_mut_ptr().cast(),
            bytes,
            &mut bytes,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        sid_string((*data[0].as_ptr()).User.Sid)
    }
}

fn pipe_name(endpoint: &Endpoint, sid: &str) -> String {
    let mut hash = Sha256::new();
    for unit in endpoint.directory.as_os_str().encode_wide() {
        hash.update(unit.to_le_bytes());
    }
    format!("asciimural-{sid}-{:x}", hash.finalize())
}

pub(super) async fn bind(endpoint: &Endpoint) -> io::Result<Listener> {
    let sid = user_sid()?;
    let name = pipe_name(endpoint, &sid);
    // Explicit, protected DACL: only this user. interprocess creates the
    // pipe with FIRST_PIPE_INSTANCE and rejects remote clients by default.
    let sddl = U16CString::from_str(format!("O:{sid}D:P(A;;GA;;;{sid})")).expect("SID is ASCII");
    let inner = ListenerOptions::new()
        .name(name.to_ns_name::<GenericNamespaced>()?)
        .security_descriptor(SecurityDescriptor::deserialize(&sddl)?)
        .create_tokio()
        .map_err(|e| {
            if e.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) {
                occupied()
            } else {
                e
            }
        })?;
    Ok(Listener { inner })
}

pub(super) async fn connect(endpoint: &Endpoint) -> io::Result<LocalStream> {
    let sid = user_sid()?;
    let name = pipe_name(endpoint, &sid);
    let path = U16CString::from_str(format!(r"\\.\pipe\{name}")).expect("pipe name is ASCII");
    // The listener creates a replacement instance after each accept. Allow
    // a short handover between instances without hiding a sustained busy pipe.
    let mut remaining = 4;
    let handle = loop {
        match open_pipe(&path) {
            Ok(handle) => break handle,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && remaining > 0 => {
                remaining -= 1;
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(e) => return Err(e),
        }
    };
    if pipe_owner(&handle)? != sid {
        return Err(denied("the IPC pipe is not owned by this user"));
    }
    PipeStream::try_from(handle)
        .map(Into::into)
        .map_err(|e| io::Error::other(format!("can't wrap the named pipe: {e:?}")))
}

fn open_pipe(path: &U16CStr) -> io::Result<OwnedHandle> {
    // Open with identification-only SQOS (interprocess's connector doesn't
    // expose SQOS), so a squatted server cannot impersonate the caller.
    // SAFETY: the path is terminated, and the handle is owned on success.
    unsafe {
        let handle = CreateFileW(
            path.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            0,
            null_mut(),
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
            null_mut(),
        );
        if handle == INVALID_HANDLE_VALUE {
            let e = io::Error::last_os_error();
            return Err(if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) {
                io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "the asciimural daemon pipe is busy",
                )
            } else {
                e
            });
        }
        Ok(OwnedHandle::from_raw_handle(handle))
    }
}

fn pipe_owner(handle: &OwnedHandle) -> io::Result<String> {
    let mut sid = null_mut();
    let mut descriptor = null_mut();
    // SAFETY: the handle is borrowed and the returned SID is valid until
    // the containing descriptor is freed with LocalFree.
    unsafe {
        let result = GetSecurityInfo(
            handle.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut sid,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut descriptor,
        );
        if result != 0 {
            return Err(io::Error::from_raw_os_error(result as i32));
        }
        let owner = sid_string(sid);
        LocalFree(descriptor.cast());
        owner
    }
}

pub(super) fn authorize(_: &LocalStream) -> io::Result<()> {
    // Windows enforces the DACL and local-only mode when the client opens it.
    Ok(())
}
