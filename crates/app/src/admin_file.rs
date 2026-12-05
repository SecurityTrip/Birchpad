//! Windows-only, user-approved opening of a protected file in a separate editor process.

use std::{
    ffi::{OsStr, OsString},
    fs::OpenOptions,
    io,
    os::windows::{ffi::OsStrExt as _, fs::OpenOptionsExt as _},
    path::{Component, Path, PathBuf, Prefix},
};

use windows_sys::Win32::{
    Foundation::{ERROR_ACCESS_DENIED, ERROR_CANCELLED, ERROR_ELEVATION_REQUIRED},
    Storage::FileSystem::{FILE_WRITE_DATA, GetDriveTypeW},
    System::{
        Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize},
        WindowsProgramming::DRIVE_FIXED,
    },
    UI::{
        Shell::{
            IsUserAnAdmin, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW,
            ShellExecuteExW,
        },
        WindowsAndMessaging::SW_SHOWNORMAL,
    },
};

const FLAG: &str = "--birchpad-admin-file";

/// Only an exact, private launch with one absolute file path enters the isolated editor.
pub fn startup_path(args: &[OsString]) -> Option<PathBuf> {
    let [flag, path] = args else { return None };
    let path = Path::new(path);
    (flag == FLAG && drive_letter(path).is_some()).then(|| path.to_owned())
}

fn drive_letter(path: &Path) -> Option<u8> {
    match path.components().next() {
        Some(Component::Prefix(prefix)) if path.is_absolute() => match prefix.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => Some(letter),
            _ => None,
        },
        _ => None,
    }
}

/// A sharing violation, a read-only attribute or a missing file is not an elevation request.
pub fn is_elevation_error(error: &io::Error) -> bool {
    error.raw_os_error().is_some_and(|code| {
        code == ERROR_ACCESS_DENIED as i32 || code == ERROR_ELEVATION_REQUIRED as i32
    })
}

pub(crate) fn is_admin() -> bool {
    // SAFETY: this reads the current process's token and takes no inputs.
    #[allow(unsafe_code)]
    let administrator = unsafe { IsUserAnAdmin() };
    administrator != 0
}

pub(crate) fn canonical_local(path: &Path) -> Option<PathBuf> {
    // Never inspect UNC paths or mapped drives; don't reinterpret a local symlink to a share.
    if !local_fixed_drive(path) {
        return None;
    }
    let path = path.canonicalize().ok()?;
    local_fixed_drive(&path).then_some(path)
}

pub(crate) fn elevated_target(path: &Path) -> Option<PathBuf> {
    if !is_admin() {
        return None;
    }
    let path = canonical_local(path)?;
    path.is_file().then_some(path)
}

pub fn needs_elevation(path: &Path) -> Option<PathBuf> {
    if is_admin() {
        return None;
    }
    let path = canonical_local(path)?;
    let metadata = path.metadata().ok()?;
    if !metadata.is_file() || metadata.permissions().readonly() {
        return None;
    }
    // Ask only for data write access, with no create, truncate, or data write.
    match OpenOptions::new().access_mode(FILE_WRITE_DATA).open(&path) {
        Err(error) if is_elevation_error(&error) => Some(path),
        _ => None,
    }
}

fn local_fixed_drive(path: &Path) -> bool {
    let Some(letter) = drive_letter(path) else {
        return false;
    };
    let root = [u16::from(letter), b':' as u16, b'\\' as u16, 0];
    // SAFETY: root is a terminated UTF-16 drive root and lives through the call.
    #[allow(unsafe_code)]
    let drive_type = unsafe { GetDriveTypeW(root.as_ptr()) };
    drive_type == DRIVE_FIXED
}

fn wide(value: &OsStr) -> io::Result<Vec<u16>> {
    let mut result: Vec<_> = value.encode_wide().collect();
    if result.contains(&0) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "embedded NUL"));
    }
    result.push(0);
    Ok(result)
}

/// Parameters for ShellExecute, not a command for cmd.exe or PowerShell. A Windows filename
/// cannot contain a quote, and an existing regular file cannot end in a directory separator.
pub fn launch_parameters(path: &Path) -> io::Result<Vec<u16>> {
    let units: Vec<_> = path.as_os_str().encode_wide().collect();
    if drive_letter(path).is_none()
        || units.contains(&(b'"' as u16))
        || units.contains(&0)
        || units.last().is_some_and(|unit| matches!(*unit, 47 | 92))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid local file path",
        ));
    }
    let mut quoted: Vec<_> = format!("{FLAG} \"").encode_utf16().collect();
    quoted.extend(units);
    quoted.extend([b'"' as u16, 0]);
    Ok(quoted)
}

/// The caller must have obtained an affirmative answer to the in-app prompt. Windows displays
/// UAC; cancelling it is normal and does not change the original window.
pub fn launch(path: &Path) -> io::Result<()> {
    launch_elevated(&launch_parameters(path)?).map(|_| ())
}

/// Returns false when Windows UAC was declined.
pub(crate) fn launch_elevated(parameters: &[u16]) -> io::Result<bool> {
    if parameters.last() != Some(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "unterminated parameters",
        ));
    }
    let exe = std::env::current_exe()?;
    let directory = exe
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "editor install directory"))?;
    let directory = wide(directory.as_os_str())?;
    let image = wide(exe.as_os_str())?;
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: windows_sys::w!("runas"),
        lpFile: image.as_ptr(),
        lpParameters: parameters.as_ptr(),
        lpDirectory: directory.as_ptr(),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    // SAFETY: COM is initialized on this thread. All strings and the structure remain valid
    // through the synchronous shell call. No process handle was requested.
    #[allow(unsafe_code)]
    let result = unsafe {
        let com = CoInitializeEx(
            std::ptr::null(),
            (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
        );
        let result = if ShellExecuteExW(&mut info) == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(true)
        };
        if com >= 0 {
            CoUninitialize();
        }
        result
    };
    match result {
        Err(error) if error.raw_os_error() == Some(ERROR_CANCELLED as i32) => Ok(false),
        result => result,
    }
}
