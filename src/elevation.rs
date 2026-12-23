#[cfg(windows)]
use std::ffi::OsStr;
#[cfg(windows)]
use std::os::windows::ffi::OsStrExt;
#[cfg(windows)]
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
#[cfg(windows)]
use windows_sys::Win32::Security::{
    GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
};
#[cfg(windows)]
use windows_sys::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, GetExitCodeProcess, INFINITE, OpenProcessToken,
    WaitForSingleObject,
};
#[cfg(windows)]
use windows_sys::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
#[cfg(windows)]
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// Matches `AppMutex=DankToolAppMutex,Global\DankToolAppMutex` in `installer/dank-tool.iss`.
#[cfg_attr(not(windows), allow(dead_code))]
pub const APP_MUTEX_NAME: &str = "DankToolAppMutex";
pub const ERROR_CANCELLED: u32 = 1223;

pub struct SingleInstanceMutex {
    #[cfg(windows)]
    handle: HANDLE,
}

impl SingleInstanceMutex {
    #[cfg(windows)]
    pub fn acquire() -> Result<Self, ()> {
        let name: Vec<u16> = OsStr::new(APP_MUTEX_NAME)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: `name` is a NUL-terminated UTF-16 buffer valid for the duration of the call.
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        // SAFETY: `GetLastError` reads the calling thread's last-error value set by `CreateMutexW`.
        let err = unsafe { GetLastError() };
        if handle.is_null() {
            // Either an elevated instance holds the mutex (ERROR_ACCESS_DENIED) or creation failed.
            return Err(());
        }
        if err == ERROR_ALREADY_EXISTS {
            // SAFETY: `handle` is a valid non-null kernel handle we own from `CreateMutexW`.
            unsafe { CloseHandle(handle) };
            return Err(());
        }
        Ok(Self { handle })
    }

    #[cfg(not(windows))]
    pub fn acquire() -> Result<Self, ()> {
        Ok(Self {})
    }
}

impl Drop for SingleInstanceMutex {
    fn drop(&mut self) {
        #[cfg(windows)]
        if !self.handle.is_null() {
            // SAFETY: `self.handle` is owned exclusively by this guard and closed exactly once.
            unsafe { CloseHandle(self.handle) };
        }
    }
}

#[cfg(windows)]
pub fn is_elevated() -> bool {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: `token` receives the opened process token handle on non-zero return.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return false;
    }
    let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut ret_len = 0u32;
    // SAFETY: `token` is valid, and the buffer size matches `TOKEN_ELEVATION`.
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast(),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        )
    };
    // SAFETY: `token` was opened by `OpenProcessToken` above and is closed once here.
    unsafe { CloseHandle(token) };
    ok != 0 && elevation.TokenIsElevated != 0
}

#[cfg(not(windows))]
pub fn is_elevated() -> bool {
    false
}

/// Relaunches `exe` with UAC `"runas"` verb and waits for its exit code.
#[cfg(windows)]
pub fn run_elevated_and_wait(exe: &std::path::Path, args: &str) -> Result<u32, u32> {
    let verb: Vec<u16> = OsStr::new("runas").encode_wide().chain(Some(0)).collect();
    let file: Vec<u16> = exe.as_os_str().encode_wide().chain(Some(0)).collect();
    let params: Vec<u16> = OsStr::new(args).encode_wide().chain(Some(0)).collect();

    // SAFETY: `SHELLEXECUTEINFOW` is a plain Win32 POD struct where all-zeroes is valid.
    let mut sei: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    sei.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    sei.fMask = SEE_MASK_NOCLOSEPROCESS;
    sei.lpVerb = verb.as_ptr();
    sei.lpFile = file.as_ptr();
    sei.lpParameters = params.as_ptr();
    sei.nShow = SW_SHOWNORMAL;

    // SAFETY: All pointers in `sei` refer to NUL-terminated UTF-16 buffers that outlive this call.
    if unsafe { ShellExecuteExW(&mut sei) } == 0 {
        // SAFETY: `GetLastError` reads the error set by the failing `ShellExecuteExW` call.
        return Err(unsafe { GetLastError() });
    }
    let mut exit_code = 0u32;
    if !sei.hProcess.is_null() {
        // SAFETY: `sei.hProcess` is a valid process handle granted by `SEE_MASK_NOCLOSEPROCESS`.
        unsafe {
            WaitForSingleObject(sei.hProcess, INFINITE);
            GetExitCodeProcess(sei.hProcess, &mut exit_code);
            CloseHandle(sei.hProcess);
        }
    }
    Ok(exit_code)
}

#[cfg(not(windows))]
pub fn run_elevated_and_wait(_exe: &std::path::Path, _args: &str) -> Result<u32, u32> {
    Err(1)
}
