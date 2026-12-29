//! Windows ships one executable with a tray-only service and disposable UI processes.
mod control;
mod tray;
use crate::backend::{
    self,
    notifications::{Feed, Summary},
};
use control::{Reply, Request};
use serde_json::Value;
use std::sync::Mutex;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    io,
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Command, Stdio},
    time::Duration,
};
use tokio::{
    io::AsyncReadExt, net::windows::named_pipe::NamedPipeServer, sync::Semaphore, time::timeout,
};

#[derive(Clone)]
struct Profile {
    dir: PathBuf,
    pipe: String,
    custom: bool,
}

impl Profile {
    fn new(path: Option<PathBuf>) -> io::Result<Self> {
        let custom = path.is_some();
        let dir = std::path::absolute(path.unwrap_or_else(backend::state::resolve_data_dir))?;
        let mut key = DefaultHasher::new();
        dir.to_string_lossy().to_lowercase().hash(&mut key);
        let pipe = format!(r"\\.\pipe\ChaoBot-desktop-v1-{:016x}", key.finish());
        Ok(Self { dir, pipe, custom })
    }

    fn spawn(&self, role: &str) -> io::Result<std::process::Child> {
        let mut cmd = Command::new(std::env::current_exe()?);
        cmd.arg(role);
        self.launch(cmd, &[])
    }

    fn client(&self, file: &str) -> io::Result<()> {
        self.client_with(file, &[])
    }

    fn client_with(&self, file: &str, extra: &[String]) -> io::Result<()> {
        let path = self.client_path(file);
        if !path.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("同目录缺少 {file}"),
            ));
        }
        let cmd = Command::new(path);
        self.launch(cmd, extra).map(|_| ())
    }

    fn client_path(&self, file: &str) -> PathBuf {
        std::env::current_exe()
            .map(|exe| exe.with_file_name(file))
            .unwrap_or_else(|_| PathBuf::from(file))
    }

    fn main_window(&self, target: Option<&str>) -> io::Result<()> {
        if let Some(id) = target.filter(|id| !id.is_empty()) {
            self.client_with("chaobot-native.exe", &["--session".into(), id.into()])
        } else {
            self.client("chaobot-native.exe")
        }
    }

    fn close_window(&self) -> io::Result<()> {
        self.client_with("chaobot-native.exe", &["--close-window".into()])
    }

    fn launch(&self, mut cmd: Command, extra: &[String]) -> io::Result<std::process::Child> {
        cmd.creation_flags(0x08000000)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if self.custom {
            cmd.arg("--data-dir").arg(&self.dir);
        }
        cmd.args(extra).spawn()
    }
}

struct Host {
    profile: Profile,
    snapshot: Mutex<Value>,
    attach: Semaphore,
    summary: Mutex<Summary>,
    hwnd: usize,
    taskbar_created: u32,
    tray_ready: AtomicBool,
}

impl Host {
    fn approvals(&self) {
        let id = self.summary.lock().unwrap().target.clone();
        self.open(Some(id.as_deref().unwrap_or("chaobot")));
    }

    fn open(&self, target: Option<&str>) {
        // The profile's single-instance handler reveals an existing window
        // and forwards the requested session without occupying the draft pipe.
        if let Err(error) = self.profile.main_window(target) {
            eprintln!("无法打开主窗口：{error}");
        }
    }
}

async fn serve_client(app: Arc<Host>, mut pipe: NamedPipeServer) -> io::Result<()> {
    control::verify(&pipe, true)?;
    let request: Request = timeout(Duration::from_secs(5), control::read(&mut pipe)).await??;
    match request {
        Request::Attach => {
            if let Ok(slot) = app.attach.try_acquire() {
                let initial = Reply::Attached {
                    restore: app.snapshot.lock().unwrap().clone(),
                    tray_unavailable: !app.tray_ready.load(Ordering::Acquire),
                };
                control::write(&mut pipe, &initial).await?;
                let restore = control::read_snapshot(&mut pipe).await?;
                *app.snapshot.lock().unwrap() = restore;
                drop(slot);
                control::write(&mut pipe, &Reply::Saved).await?;
                let _ = timeout(Duration::from_secs(2), pipe.read_u8()).await;
                return Ok(());
            }
        }
        Request::Approvals => app.approvals(),
        Request::Close => app.profile.close_window()?,
        Request::Ready | Request::Quit => {}
    }
    control::write(&mut pipe, &Reply::Accepted).await?;
    // Let Windows deliver the reply before the server end disconnects.
    let _ = timeout(Duration::from_secs(2), pipe.read_u8()).await;
    if request == Request::Quit {
        app.quit();
    }
    Ok(())
}

