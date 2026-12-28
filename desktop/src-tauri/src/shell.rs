use crate::backend::{
    self,
    notifications::{Feed, Summary},
};
use std::sync::Mutex;

#[cfg(not(windows))]
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};
use tauri::{AppHandle, Manager, WindowEvent};
#[cfg(not(windows))]
use tauri_plugin_notification::NotificationExt;

#[cfg(windows)]
mod resident;
#[cfg(windows)]
pub use resident::run;

#[cfg(not(windows))]
const TRAY_ID: &str = "chaobot-tray";

#[cfg(target_os = "windows")]
fn apply_restrained_window_corners(window: &tauri::WebviewWindow) {
    const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
    const DWMWCP_ROUND: u32 = 2;

    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: *mut std::ffi::c_void,
            dw_attribute: u32,
            pv_attribute: *const std::ffi::c_void,
            cb_attribute: u32,
        ) -> i32;
    }

    if let Ok(hwnd) = window.hwnd() {
        let preference = DWMWCP_ROUND;
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd.0 as *mut std::ffi::c_void,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&preference as *const u32).cast(),
                std::mem::size_of::<u32>() as u32,
            );
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn apply_restrained_window_corners(_window: &tauri::WebviewWindow) {}

fn reveal_main_window(app: &AppHandle, target_session: Option<&str>) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
    if let Some(session_id) = target_session {
        route_session(app, session_id);
    }
}

fn route_session(app: &AppHandle, session_id: &str) {
    if let (Some(window), Ok(encoded)) = (
        app.get_webview_window("main"),
        serde_json::to_string(session_id),
    ) {
        let _ = window.eval(&format!(
            "window.__CHAOBOT_OPEN_SESSION__ ? window.__CHAOBOT_OPEN_SESSION__({encoded}) : (window.__CHAOBOT_PENDING_SESSION__ = {encoded});"
        ));
    }
}
#[cfg(not(windows))]
#[tauri::command]
fn notify_user(
    app: AppHandle,
    title: String,
    body: String,
    session_id: Option<String>,
    _kind: Option<String>,
) -> Result<(), String> {
    if app.try_state::<NativeTray>().is_some() {
        return Ok(());
    }
    show_notice(&app, title, body, session_id)
}

#[cfg(not(windows))]
fn show_notice(
    app: &AppHandle,
    title: String,
    body: String,
    session_id: Option<String>,
) -> Result<(), String> {
    app.notification()
        .builder()
        .title(&title)
        .body(&body)
        .show()
        .map_err(|e| e.to_string())?;

    if let Some(sid) = session_id {
        if let Some(window) = app.get_webview_window("main") {
            if let Ok(encoded) = serde_json::to_string(&sid) {
                let _ = window.eval(&format!(
                    "window.__CHAOBOT_LAST_NOTIFY_SESSION__ = {encoded};"
                ));
            }
        }
    }
    Ok(())
}

#[cfg(not(windows))]
#[tauri::command]
fn update_tray_summary(
    app: AppHandle,
    pending_approvals: usize,
    running_tasks: usize,
) -> Result<(), String> {
    if app.try_state::<NativeTray>().is_some() {
        return Ok(());
    }
    set_tooltip(&app, pending_approvals, running_tasks)
}

#[cfg(not(windows))]
fn set_tooltip(
    app: &AppHandle,
    pending_approvals: usize,
    running_tasks: usize,
) -> Result<(), String> {
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let tooltip = if pending_approvals > 0 {
            format!("ChaoBot — {pending_approvals} 项高风险待审批 · {running_tasks} 个任务运行中")
        } else if running_tasks > 0 {
            format!("ChaoBot — {running_tasks} 个 Worker 任务运行中")
        } else {
            "ChaoBot — 本地 AI 工程主管（运行中）".to_string()
        };
        tray.set_tooltip(Some(tooltip)).map_err(|e| e.to_string())?;
    }
    Ok(())
}

// Presence of this state means the shell owns the embedded backend. An
// externally started core keeps the existing webview-to-shell fallback.
#[cfg(not(windows))]
#[derive(Default)]
struct NativeTray(Mutex<Option<String>>);

#[cfg(not(windows))]
fn apply_summary(app: &AppHandle, summary: Summary) {
    if let Ok(mut target) = app.state::<NativeTray>().0.lock() {
        *target = summary.target;
    }
    if let Err(error) = set_tooltip(app, summary.pending, summary.running) {
        eprintln!("ChaoBot 托盘更新失败：{error}");
    }
}

#[cfg(not(windows))]
async fn run_embedded(app: AppHandle) -> Result<(), String> {
    let (listener, state) = backend::prepare(None).await?;
    let (mut feed, summary) = Feed::subscribe(&state).await;
    app.manage(NativeTray::default());
    apply_summary(&app, summary);
    let monitor = async {
        while let Some(update) = feed.next(&state).await {
            apply_summary(&app, update.summary);
            for notice in update.notices {
                if let Err(error) =
                    show_notice(&app, notice.title, notice.body, Some(notice.session))
                {
                    eprintln!("ChaoBot 系统通知失败：{error}");
                }
            }
        }
    };
    tokio::select! {
        result = backend::server::start_loopback_server(listener, state.clone()) => result.map_err(|e| e.to_string()),
        _ = monitor => Err("后台事件通道已关闭".into()),
    }
}

#[cfg(not(windows))]
fn build_tray(app: &tauri::App, open: fn(&AppHandle, Option<&str>)) -> tauri::Result<()> {
    let show_item = MenuItem::with_id(app, "show", "打开 ChaoBot 主窗口", true, None::<&str>)?;
    let approvals_item = MenuItem::with_id(app, "approvals", "直达待审批会话", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", "退出 ChaoBot 和后台", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show_item, &approvals_item, &quit_item])?;

    let mut tray_builder = TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        .tooltip("ChaoBot — 本地 AI 工程主管")
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, event| match event.id().as_ref() {
            "show" => open(app, None),
            "approvals" => {
                let target = app
                    .try_state::<NativeTray>()
                    .and_then(|tray| tray.0.lock().ok()?.clone());
                open(app, Some(target.as_deref().unwrap_or("chaobot")));
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(move |tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                open(tray.app_handle(), None);
            }
        });

    if let Some(icon) = app.default_window_icon().cloned() {
        tray_builder = tray_builder.icon(icon);
    }

    tray_builder.build(app)?;
    Ok(())
}

#[cfg(not(windows))]
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .invoke_handler(tauri::generate_handler![notify_user, update_tray_summary])
        .setup(|app| {
            if let Some(window) = app.get_webview_window("main") {
                apply_restrained_window_corners(&window);
            }

            build_tray(app, reveal_main_window)?;
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                if let Err(error) = run_embedded(handle).await {
                    eprintln!("ChaoBot 内嵌服务未启动或已停止：{error}");
                }
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            // PRD: Closing main window minimizes to system tray instead of quitting daemon UI
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running ChaoBot Tauri application");
}
