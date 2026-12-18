//! Windows API calls shared by the endpoint and process modules.
#![allow(unsafe_code)]

use std::ffi::c_void;
use std::io;
use std::ptr;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SDDL_REVISION_1, SE_KERNEL_OBJECT,
};
use windows_sys::Win32::Security::{
    EqualSid, GetTokenInformation, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
    SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::System::Pipes::GetNamedPipeClientProcessId;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// The size of `T` as the `u32` the API wants. Every structure passed is
/// far smaller than 4 GiB.
#[allow(clippy::cast_possible_truncation)]
pub(crate) const fn size_u32<T>() -> u32 {
    size_of::<T>() as u32
}

/// A handle closed on drop.
pub(crate) struct Owned(pub(crate) HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: the handle was opened by this crate, is valid, and is
        // closed only here.
        unsafe { CloseHandle(self.0) };
    }
}

// SAFETY: a kernel handle may be used and closed from any thread.
unsafe impl Send for Owned {}
// SAFETY: as above; the calls made through a shared handle are thread-safe.
unsafe impl Sync for Owned {}

/// Memory the system allocated with `LocalAlloc`, freed on drop.
struct Local(*mut c_void);

impl Drop for Local {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the pointer came from an API that says to free it
            // with LocalFree, and is freed only here.
            unsafe { LocalFree(self.0) };
        }
    }
}

/// The current user's security identifier, in its token's buffer.
struct UserSid {
    /// Holds the `TOKEN_USER` the SID points into.
    buffer: Vec<u64>,
}

