use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager};

pub fn setup_tray(app: &AppHandle) -> tauri::Result<()> {
    let show_i = MenuItem::with_id(app, "show", "打开 DSH Bot 控制台", true, None::<&str>)?;
    let reconnect_i = MenuItem::with_id(app, "reconnect", "重连全部企微通道", true, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let quit_i = MenuItem::with_id(app, "quit", "退出 DSH Bot", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show_i, &reconnect_i, &sep, &quit_i])?;

    let mut builder = TrayIconBuilder::with_id("main-tray")
        .menu(&menu)
        .tooltip("DSH Bot — 企业微信智能多 Bot 桌面端")
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "show" => {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.show();
                    let _ = w.set_focus();
                }
            }
            "reconnect" => {
                if let Some(state) = app.try_state::<crate::AppState>() {
                    let gw = state.gw.clone();
                    tauri::async_runtime::spawn(async move {
                        let list = gw.list_channel_statuses().await;
                        for ch in list {
                            if ch.enabled {
                                if let Some(handle) = gw.get_channel(&ch.id).await {
                                    handle.force_reconnect().await;
                                }
                            }
                        }
                    });
                }
            }
            "quit" => {
                if let Some(state) = app.try_state::<crate::AppState>() {
                    let gw = state.gw.clone();
                    tauri::async_runtime::block_on(async move {
                        gw.stop().await;
                    });
                }
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let app = tray.app_handle();
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.show();
                    let _ = w.set_focus();
                }
            }
        });

    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }

    builder.build(app)?;
    Ok(())
}
