//! Avoid a second renderer when the user opens a shortcut again.
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    ptr::null,
};
use windows_sys::Win32::{
    Foundation::*,
    System::Threading::{CreateEventW, SetEvent, WaitForSingleObject},
    UI::WindowsAndMessaging::*,
};

pub struct Instance {
    name: Vec<u16>,
    ready: HANDLE,
    pending: std::path::PathBuf,
}

/// The launcher supplies an internal window role before the normal options.
pub fn window_args() -> Vec<std::ffi::OsString> {
    std::env::args_os().skip(2).collect()
}

/// The window role comes first. Session links reuse the window for that
/// executable, role and data directory.
pub fn profile_hash(
    exe: Option<&std::path::Path>,
    args: &[std::ffi::OsString],
) -> u64 {
    let mut key = DefaultHasher::new();
    exe.hash(&mut key);
    args.first().is_some_and(|a| a == "--quick-window").hash(&mut key);
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--data-dir" {
            iter.next().hash(&mut key);
        }
    }
    key.finish()
}

pub fn pending_path(key: u64) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("chaobot-view-{key:016x}.session"))
}

/// Session targets arrive as plain ids (`chaobot`, `t-105`, `dsh:<id>`).
/// Reject anything that could escape into a path or a second command line.
#[allow(dead_code)]
pub fn valid_session(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && !value.chars().any(|c| c.is_whitespace() || c.is_control())
        && !value.contains(['/', '\\', '?', '#'])
        && value.trim() == value
}

#[allow(dead_code)]
pub fn parse_session_arg(args: &[std::ffi::OsString]) -> Option<String> {
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--session" {
            return iter
                .next()
                .map(|v| v.to_string_lossy().into_owned())
                .filter(|v| valid_session(v));
        }
    }
    None
}

#[allow(dead_code)]
pub fn session_target() -> Option<String> {
    parse_session_arg(&std::env::args_os().skip(1).collect::<Vec<_>>())
}

#[allow(dead_code)]
pub fn write_pending(path: &std::path::Path, session: &str) {
    let tmp = path.with_extension("session.tmp");
    if std::fs::write(&tmp, session).is_ok() {
        if std::fs::rename(&tmp, path).is_err() {
            let _ = std::fs::write(path, session);
        }
    }
}

#[allow(dead_code)]
pub fn read_pending(path: &std::path::Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let text = text.trim();
    valid_session(text).then(|| text.to_owned())
}

#[allow(dead_code)]
pub fn clear_pending(path: &std::path::Path) {
    let _ = std::fs::remove_file(path);
}

impl Instance {
    #[allow(dead_code)] // Only the main window accepts session links.
    pub fn pending_path(&self) -> std::path::PathBuf {
        self.pending.clone()
    }

    pub fn acquire() -> Option<Self> {
        let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
        let exe = std::env::current_exe().ok();
        let key = profile_hash(exe.as_deref(), &args);
        let pending = pending_path(key);
        let name: Vec<_> = format!("Local\\ChaoBot-view-{key:016x}")
            .encode_utf16()
            .chain([0])
            .collect();
        unsafe {
            let ready = CreateEventW(null(), 1, 0, name.as_ptr());
            let existed = !ready.is_null() && GetLastError() == ERROR_ALREADY_EXISTS;
            let instance = Self { name, ready, pending };
            if args.get(1).is_some_and(|arg| arg == "--close-window")
                || (args.get(1).is_some_and(|arg| arg == "--data-dir")
                    && args.get(3).is_some_and(|arg| arg == "--close-window"))
            {
                if existed {
                    WaitForSingleObject(ready, 3000);
                    EnumWindows(Some(close_window), instance.name.as_ptr() as LPARAM);
                }
                return None;
            }
            if existed {
                // Second launch only reveals the running window; hand the
                // requested session over through the pending file so a
                // notification wake-up still lands on the right conversation.
                if let Some(target) = session_target() {
                    write_pending(&instance.pending, &target);
                }
                WaitForSingleObject(ready, 3000);
                EnumWindows(Some(reveal), instance.name.as_ptr() as LPARAM);
                return None;
            }
            Some(instance)
        }
    }

    pub fn register(&self, hwnd: HWND) {
        if self.ready.is_null() {
            return;
        }
        unsafe {
            SetPropW(hwnd, self.name.as_ptr(), hwnd);
            SetEvent(self.ready);
        }
    }
}

unsafe extern "system" fn close_window(hwnd: HWND, key: LPARAM) -> i32 {
    unsafe {
        if GetPropW(hwnd, key as *const u16) != hwnd {
            return 1;
        }
        PostMessageW(hwnd, WM_CLOSE, 0, 0);
        0
    }
}

unsafe extern "system" fn reveal(hwnd: HWND, key: LPARAM) -> i32 {
    unsafe {
        if GetPropW(hwnd, key as *const u16) != hwnd {
            return 1;
        }
        if IsIconic(hwnd) != 0 {
            ShowWindowAsync(hwnd, SW_RESTORE);
        }
        SetForegroundWindow(hwnd);
        0
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        if !self.ready.is_null() {
            unsafe {
                CloseHandle(self.ready);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn profile_hash_finds_data_dir_anywhere_and_ignores_session() {
        let exe = std::path::Path::new("ChaoBot.exe");
        let a = profile_hash(Some(exe), &args(&["--data-dir", "D:\\data"]));
        let chat = profile_hash(Some(exe), &args(&["--chat-window", "--data-dir", "D:\\data"]));
        let quick = profile_hash(Some(exe), &args(&["--quick-window", "--data-dir", "D:\\data"]));
        assert_eq!(a, chat);
        assert_ne!(chat, quick);
        let b = profile_hash(Some(exe), &args(&["--session", "t-1", "--data-dir", "D:\\data"]));
        let c = profile_hash(Some(exe), &args(&["--data-dir", "D:\\data", "--session", "t-2"]));
        assert_eq!(a, b);
        assert_eq!(a, c);
        let other = profile_hash(Some(exe), &args(&["--data-dir", "D:\\other"]));
        assert_ne!(a, other);
        let plain = profile_hash(Some(exe), &args(&[]));
        assert_ne!(a, plain);
    }

    #[test]
    fn session_arg_is_validated() {
        assert_eq!(
            parse_session_arg(&args(&["--session", "t-105"])).as_deref(),
            Some("t-105")
        );
        assert_eq!(
            parse_session_arg(&args(&["--data-dir", "D:\\x", "--session", "dsh:abc"])).as_deref(),
            Some("dsh:abc")
        );
        assert_eq!(parse_session_arg(&args(&["--session"])), None);
        assert_eq!(parse_session_arg(&args(&["--session", "../evil"])), None);
        assert_eq!(parse_session_arg(&args(&["--session", "a b"])), None);
        assert_eq!(parse_session_arg(&args(&["--probe"])), None);
        assert!(valid_session("chaobot"));
        assert!(!valid_session(""));
        assert!(!valid_session(" x"));
    }

    #[test]
    fn pending_file_roundtrip_and_clear() {
        let path = pending_path(u64::MAX - 1);
        let path = path.with_extension(format!("test-{}.session", std::process::id()));
        clear_pending(&path);
        assert_eq!(read_pending(&path), None);
        write_pending(&path, "t-104");
        assert_eq!(read_pending(&path).as_deref(), Some("t-104"));
        write_pending(&path, "chaobot");
        assert_eq!(read_pending(&path).as_deref(), Some("chaobot"));
        clear_pending(&path);
        assert_eq!(read_pending(&path), None);
    }
}
