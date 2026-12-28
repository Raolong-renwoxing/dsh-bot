use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    ffi::OsString,
    io,
    os::windows::{ffi::OsStringExt, io::AsRawHandle},
    path::PathBuf,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::windows::named_pipe::{ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions},
};
use windows_sys::Win32::{
    Foundation::CloseHandle,
    System::{
        Pipes::{GetNamedPipeClientProcessId, GetNamedPipeServerProcessId},
        Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION},
    },
};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq)]
pub enum Request {
    Ready,
    Attach,
    Approvals,
    Close,
    Quit,
}

#[derive(Serialize, Deserialize)]
pub enum Reply {
    Accepted,
    Attached {
        restore: serde_json::Value,
        #[serde(default)]
        tray_unavailable: bool,
        target: Option<String>,
    },
    Show(Option<String>),
    Close,
    Saved,
}

// Never use a successful HTTP probe as evidence that we own the backend.
// Check the OS-reported process at both ends of the local control pipe.
pub fn verify(pipe: &impl AsRawHandle, server: bool) -> io::Result<()> {
    let mut pid = 0;
    let ok = unsafe {
        if server {
            GetNamedPipeClientProcessId(pipe.as_raw_handle(), &mut pid)
        } else {
            GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut pid)
        }
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut buf = vec![0u16; 32768];
    let mut size = buf.len() as u32;
    unsafe {
        let proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if proc.is_null() {
            return Err(io::Error::last_os_error());
        }
        let result = QueryFullProcessImageNameW(proc, 0, buf.as_mut_ptr(), &mut size);
        let error = io::Error::last_os_error();
        CloseHandle(proc);
        if result == 0 {
            return Err(error);
        }
    }
    let path = PathBuf::from(OsString::from_wide(&buf[..size as usize]));
    if path != std::env::current_exe()? {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "后台程序路径不匹配，请先退出旧版后台",
        ));
    }
    Ok(())
}

pub fn listen(name: &str, first: bool) -> io::Result<NamedPipeServer> {
    ServerOptions::new()
        .reject_remote_clients(true)
        .first_pipe_instance(first)
        .create(name)
}

pub fn connect(name: &str) -> io::Result<NamedPipeClient> {
    let client = ClientOptions::new().open(name)?;
    verify(&client, false)?;
    Ok(client)
}

// Bound draft data and use an explicit acknowledgment before the UI exits.
const LIMIT: usize = 8 * 1024 * 1024;
pub async fn write(w: &mut (impl AsyncWrite + Unpin), value: &impl Serialize) -> io::Result<()> {
    write_limited(w, value, LIMIT).await
}

// Leave space for routing and tray status when the next window opens.
pub async fn write_snapshot(
    w: &mut (impl AsyncWrite + Unpin),
    snapshot: &serde_json::Value,
) -> io::Result<()> {
    write_limited(w, snapshot, LIMIT - 64 * 1024).await
}

async fn write_limited(
    w: &mut (impl AsyncWrite + Unpin),
    value: &impl Serialize,
    limit: usize,
) -> io::Result<()> {
    let data = serde_json::to_vec(value)?;
    if data.len() > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "草稿总量过大，请先复制保存较长的草稿。",
        ));
    }
    w.write_u32(data.len() as u32).await?;
    w.write_all(&data).await
}

pub async fn read<T: DeserializeOwned>(r: &mut (impl AsyncRead + Unpin)) -> io::Result<T> {
    let size = r.read_u32().await? as usize;
    if size > LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut data = vec![0; size];
    r.read_exact(&mut data).await?;
    Ok(serde_json::from_slice(&data)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn oversize_snapshot_leaves_pipe_usable_and_draft_restorable() {
        let mut bytes = Vec::new();
        let huge = serde_json::json!({"drafts":{"a":{"text":"x".repeat(LIMIT)}}});
        assert!(write_snapshot(&mut bytes, &huge).await.is_err());
        assert!(bytes.is_empty());
        let draft =
            serde_json::json!({"sessionId":"a", "drafts":{"a":{"text":"中文草稿","version":5}}});
        write_snapshot(&mut bytes, &draft).await.unwrap();
        let restored: serde_json::Value = read(&mut bytes.as_slice()).await.unwrap();
        assert_eq!(restored, draft);
    }

    #[tokio::test]
    async fn invalid_length_is_rejected_before_reading_payload() {
        let prefix = u32::MAX.to_be_bytes();
        let result = read::<Request>(&mut prefix.as_slice()).await;
        assert!(matches!(result, Err(e) if e.kind() == io::ErrorKind::InvalidData));
    }
}
