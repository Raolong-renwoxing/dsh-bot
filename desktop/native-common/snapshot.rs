//! GPUI restores and saves its session and drafts over a single resident
//! pipe connection. Frames use a big-endian u32 length followed by JSON.
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    io,
    path::PathBuf,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE},
    Storage::FileSystem::{CreateFileW, ReadFile, WriteFile, OPEN_EXISTING},
    System::{
        Pipes::GetNamedPipeServerProcessId,
        Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION},
    },
};

const LIMIT: usize = 8 * 1024 * 1024;
const SNAPSHOT_LIMIT: usize = LIMIT - 64 * 1024;

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Draft {
    pub text: String,
    #[serde(default)]
    pub version: u64,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Snapshot {
    pub session_id: String,
    pub drafts: HashMap<String, Draft>,
}

#[derive(Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct AttachedBody {
    restore: serde_json::Value,
    tray_unavailable: bool,
}

impl Default for AttachedBody {
    fn default() -> Self {
        Self {
            restore: serde_json::Value::Null,
            tray_unavailable: false,
        }
    }
}

pub struct Restored {
    pub snapshot: Snapshot,
    pub tray_unavailable: bool,
}

/// Malformed or missing snapshots start with an empty session.
pub fn parse_snapshot(value: &serde_json::Value) -> Snapshot {
    serde_json::from_value(value.clone()).unwrap_or_default()
}

pub fn pipe_name(data_dir: &std::path::Path) -> String {
    let mut key = DefaultHasher::new();
    data_dir
        .to_string_lossy()
        .to_lowercase()
        .hash(&mut key);
    format!(r"\\.\pipe\ChaoBot-desktop-v1-{:016x}", key.finish())
}

/// Data directories the resident may be using, most specific first. An
/// explicit `--data-dir` always wins; otherwise try the known defaults and
/// let the pipe connection itself arbitrate (wrong candidates simply do not
/// exist yet).
pub fn candidate_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--data-dir" {
            if let Some(value) = iter.next() {
                let path = PathBuf::from(value);
                let absolute = std::path::absolute(&path).unwrap_or(path);
                dirs.push(absolute);
                return dirs;
            }
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let base = PathBuf::from(local);
        dirs.push(base.join("ChaoBot").join("ChaoBot").join("data"));
        dirs.push(
            base.join("dev")
                .join("chaobot")
                .join("ChaoBot")
                .join("data"),
        );
    }
    if let Some(home) = std::env::var_os("USERPROFILE") {
        dirs.push(PathBuf::from(home).join(".chaobot"));
    }
    dirs.push(PathBuf::from(".chaobot"));
    dirs.dedup();
    dirs
}

pub struct Link(HANDLE);

// The handle is owned by exactly one link and every use is serialized by
// the caller's mutex; moving it between the attach and save threads is safe.
unsafe impl Send for Link {}
unsafe impl Sync for Link {}

const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;

impl Drop for Link {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

fn raw_connect(pipe: &str) -> io::Result<HANDLE> {
    let wide: Vec<u16> = pipe.encode_utf16().chain([0]).collect();
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            0,
            std::ptr::null_mut(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE || handle.is_null() {
        Err(io::Error::last_os_error())
    } else {
        Ok(handle)
    }
}

fn verify_server(handle: HANDLE) -> bool {
    let mut pid = 0u32;
    if unsafe { GetNamedPipeServerProcessId(handle, &mut pid) } == 0 {
        return false;
    }
    let mut buf = vec![0u16; 32768];
    let mut size = buf.len() as u32;
    unsafe {
        let proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if proc.is_null() {
            return false;
        }
        let result = QueryFullProcessImageNameW(proc, 0, buf.as_mut_ptr(), &mut size);
        CloseHandle(proc);
        if result == 0 {
            return false;
        }
    }
    use std::os::windows::ffi::OsStringExt;
    let path = PathBuf::from(std::ffi::OsString::from_wide(&buf[..size as usize]));
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let parent = path.parent().map(|p| p.to_string_lossy().to_lowercase());
    let exe_parent = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|p| p.to_string_lossy().to_lowercase().to_owned()));
    name == "chaobot.exe" && parent.is_some() && parent == exe_parent
}