async fn accept(app: Arc<Host>, mut server: NamedPipeServer) -> io::Result<()> {
    loop {
        server.connect().await?;
        let next = control::listen(&app.profile.pipe, false)?;
        let handle = app.clone();
        tokio::spawn(async move {
            if let Err(error) = serve_client(handle, server).await {
                eprintln!("窗口通道已断开：{error}");
            }
        });
        server = next;
    }
}

fn notify(app: &Arc<Host>, notice: backend::notifications::Notice) -> windows::core::Result<()> {
    use windows::{
        core::{h, HSTRING},
        Foundation::TypedEventHandler,
        UI::Notifications::{ToastNotification, ToastNotificationManager, ToastTemplateType},
    };

    let xml = ToastNotificationManager::GetTemplateContent(ToastTemplateType::ToastText02)?;
    let text = xml.GetElementsByTagName(h!("text"))?;
    text.Item(0)?.SetInnerText(&HSTRING::from(&notice.title))?;
    text.Item(1)?.SetInnerText(&HSTRING::from(&notice.body))?;
    let toast = ToastNotification::CreateToastNotification(&xml)?;
    let handle = app.clone();
    let session = notice.session;
    toast.Activated(&TypedEventHandler::new(move |_, _| {
        handle.open(Some(&session));
        Ok(())
    }))?;
    ToastNotificationManager::CreateToastNotifierWithId(h!("dev.chaobot.desktop"))?.Show(&toast)
}

fn background(profile: Profile) -> Result<(), String> {
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    let (server, listener, state, mut feed, summary) = runtime.block_on(async {
        let server = control::listen(&profile.pipe, true).map_err(|e| e.to_string())?;
        let (listener, state) = backend::prepare(Some(profile.dir.clone())).await?;
        let (feed, summary) = Feed::subscribe(&state).await;
        Ok::<_, String>((server, listener, state, feed, summary))
    })?;
    let (hwnd, taskbar_created) = tray::create().map_err(|e| e.to_string())?;
    let host = Arc::new(Host {
        profile,
        snapshot: Mutex::new(Value::Null),
        attach: Semaphore::new(1),
        summary: Mutex::new(summary),
        hwnd,
        taskbar_created,
        tray_ready: AtomicBool::new(false),
    });
    tray::register(&host);
    let handle = host.clone();
    runtime.spawn(async move {
        let monitor = async {
            while let Some(update) = feed.next(&state).await {
                *handle.summary.lock().unwrap() = update.summary;
                handle.refresh();
                for notice in update.notices {
                    if let Err(error) = notify(&handle, notice) {
                        eprintln!("系统通知失败：{error}");
                    }
                }
            }
        };
        tokio::select! {
            _ = backend::server::start_loopback_server(listener,state.clone()) => {},
            _ = accept(handle.clone(),server) => {},
            _ = monitor => {},
        }
        handle.quit();
    });
    tray::run().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_args_routes_native_windows_and_background() {
        let parse =
            |values: &[&str]| parse_args(values.iter().map(std::ffi::OsString::from).collect());
        assert_eq!(parse(&[]).unwrap().1, Role::Gpui(None));
        assert_eq!(
            parse(&["--data-dir", "D:\\data"]).unwrap().1,
            Role::Gpui(None)
        );
        assert_eq!(parse(&["--native"]).unwrap().1, Role::Gpui(None));
        assert_eq!(
            parse(&["--session", "t-105"]).unwrap().1,
            Role::Gpui(Some("t-105".into()))
        );
        assert_eq!(
            parse(&["--data-dir", "D:\\data", "--session", "t-105"])
                .unwrap()
                .1,
            Role::Gpui(Some("t-105".into()))
        );
        assert_eq!(parse(&["--close-window"]).unwrap().1, Role::CloseWindow);
        assert_eq!(parse(&["--background"]).unwrap().1, Role::Background);
        assert_eq!(parse(&["--quick"]).unwrap().1, Role::Quick);
        assert_eq!(parse(&["--quit"]).unwrap().1, Role::Quit);
        assert_eq!(
            parse(&["--data-dir", "D:\\data"]).unwrap().0,
            Some(PathBuf::from("D:\\data"))
        );
        assert!(parse(&["--未知"]).is_err());
        assert!(parse(&["--data-dir"]).is_err());
        assert!(parse(&["--session"]).is_err());
    }
}

