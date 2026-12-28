//! Windows ships one executable with a tray-only service and disposable UI processes.
mod control;
mod tray;
use super::*;
use control::{Reply, Request};
use serde_json::Value;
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
    io::AsyncReadExt,
    net::windows::named_pipe::{NamedPipeClient, NamedPipeServer},
    sync::mpsc,
    time::timeout,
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
        self.launch(cmd)
    }

    fn client(&self, file: &str) -> io::Result<()> {
        let path = std::env::current_exe()?.with_file_name(file);
        self.launch(Command::new(path)).map(|_| ())
    }

    fn launch(&self, mut cmd: Command) -> io::Result<std::process::Child> {
        cmd.creation_flags(0x08000000)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if self.custom {
            cmd.arg("--data-dir").arg(&self.dir);
        }
        cmd.spawn()
    }
}

#[derive(Default)]
struct WindowState {
    active: Option<mpsc::Sender<Reply>>,
    target: Option<String>,
    restore: Value,
}

struct Host {
    profile: Profile,
    windows: Mutex<WindowState>,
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
        let mut state = self.windows.lock().unwrap();
        if let Some(tx) = &state.active {
            match tx.try_send(Reply::Show(target.map(str::to_owned))) {
                Ok(()) | Err(mpsc::error::TrySendError::Full(_)) => return,
                Err(_) => state.active = None,
            }
        }
        if let Some(id) = target {
            state.target = Some(id.to_owned());
        }
        if let Err(e) = self.profile.spawn("--attach") {
            eprintln!("无法打开主窗口：{e}");
        }
    }
}

