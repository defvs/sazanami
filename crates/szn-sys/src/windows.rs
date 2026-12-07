//! The Windows calls: access lists of private files and folders, free disk space, drive types, console modes.
//!
//! Private files and folders get a protected access list (no inherited entries) that gives full access to the user
//! running the process, SYSTEM and the Administrators group, and to no one else: the same users who can read the
//! user's profile folder, whatever folder the file is in.

use std::ffi::{OsStr, OsString, c_void};
use std::fs::File;
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::path::{Path, PathBuf};
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{
    ERROR_SUCCESS, GENERIC_ALL, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetNamedSecurityInfoW,
    SDDL_REVISION_1, SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, ACL_SIZE_INFORMATION, AclSizeInformation, CreateWellKnownSid,
    DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetAclInformation, GetTokenInformation, INHERIT_ONLY_ACE,
    PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser, WELL_KNOWN_SID_TYPE,
    WinBuiltinAdministratorsSid, WinLocalSystemSid,
};
use windows_sys::Win32::Storage::FileSystem::{
    CREATE_ALWAYS, CREATE_NEW, CreateDirectoryW, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_READ_DATA, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, GetDiskFreeSpaceExW, GetDriveTypeW, GetVolumeInformationW, GetVolumePathNameW,
};
use windows_sys::Win32::System::Console::{
    ATTACH_PARENT_PROCESS, AttachConsole, CONSOLE_MODE, ENABLE_ECHO_INPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING,
    GetConsoleMode, ReadConsoleW, SetConsoleMode, WriteConsoleW,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

// winnt.h and winbase.h (not worth two more windows-sys features).
const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
const ACCESS_ALLOWED_CALLBACK_ACE_TYPE: u8 = 9;
const DRIVE_REMOTE: u32 = 4;
const FILE_PERSISTENT_ACLS: u32 = 0x0000_0008;
/// SECURITY_MAX_SID_SIZE bytes, 4-byte aligned as a SID must be.
type SidBuf = [u32; 17];

/// A NUL-terminated UTF-16 path, with the `\\?\` prefix when it is long (Windows' 260-character limit).
fn wide_path(path: &Path) -> io::Result<Vec<u16>> {
    let abs = std::path::absolute(path)?;
    let w: Vec<u16> = abs.as_os_str().encode_wide().collect();
    let verbatim = w.starts_with(&[b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16]);
    let mut out = Vec::with_capacity(w.len() + 9);
    if w.len() >= 240 && !verbatim {
        if w.starts_with(&[b'\\' as u16, b'\\' as u16]) {
            out.extend(r"\\?\UNC".encode_utf16());
            out.extend_from_slice(&w[1..]);
        } else {
            out.extend(r"\\?\".encode_utf16());
            out.extend_from_slice(&w);
        }
    } else {
        out.extend_from_slice(&w);
    }
    out.push(0);
    Ok(out)
}

fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(Some(0)).collect()
}

/// Memory Windows allocated with LocalAlloc.
struct Local(*mut c_void);

impl Drop for Local {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the pointer came from a call that allocates with LocalAlloc, and is freed once.
            unsafe { LocalFree(self.0) };
        }
    }
}