async fn handshake(profile: &Profile, request: Request, launch: bool) -> io::Result<Reply> {
    let mut child = None;
    loop {
        match control::connect(&profile.pipe) {
            Ok(mut client) => {
                control::write(&mut client, &request).await?;
                return control::read(&mut client).await;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound && launch => {
                if child.is_none() {
                    child = Some(profile.spawn("--background")?);
                }
                if child.as_mut().unwrap().try_wait()?.is_some() {
                    return Err(io::Error::other(
                        "后台启动失败，请检查 8787 端口或旧版本进程",
                    ));
                }
            }
            Err(e) if e.raw_os_error() == Some(231) => {}
            Err(e) => return Err(e),
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[derive(Debug, PartialEq)]
enum Role {
    Background,
    Gpui(Option<String>),
    Quick,
    EnsureBackground,
    Quit,
    CloseWindow,
    Approvals,
}

fn parse_args(args: Vec<std::ffi::OsString>) -> Result<(Option<PathBuf>, Role), String> {
    let mut path = None;
    let mut session = None;
    let mut role = String::new();
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        if arg == "--data-dir" {
            path = Some(PathBuf::from(iter.next().ok_or("缺少数据目录")?));
        } else if arg == "--session" {
            session = Some(
                iter.next()
                    .ok_or("缺少会话参数")?
                    .to_string_lossy()
                    .into_owned(),
            );
        } else if role.is_empty() {
            role = arg.to_string_lossy().into_owned();
        } else {
            return Err("参数冲突".into());
        }
    }
    let resolved = match role.as_str() {
        "--background" => Role::Background,
        // No argument and --native both mean the GPUI main window.
        "" | "--native" => Role::Gpui(session),
        "--quick" => Role::Quick,
        "--ensure-background" => Role::EnsureBackground,
        "--quit" => Role::Quit,
        "--close-window" => Role::CloseWindow,
        "--open-approvals" => Role::Approvals,
        _ => return Err("未知参数".into()),
    };
    Ok((path, resolved))
}

fn start() -> Result<(), String> {
    let (path, role) = parse_args(std::env::args_os().skip(1).collect())?;
    let profile = Profile::new(path).map_err(|e| e.to_string())?;
    match role {
        Role::Background => background(profile),
        Role::Quick => profile
            .client("chaobot-quick.exe")
            .map_err(|e| format!("无法启动 chaobot-quick.exe，请检查同目录文件：{e}")),
        Role::Gpui(session) => profile
            .main_window(session.as_deref())
            .map_err(|e| e.to_string()),
        Role::EnsureBackground => handshake_once(&profile, Request::Ready, true).map(|_| ()),
        Role::Quit => handshake_once(&profile, Request::Quit, false).map(|_| ()),
        Role::CloseWindow => handshake_once(&profile, Request::Close, false).map(|_| ()),
        Role::Approvals => handshake_once(&profile, Request::Approvals, false).map(|_| ()),
    }
}

fn handshake_once(profile: &Profile, request: Request, launch: bool) -> Result<Reply, String> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?
        .block_on(async {
            timeout(Duration::from_secs(45), handshake(profile, request, launch)).await
        })
        .map_err(|_| "等待后台启动超时".to_string())?
        .map_err(|e| e.to_string())
}

pub fn run() {
    if let Err(error) = start() {
        eprintln!("ChaoBot: {error}");
        if std::env::args_os().len() == 1 {
            use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
            let text: Vec<_> = error.encode_utf16().chain([0]).collect();
            unsafe {
                MessageBoxW(
                    std::ptr::null_mut(),
                    text.as_ptr(),
                    windows_sys::w!("ChaoBot"),
                    MB_ICONERROR | MB_OK,
                );
            }
        }
        std::process::exit(1);
    }
}
