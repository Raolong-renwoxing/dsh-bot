mod backend;

use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager, WindowEvent,
};
use tauri_plugin_notification::NotificationExt;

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
        if let Some(session_id) = target_session {
            if let Ok(encoded) = serde_json::to_string(session_id) {
                let script = format!(
                    "window.__CHAOBOT_OPEN_SESSION__ && window.__CHAOBOT_OPEN_SESSION__({encoded});"
                );
                let _ = window.eval(&script);
            }
        }
    }
}

#[tauri::command]
fn notify_user(
    app: AppHandle,
    title: String,
    body: String,
    session_id: Option<String>,
    _kind: Option<String>,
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
                let _ = window.eval(&format!("window.__CHAOBOT_LAST_NOTIFY_SESSION__ = {encoded};"));
            }
        }
    }
    Ok(())
}

#[tauri::command]
fn update_tray_summary(
    app: AppHandle,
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

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .invoke_handler(tauri::generate_handler![notify_user, update_tray_summary])
        .setup(|app| {
            // Boot embedded loopback backend (127.0.0.1:8787) automatically in-process
            backend::spawn_embedded_backend();

            if let Some(window) = app.get_webview_window("main") {
                apply_restrained_window_corners(&window);
            }

            let show_item = MenuItem::with_id(app, "show", "打开 ChaoBot 主窗口", true, None::<&str>)?;
            let approvals_item =
                MenuItem::with_id(app, "approvals", "直达待审批会话", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "quit", "退出 ChaoBot", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show_item, &approvals_item, &quit_item])?;

            let mut tray_builder = TrayIconBuilder::with_id(TRAY_ID)
                .menu(&menu)
                .tooltip("ChaoBot — 本地 AI 工程主管")
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "show" => reveal_main_window(app, None),
                    "approvals" => reveal_main_window(app, Some("chaobot")),
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        reveal_main_window(tray.app_handle(), None);
                    }
                });

            if let Some(icon) = app.default_window_icon().cloned() {
                tray_builder = tray_builder.icon(icon);
            }

            tray_builder.build(app)?;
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