impl UserSid {
    fn current() -> io::Result<Self> {
        let mut token: HANDLE = ptr::null_mut();
        // SAFETY: the pseudo handle of this process needs no closing, and
        // `token` receives a handle that `Owned` closes.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let token = Owned(token);
        let mut needed = 0u32;
        // SAFETY: a null buffer of length zero asks only for the size.
        unsafe { GetTokenInformation(token.0, TokenUser, ptr::null_mut(), 0, &raw mut needed) };
        let mut buffer = vec![0u64; (needed as usize).div_ceil(8)];
        // SAFETY: the buffer is at least `needed` bytes and 8-aligned, as
        // TOKEN_USER requires.
        let ok = unsafe {
            GetTokenInformation(
                token.0,
                TokenUser,
                buffer.as_mut_ptr().cast(),
                needed,
                &raw mut needed,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { buffer })
    }

    fn sid(&self) -> PSID {
        // SAFETY: the buffer holds the TOKEN_USER the system wrote.
        unsafe { (*self.buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid }
    }

    fn string(&self) -> io::Result<String> {
        let mut text: *mut u16 = ptr::null_mut();
        // SAFETY: the SID is valid; `text` receives a LocalAlloc string.
        if unsafe { ConvertSidToStringSidW(self.sid(), &raw mut text) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let _free = Local(text.cast());
        // SAFETY: the string is zero-terminated.
        let mut len = 0;
        while unsafe { *text.add(len) } != 0 {
            len += 1;
        }
        // SAFETY: `len` units are initialized.
        let units = unsafe { std::slice::from_raw_parts(text, len) };
        Ok(String::from_utf16_lossy(units))
    }
}

/// Security attributes that make the current user the owner and give that
/// user, and nobody else, every right.
pub(crate) struct OwnerOnly {
    _descriptor: Local,
    attributes: Box<SECURITY_ATTRIBUTES>,
}

// SAFETY: the descriptor is never written after it is made, and the system
// only reads it.
unsafe impl Send for OwnerOnly {}
// SAFETY: as above.
unsafe impl Sync for OwnerOnly {}

impl OwnerOnly {
    pub(crate) fn new() -> io::Result<Self> {
        let sid = UserSid::current()?.string()?;
        // Owner: the user. Access list, protected from inheritance: the
        // user gets every right.
        let sddl: Vec<u16> = format!("O:{sid}D:P(A;;GA;;;{sid})")
            .encode_utf16()
            .chain([0])
            .collect();
        let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
        // SAFETY: `sddl` is zero-terminated; `descriptor` receives memory
        // that `Local` frees.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &raw mut descriptor,
                ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let descriptor = Local(descriptor);
        let attributes = Box::new(SECURITY_ATTRIBUTES {
            nLength: size_u32::<SECURITY_ATTRIBUTES>(),
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: 0,
        });
        Ok(Self {
            _descriptor: descriptor,
            attributes,
        })
    }

    pub(crate) fn as_ptr(&self) -> *mut c_void {
        ptr::from_ref::<SECURITY_ATTRIBUTES>(&self.attributes)
            .cast_mut()
            .cast()
    }
}

/// The process id of the client at the other end of a server pipe.
pub(crate) fn pipe_client_pid(pipe: HANDLE) -> Option<u32> {
    let mut pid = 0u32;
    // SAFETY: `pipe` is a live server pipe handle the caller owns.
    (unsafe { GetNamedPipeClientProcessId(pipe, &raw mut pid) } != 0).then_some(pid)
}

/// Whether the object behind `handle` is owned by the current user. A pipe
/// another user made first under the same name is not.
pub(crate) fn owned_by_current_user(handle: HANDLE) -> io::Result<bool> {
    let user = UserSid::current()?;
    let mut owner: PSID = ptr::null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
    // SAFETY: `handle` is live; `owner` points into `descriptor`, which
    // `Local` frees after the comparison.
    let status = unsafe {
        GetSecurityInfo(
            handle,
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &raw mut owner,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            &raw mut descriptor,
        )
    };
    let _free = Local(descriptor);
    if status != 0 {
        return Err(io::Error::from_raw_os_error(
            i32::try_from(status).unwrap_or(i32::MAX),
        ));
    }
    // SAFETY: both SIDs are valid for the duration of the call.
    Ok(unsafe { EqualSid(owner, user.sid()) } != 0)
}

/// The file index of an open file, which names it on its volume.
pub(crate) fn file_index(file: &std::fs::File) -> io::Result<u64> {
    use std::os::windows::io::AsRawHandle as _;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the file's handle is live and the structure is writable.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &raw mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow))
}

/// The environment a new logon of this user gets: the system's and the
/// user's variables from the registry, and none of this process's.
pub(crate) fn login_environment() -> io::Result<Vec<(std::ffi::OsString, std::ffi::OsString)>> {
    use std::os::windows::ffi::OsStringExt as _;
    use windows_sys::Win32::System::Environment::{
        CreateEnvironmentBlock, DestroyEnvironmentBlock,
    };
    let mut token: HANDLE = ptr::null_mut();
    // SAFETY: as in `UserSid::current`.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let token = Owned(token);
    let mut block: *mut c_void = ptr::null_mut();
    // SAFETY: the token is live; `block` receives memory that
    // DestroyEnvironmentBlock frees below.
    if unsafe { CreateEnvironmentBlock(&raw mut block, token.0, 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut vars = Vec::new();
    let mut at = block.cast::<u16>().cast_const();
    loop {
        let mut len = 0;
        // SAFETY: the block is a run of zero-terminated strings ended by an
        // empty one, so every read up to that end is inside it.
        while unsafe { *at.add(len) } != 0 {
            len += 1;
        }
        if len == 0 {
            break;
        }
        // SAFETY: `len` units are initialized.
        let entry = unsafe { std::slice::from_raw_parts(at, len) };
        // A name may start with `=`, as the per-drive folders do.
        if let Some(eq) = entry.iter().skip(1).position(|&u| u == u16::from(b'=')) {
            let eq = eq + 1;
            vars.push((
                std::ffi::OsString::from_wide(&entry[..eq]),
                std::ffi::OsString::from_wide(&entry[eq + 1..]),
            ));
        }
        // SAFETY: the terminator of this entry is inside the block.
        at = unsafe { at.add(len + 1) };
    }
    // SAFETY: the block came from CreateEnvironmentBlock and is freed once.
    unsafe { DestroyEnvironmentBlock(block) };
    Ok(vars)
}