async fn serve_client(app: Arc<Host>, mut pipe: NamedPipeServer) -> io::Result<()> {
    control::verify(&pipe, true)?;
    let request: Request = timeout(Duration::from_secs(5), control::read(&mut pipe)).await??;
    let windows = &app.windows;
    let mut connection = None;
    match request {
        Request::Attach => {
            let mut state = windows.lock().unwrap();
            if let Some(sender) = state.active.as_ref().filter(|tx| !tx.is_closed()) {
                let _ = sender.try_send(Reply::Show(None));
            } else {
                let (tx, rx) = mpsc::channel(16);
                state.active = Some(tx);
                connection = Some((
                    rx,
                    Reply::Attached {
                        restore: state.restore.clone(),
                        tray_unavailable: !app.tray_ready.load(Ordering::Acquire),
                        target: state.target.take(),
                    },
                ));
            }
        }
        Request::Approvals => {
            app.approvals();
        }
        Request::Close => {
            if let Some(tx) = &windows.lock().unwrap().active {
                let _ = tx.try_send(Reply::Close);
            }
        }
        Request::Ready | Request::Quit => {}
    }
    let Some((mut commands, initial)) = connection else {
        control::write(&mut pipe, &Reply::Accepted).await?;
        // Let Windows deliver the reply before the server end disconnects.
        let _ = timeout(Duration::from_secs(2), pipe.read_u8()).await;
        if request == Request::Quit {
            app.quit();
        }
        return Ok(());
    };
    control::write(&mut pipe, &initial).await?;
    let (mut reader, mut writer) = tokio::io::split(pipe);
    {
        let saved = control::read::<Value>(&mut reader);
        tokio::pin!(saved);
        loop {
            tokio::select! {
                result = &mut saved => {
                    let restore = result?;
                    {
                        let mut state = windows.lock().unwrap();
                        state.restore = restore;
                        state.active = None;
                    }
                    control::write(&mut writer, &Reply::Saved).await?;
                    break;
                }
                message = commands.recv() => {
                    let Some(message) = message else { return Ok(()) };
                    control::write(&mut writer, &message).await?;
                }
            }
        }
    }
    let _ = timeout(Duration::from_secs(2), reader.read_u8()).await;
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

fn notify(app: &Arc<Host>, notice: backend::notifications::Notice) {
    use tauri_winrt_notification::Toast;
    let handle = app.clone();
    let session = notice.session;
    let id = if cfg!(debug_assertions) {
        Toast::POWERSHELL_APP_ID
    } else {
        "dev.chaobot.desktop"
    };
    if let Err(e) = Toast::new(id)
        .title(&notice.title)
        .text1(&notice.body)
        .on_activated(move |_| {
            handle.open(Some(&session));
            Ok(())
        })
        .show()
    {
        eprintln!("系统通知失败：{e}");
    }
}

fn background(profile: Profile) -> Result<(), String> {
    let (server, listener, state, mut feed, summary) = tauri::async_runtime::block_on(async {
        let server = control::listen(&profile.pipe, true).map_err(|e| e.to_string())?;
        let (listener, state) = backend::prepare(Some(profile.dir.clone())).await?;
        let (feed, summary) = Feed::subscribe(&state).await;
        Ok::<_, String>((server, listener, state, feed, summary))
    })?;
    let (hwnd, taskbar_created) = tray::create().map_err(|e| e.to_string())?;
    let host = Arc::new(Host {
        profile,
        windows: Default::default(),
        summary: Mutex::new(summary),
        hwnd,
        taskbar_created,
        tray_ready: AtomicBool::new(false),
    });
    tray::register(&host);
    let handle = host.clone();
    tauri::async_runtime::spawn(async move {
        let monitor = async {
            while let Some(update) = feed.next(&state).await {
                *handle.summary.lock().unwrap() = update.summary;
                handle.refresh();
                for notice in update.notices {
                    notify(&handle, notice);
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

struct Ui {
    initial: Mutex<Value>,
    writer: tokio::sync::Mutex<tokio::io::WriteHalf<NamedPipeClient>>,
    ready: AtomicBool,
}

#[tauri::command]
fn restore_window(state: tauri::State<'_, Ui>) -> Value {
    let initial = state.initial.lock().unwrap();
    state.ready.store(true, Ordering::Release);
    initial.clone()
}

// WebView2 can still be navigating when a second notification arrives.
// Keep its target in the same snapshot read by the first restore_window call.
fn defer_target(initial: &Mutex<Value>, ready: &AtomicBool, id: &str) -> bool {
    let mut initial = initial.lock().unwrap();
    if ready.load(Ordering::Acquire) {
        return false;
    }
    initial["target"] = Value::String(id.to_owned());
    true
}

#[tauri::command]
async fn save_window(state: tauri::State<'_, Ui>, snapshot: Value) -> Result<(), String> {
    control::write_snapshot(&mut *state.writer.lock().await, &snapshot)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn quit_background(profile: tauri::State<'_, Profile>) -> Result<(), String> {
    timeout(
        Duration::from_secs(5),
        handshake(&profile, Request::Quit, false),
    )
    .await
    .map_err(|_| "后台退出超时".to_owned())?
    .map(|_| ())
    .map_err(|e| e.to_string())
}

fn window(
    profile: Profile,
    client: NamedPipeClient,
    restore: Value,
    target: Option<String>,
    tray_unavailable: bool,
) -> Result<(), String> {
    let (mut reader, writer) = tokio::io::split(client);
    let mut context = tauri::generate_context!();
    let hidden_test = profile.custom && std::env::var_os("CHAOBOT_TEST_HIDDEN").is_some();
    if profile.custom {
        std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", profile.dir.join("webview"));
        if hidden_test {
            context.config_mut().app.windows[0].visible = false;
        }
    }
    tauri::Builder::default()
        .manage(profile)
        .manage(Ui {
            initial: Mutex::new(serde_json::json!({"restore":restore,"target":target, "trayUnavailable":tray_unavailable})),
            writer: tokio::sync::Mutex::new(writer),
            ready: Default::default(),
        })
        .plugin(tauri_plugin_notification::init())
        .invoke_handler(tauri::generate_handler![
            restore_window,
            save_window,
            quit_background
        ])
        .setup(move |app| {
            if let Some(window) = app.get_webview_window("main") {
                apply_restrained_window_corners(&window);
            }
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    match control::read::<Reply>(&mut reader).await {
                        Ok(Reply::Show(mut id)) => {
                            if let Some(target) = &id {
                                let ui = handle.state::<Ui>();
                                if defer_target(&ui.initial, &ui.ready, target) {
                                    id = None;
                                }
                            }
                            if !hidden_test { reveal_main_window(&handle, id.as_deref()); }
                            else if let Some(id) = id { route_session(&handle, &id); }
                        },
                        Ok(Reply::Close) => {
                            if let Some(w) = handle.get_webview_window("main") {
                                let _ = w.close();
                            }
                        }
                        _ => break,
                    }
                }
                handle.exit(0);
            });
            Ok(())
        })
        .on_window_event(|w, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                if w.state::<Ui>()
                    .ready
                    .load(Ordering::Acquire)
                {
                    if let Some(webview) = w.app_handle().get_webview_window("main") {
                        if webview.eval("if (window.__CHAOBOT_SAVE_WINDOW__) window.__CHAOBOT_SAVE_WINDOW__(); else window.__TAURI_INTERNALS__.invoke('save_window', {snapshot: null})").is_ok() {
                            api.prevent_close();
                        }
                    }
                }
            }
        })
        .run(context)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activation_during_navigation_keeps_latest_target_and_preserves_draft() {
        let snapshot = Mutex::new(serde_json::json!({"restore":{"draft":"草稿"},"target":"a"}));
        let ready = AtomicBool::new(false);
        assert!(defer_target(&snapshot, &ready, "b"));
        assert!(defer_target(&snapshot, &ready, "c"));
        ready.store(true, Ordering::Release);
        assert!(!defer_target(&snapshot, &ready, "d"));
        let saved = snapshot.lock().unwrap();
        assert_eq!(saved["target"], "c");
        assert_eq!(saved["restore"]["draft"], "草稿");
    }
}

async fn handshake(
    profile: &Profile,
    request: Request,
    launch: bool,
) -> io::Result<(NamedPipeClient, Reply)> {
    let mut child = None;
    loop {
        match control::connect(&profile.pipe) {
            Ok(mut client) => {
                control::write(&mut client, &request).await?;
                let reply = control::read(&mut client).await?;
                return Ok((client, reply));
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

fn start() -> Result<(), String> {
    let mut args = std::env::args_os().skip(1);
    let mut path = None;
    let mut role = String::new();
    while let Some(arg) = args.next() {
        if arg == "--data-dir" {
            path = Some(PathBuf::from(args.next().ok_or("缺少数据目录")?));
        } else {
            role = arg.to_string_lossy().into_owned();
        }
    }
    let profile = Profile::new(path).map_err(|e| e.to_string())?;
    if role == "--background" {
        return background(profile);
    }
    if let Some(file) = match role.as_str() {
        "--quick" => Some("chaobot-quick.exe"),
        "--native" => Some("chaobot-native.exe"),
        _ => None,
    } {
        return profile
            .client(file)
            .map_err(|e| format!("无法启动 {file}，请检查同目录文件：{e}"));
    }
    let request = match role.as_str() {
        "--ensure-background" => Request::Ready,
        "--quit" => Request::Quit,
        "--close-window" => Request::Close,
        "--open-approvals" => Request::Approvals,
        "" | "--attach" => Request::Attach,
        _ => return Err("未知参数".into()),
    };
    let (client, reply) = tauri::async_runtime::block_on(async {
        timeout(
            Duration::from_secs(45),
            handshake(
                &profile,
                request,
                role.is_empty() || request == Request::Ready,
            ),
        )
        .await
    })
    .map_err(|_| "等待后台启动超时".to_string())?
    .map_err(|e| e.to_string())?;
    if let Reply::Attached {
        restore,
        target,
        tray_unavailable,
    } = reply
    {
        window(profile, client, restore, target, tray_unavailable)?;
    }
    Ok(())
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