fn write_all(handle: HANDLE, mut data: &[u8]) -> io::Result<()> {
    while !data.is_empty() {
        let mut written = 0u32;
        let ok = unsafe {
            WriteFile(
                handle,
                data.as_ptr(),
                data.len() as u32,
                &mut written,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 || written == 0 {
            return Err(io::Error::last_os_error());
        }
        data = &data[written as usize..];
    }
    Ok(())
}

fn read_exact(handle: HANDLE, buf: &mut [u8]) -> io::Result<()> {
    let mut done = 0usize;
    while done < buf.len() {
        let mut read = 0u32;
        let ok = unsafe {
            ReadFile(
                handle,
                buf[done..].as_mut_ptr(),
                (buf.len() - done) as u32,
                &mut read,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 || read == 0 {
            return Err(io::Error::last_os_error());
        }
        done += read as usize;
    }
    Ok(())
}

fn write_value(handle: HANDLE, value: &serde_json::Value) -> io::Result<()> {
    let data = serde_json::to_vec(value)?;
    if data.len() > LIMIT {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "snapshot too large"));
    }
    write_all(handle, &(data.len() as u32).to_be_bytes())?;
    write_all(handle, &data)
}

fn read_value(handle: HANDLE) -> io::Result<serde_json::Value> {
    let mut len = [0u8; 4];
    read_exact(handle, &mut len)?;
    let size = u32::from_be_bytes(len) as usize;
    if size > LIMIT {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "oversize frame"));
    }
    let mut data = vec![0u8; size];
    read_exact(handle, &mut data)?;
    serde_json::from_slice(&data).map_err(io::Error::other)
}

impl Link {
    fn save(&self, snapshot: &serde_json::Value) -> io::Result<()> {
        if serde_json::to_vec(snapshot)?.len() > SNAPSHOT_LIMIT {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "snapshot too large",
            ));
        }
        write_value(self.0, snapshot)?;
        match read_value(self.0)? {
            serde_json::Value::String(s) if s == "Saved" => Ok(()),
            other => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unexpected reply {other}"),
            )),
        }
    }
}

/// Try to attach within `budget`, retrying while the resident starts. A
/// foreign or busy pipe never attaches: another window holding the slot (or
/// a different build entirely) yields `None`.
pub fn connect_attach(candidates: &[PathBuf], budget: Duration) -> Option<(Link, Restored)> {
    let deadline = Instant::now() + budget;
    loop {
        for dir in candidates {
            let pipe = pipe_name(dir);
            let Ok(handle) = raw_connect(&pipe) else {
                continue;
            };
            let link = Link(handle);
            if !verify_server(link.0) {
                continue;
            }
            if write_value(link.0, &serde_json::json!("Attach")).is_err() {
                continue;
            }
            let Ok(reply) = read_value(link.0) else {
                continue;
            };
            if let Some(body) = reply.get("Attached") {
                let body: AttachedBody =
                    serde_json::from_value(body.clone()).unwrap_or_default();
                return Some((
                    link,
                    Restored {
                        snapshot: parse_snapshot(&body.restore),
                        tray_unavailable: body.tray_unavailable,
                    },
                ));
            }
            // "Accepted": the slot is held by the other window right now.
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Persist `snapshot` through the attached link, attaching first (briefly)
/// when this process never got the slot at startup. Best effort: failures
/// leave the previous snapshot untouched on the resident side.
pub fn save_snapshot(
    slot: &std::sync::Mutex<Option<Link>>,
    snapshot: &serde_json::Value,
) {
    let mut guard = slot.lock().unwrap();
    if guard.is_none() {
        if let Some((link, _)) = connect_attach(&candidate_dirs(), Duration::from_secs(3)) {
            *guard = Some(link);
        }
    }
    if let Some(link) = guard.as_ref() {
        let _ = link.save(snapshot);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pipe_name_is_stable_and_profile_scoped() {
        let a = pipe_name(std::path::Path::new("D:\\data\\one"));
        let b = pipe_name(std::path::Path::new("D:\\data\\one"));
        let c = pipe_name(std::path::Path::new("D:\\data\\two"));
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert!(a.starts_with(r"\\.\pipe\ChaoBot-desktop-v1-"));
        // Case-insensitive directory spellings address the same profile.
        assert_eq!(a, pipe_name(std::path::Path::new("D:\\DATA\\ONE")));
    }

    #[test]
    fn parse_snapshot_handles_valid_and_malformed_drafts() {
        let saved = serde_json::json!({
            "sessionId": "t-104",
            "drafts": { "chaobot": { "text": "未发送草稿", "version": 5 } }
        });
        let parsed = parse_snapshot(&saved);
        assert_eq!(parsed.session_id, "t-104");
        assert_eq!(parsed.drafts["chaobot"].text, "未发送草稿");
        assert_eq!(parsed.drafts["chaobot"].version, 5);
        assert_eq!(parse_snapshot(&serde_json::Value::Null).session_id, "");
        assert_eq!(
            parse_snapshot(&serde_json::json!({"drafts": {"x": "plain-string"}})).drafts.len(),
            0
        );
    }
}