/// The SID of the user running this process, as a TOKEN_USER buffer (8-byte aligned: it holds a pointer).
fn token_user() -> io::Result<Vec<u64>> {
    let mut token: HANDLE = null_mut();
    // SAFETY: GetCurrentProcess returns a pseudo handle; OpenProcessToken writes a handle we then own.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `token` is a valid handle we own and close once (OwnedHandle closes it on drop).
    let token = unsafe { OwnedHandle::from_raw_handle(token as RawHandle) };
    let mut len = 0u32;
    // SAFETY: a size query (null buffer, length 0); it fails with ERROR_INSUFFICIENT_BUFFER and sets `len`.
    unsafe { GetTokenInformation(token.as_raw_handle() as HANDLE, TokenUser, null_mut(), 0, &mut len) };
    if len == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut buf = vec![0u64; (len as usize).div_ceil(8)];
    // SAFETY: `buf` holds at least `len` bytes and is aligned for TOKEN_USER.
    if unsafe {
        GetTokenInformation(token.as_raw_handle() as HANDLE, TokenUser, buf.as_mut_ptr().cast(), len, &mut len)
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(buf)
}

fn user_sid(buf: &[u64]) -> PSID {
    // SAFETY: `buf` was filled by GetTokenInformation(TokenUser), which starts with a TOKEN_USER whose SID pointer
    // points into the same buffer.
    unsafe { (*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid }
}

fn well_known(kind: WELL_KNOWN_SID_TYPE) -> io::Result<SidBuf> {
    let mut sid: SidBuf = [0; 17];
    let mut size = std::mem::size_of::<SidBuf>() as u32;
    // SAFETY: `sid` has `size` bytes, enough for any SID.
    if unsafe { CreateWellKnownSid(kind, null_mut(), sid.as_mut_ptr().cast(), &mut size) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(sid)
}

/// The private access list: full access for SYSTEM, the Administrators and the user, inherited by what a folder
/// holds, and nothing inherited from above (`P`).
fn private_descriptor() -> io::Result<Local> {
    let user = token_user()?;
    let mut text: *mut u16 = null_mut();
    // SAFETY: the SID is valid (from the token); the call allocates the string, which Local frees.
    if unsafe { ConvertSidToStringSidW(user_sid(&user), &mut text) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let text = Local(text.cast());
    // SAFETY: ConvertSidToStringSidW wrote a NUL-terminated UTF-16 string.
    let sid = unsafe {
        let p = text.0.cast::<u16>();
        let n = (0..).take_while(|&i| *p.add(i) != 0).count();
        OsString::from_wide(std::slice::from_raw_parts(p, n))
    };
    let mut sddl = OsString::from("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;");
    sddl.push(&sid);
    sddl.push(")");
    let mut sd: PSECURITY_DESCRIPTOR = null_mut();
    // SAFETY: a NUL-terminated SDDL string; the call allocates the descriptor, which Local frees.
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(wide(&sddl).as_ptr(), SDDL_REVISION_1, &mut sd, null_mut())
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(Local(sd))
}

fn attributes(sd: &Local) -> SECURITY_ATTRIBUTES {
    SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: 0,
    }
}

/// Creates a private file (`new`: fails when it exists; else truncates an existing file, which keeps its access
/// list, as a Unix mode applies only to a file it creates).
pub fn create_private(path: &Path, new: bool) -> io::Result<File> {
    let sd = private_descriptor()?;
    let sa = attributes(&sd);
    let name = wide_path(path)?;
    // SAFETY: a NUL-terminated path, a valid SECURITY_ATTRIBUTES whose descriptor outlives the call.
    let h = unsafe {
        CreateFileW(
            name.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            &sa,
            if new { CREATE_NEW } else { CREATE_ALWAYS },
            FILE_ATTRIBUTE_NORMAL,
            null_mut(),
        )
    };
    if h == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a valid file handle we own from here on.
    Ok(unsafe { File::from_raw_handle(h as RawHandle) })
}

/// Creates `path` and its missing parents as private folders.
pub fn create_dir_all_private(path: &Path) -> io::Result<()> {
    if path.is_dir() {
        return Ok(());
    }
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        create_dir_all_private(parent)?;
    }
    let sd = private_descriptor()?;
    let sa = attributes(&sd);
    let name = wide_path(path)?;
    // SAFETY: a NUL-terminated path, a valid SECURITY_ATTRIBUTES whose descriptor outlives the call.
    if unsafe { CreateDirectoryW(name.as_ptr(), &sa) } == 0 {
        let e = io::Error::last_os_error();
        if path.is_dir() {
            return Ok(());
        }
        return Err(e);
    }
    Ok(())
}

/// Whether the file's access list lets anyone but the user, SYSTEM and the Administrators read it. A file without
/// an access list (FAT and exFAT drives) can be read by everyone.
pub fn readable_by_others(path: &Path) -> io::Result<bool> {
    let name = wide_path(path)?;
    let mut dacl: *mut ACL = null_mut();
    let mut sd: PSECURITY_DESCRIPTOR = null_mut();
    // SAFETY: a NUL-terminated path; the call allocates the descriptor (freed by Local), `dacl` points into it.
    let r = unsafe {
        GetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            &mut dacl,
            null_mut(),
            &mut sd,
        )
    };
    if r != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(r as i32));
    }
    let _sd = Local(sd);
    if dacl.is_null() {
        return Ok(true);
    }
    let mut info = ACL_SIZE_INFORMATION { AceCount: 0, AclBytesInUse: 0, AclBytesFree: 0 };
    // SAFETY: `dacl` is valid while `_sd` lives; `info` has the size given.
    if unsafe {
        GetAclInformation(
            dacl,
            (&mut info as *mut ACL_SIZE_INFORMATION).cast(),
            std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let user = token_user()?;
    let mut system = well_known(WinLocalSystemSid)?;
    let mut admins = well_known(WinBuiltinAdministratorsSid)?;
    let allowed: [PSID; 3] = [user_sid(&user), system.as_mut_ptr().cast(), admins.as_mut_ptr().cast()];
    for i in 0..info.AceCount {
        let mut ace: *mut c_void = null_mut();
        // SAFETY: `i` is below the ACE count of a valid ACL.
        if unsafe { GetAce(dacl, i, &mut ace) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: every ACE starts with an ACE_HEADER.
        let header = unsafe { &*ace.cast::<ACE_HEADER>() };
        if header.AceFlags as u32 & INHERIT_ONLY_ACE != 0
            || !matches!(header.AceType, ACCESS_ALLOWED_ACE_TYPE | ACCESS_ALLOWED_CALLBACK_ACE_TYPE)
        {
            continue;
        }
        // SAFETY: both ACE types start with the ACCESS_ALLOWED_ACE layout; the SID starts at `SidStart`.
        let (mask, sid) = unsafe {
            let a = ace.cast::<ACCESS_ALLOWED_ACE>();
            ((*a).Mask, std::ptr::addr_of_mut!((*a).SidStart).cast::<c_void>())
        };
        if mask & (FILE_READ_DATA | GENERIC_READ | GENERIC_ALL) == 0 {
            continue;
        }
        // SAFETY: both SIDs are valid.
        if !allowed.iter().any(|&a| unsafe { EqualSid(sid, a) } != 0) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Free bytes the user may use on the volume holding `path`.
pub fn free_space(path: &Path) -> io::Result<u64> {
    let name = wide_path(path)?;
    let mut free = 0u64;
    // SAFETY: a NUL-terminated path; the two other outputs may be null.
    if unsafe { GetDiskFreeSpaceExW(name.as_ptr(), &mut free, null_mut(), null_mut()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(free)
}

/// The root of the volume holding `path` (`C:\`, `\\server\share\`, a folder a drive is mounted on), NUL-terminated.
fn volume_root(path: &Path) -> io::Result<Vec<u16>> {
    let name = wide_path(path)?;
    let mut root = vec![0u16; name.len() + 1];
    // SAFETY: `root` has room for the whole path, the longest a volume path can be.
    if unsafe { GetVolumePathNameW(name.as_ptr(), root.as_mut_ptr(), root.len() as u32) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let n = root.iter().position(|&c| c == 0).unwrap_or(root.len() - 1);
    root.truncate(n + 1);
    root[n] = 0;
    Ok(root)
}

/// The volume holding `path` when it is a network drive (a mapped drive letter or a `\\server\share` path).
pub fn network_drive(path: &Path) -> Option<String> {
    let root = volume_root(path).ok()?;
    // SAFETY: a NUL-terminated volume path.
    if unsafe { GetDriveTypeW(root.as_ptr()) } != DRIVE_REMOTE {
        return None;
    }
    let shown = PathBuf::from(OsString::from_wide(&root[..root.len() - 1]));
    Some(format!("a network drive, {}", shown.display()))
}

/// Whether the volume holding `path` keeps access lists (NTFS and ReFS do; FAT and exFAT do not).
pub fn persistent_acls(path: &Path) -> io::Result<bool> {
    let root = volume_root(path)?;
    let mut flags = 0u32;
    // SAFETY: a NUL-terminated volume path; the outputs not wanted are null, with zero sizes for the buffers.
    if unsafe { GetVolumeInformationW(root.as_ptr(), null_mut(), 0, null_mut(), null_mut(), &mut flags, null_mut(), 0) }
        == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(flags & FILE_PERSISTENT_ACLS != 0)
}

/// Turns the console's echo of typed characters off or on; gives the previous mode.
pub fn set_echo(console_in: &File, on: bool) -> io::Result<CONSOLE_MODE> {
    let h = console_in.as_raw_handle() as HANDLE;
    let mut mode: CONSOLE_MODE = 0;
    // SAFETY: a console input handle we hold open.
    if unsafe { GetConsoleMode(h, &mut mode) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let new = if on { mode | ENABLE_ECHO_INPUT } else { mode & !ENABLE_ECHO_INPUT };
    // SAFETY: as above.
    if unsafe { SetConsoleMode(h, new) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(mode)
}

/// Reads a line typed at the console (UTF-16 from the console, so any characters, whatever the code page).
pub fn read_console_line(console_in: &File) -> io::Result<String> {
    let h = console_in.as_raw_handle() as HANDLE;
    let mut line: Vec<u16> = Vec::new();
    let mut buf = [0u16; 256];
    loop {
        let mut n = 0u32;
        // SAFETY: `buf` has room for the characters asked for.
        if unsafe { ReadConsoleW(h, buf.as_mut_ptr().cast(), buf.len() as u32, &mut n, std::ptr::null()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if n == 0 {
            break;
        }
        line.extend_from_slice(&buf[..n as usize]);
        if line.last() == Some(&(b'\n' as u16)) {
            break;
        }
    }
    let text = String::from_utf16(&line).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "not Unicode"))?;
    Ok(text.trim_end_matches(['\n', '\r']).to_owned())
}

/// Writes text to the console (as UTF-16, so any characters, whatever the code page).
pub fn write_console(console_out: &File, text: &str) -> io::Result<()> {
    let h = console_out.as_raw_handle() as HANDLE;
    let w: Vec<u16> = text.encode_utf16().collect();
    let mut done = 0usize;
    while done < w.len() {
        let mut n = 0u32;
        let rest = &w[done..];
        // SAFETY: `rest` holds the characters given.
        if unsafe { WriteConsoleW(h, rest.as_ptr(), rest.len() as u32, &mut n, std::ptr::null()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if n == 0 {
            return Err(io::Error::from(io::ErrorKind::WriteZero));
        }
        done += n as usize;
    }
    Ok(())
}

/// Turns on ANSI escape sequences on a console output handle; false when it is not a console or cannot.
pub fn enable_ansi(out: &impl AsRawHandle) -> bool {
    let h = out.as_raw_handle() as HANDLE;
    let mut mode: CONSOLE_MODE = 0;
    // SAFETY: a handle of this process's standard output or error; a non-console handle makes the calls fail.
    unsafe {
        GetConsoleMode(h, &mut mode) != 0
            && (mode & ENABLE_VIRTUAL_TERMINAL_PROCESSING != 0
                || SetConsoleMode(h, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING) != 0)
    }
}

/// Attaches to the console of the process that started this one, when it has one.
pub fn attach_parent_console() {
    // SAFETY: no pointers; the call fails harmlessly without a parent console or with a console already attached.
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_paths_get_the_prefix() {
        let w = |p: &str| String::from_utf16(&wide_path(Path::new(p)).unwrap()).unwrap();
        assert_eq!(w(r"C:\a\b"), "C:\\a\\b\0");
        assert_eq!(w("C:/a/b"), "C:\\a\\b\0");
        let long = format!(r"C:\{}", "x".repeat(300));
        assert_eq!(w(&long), format!(r"\\?\{long}") + "\0");
        let unc = format!(r"\\server\share\{}", "y".repeat(300));
        assert_eq!(w(&unc), format!(r"\\?\UNC\server\share\{}", "y".repeat(300)) + "\0");
    }
}
