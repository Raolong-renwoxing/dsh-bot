mod commands;
mod tray;

use std::sync::Arc;
use tauri::{Emitter, Manager, WindowEvent};
use tokio::sync::broadcast;

use dsh_bot_core::gateway::{GatewayEvent, GatewayService};
use dsh_bot_core::mcp::start_mcp_server;

pub struct AppState {
    pub gw: Arc<GatewayService>,
}

fn install_panic_logger() {
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let log_path = dsh_bot_core::fs_util::resolve_data_dir().join("crash.log");
        if let Some(parent) = log_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let loc = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown".into());
        let msg = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "non-string panic payload".into()
        };
        let line = format!("[{ts}] panic at {loc}: {msg}\n");
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
        {
            use std::io::Write;
            let _ = file.write_all(line.as_bytes());
        }
        prev_hook(info);
    }));
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    install_panic_logger();

    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "dsh_bot_core=info,dsh_bot_desktop=info".into()),
        )
        .try_init();

    let gw = GatewayService::new(None).expect("failed to initialize DSH Bot GatewayService");
    let gw_setup = gw.clone();
    let gw_close = gw.clone();

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .manage(AppState { gw })
        .setup(move |app| {
            tray::setup_tray(app.handle())?;

            let app_handle = app.handle().clone();
            let mut rx = gw_setup.subscribe_events();
            tauri::async_runtime::spawn(async move {
                loop {
                    match rx.recv().await {
                        Ok(GatewayEvent::StateChanged { reason }) => {
                            let _ = app_handle.emit("dsh-bot://state-changed", reason);
                        }
                        Ok(GatewayEvent::DshLog { line }) => {
                            let _ = app_handle.emit("dsh-bot://dsh-log", line);
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            });

            let gw_boot = gw_setup.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(err) = start_mcp_server(gw_boot.clone()).await {
                    tracing::error!("[dsh-bot] failed to start MCP server: {err}");
                }
                if let Err(err) = gw_boot.start().await {
                    tracing::error!("[dsh-bot] failed to start GatewayService: {err}");
                }
            });

            Ok(())
        })
        .on_window_event(move |window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let minimize = tauri::async_runtime::block_on(async {
                    gw_close.config.read().await.dsh.minimize_to_tray
                });
                if minimize {
                    api.prevent_close();
                    let _ = window.hide();
                } else {
                    let gw_stop = gw_close.clone();
                    tauri::async_runtime::block_on(async move {
                        gw_stop.stop().await;
                    });
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::start_window_drag,
            commands::get_overview,
            commands::agent_sessions,
            commands::list_tasks,
            commands::get_task_detail,
            commands::task_action,
            commands::agent_models,
            commands::send_desktop_message,
            commands::desktop_sessions,
            commands::desktop_skills,
            commands::desktop_session_action,
            commands::cancel_desktop_message,
            commands::resolve_route_confirmation,
            commands::get_dsh_status,
            commands::get_dsh_config,
            commands::update_dsh_config,
            commands::connect_dsh,
            commands::disconnect_dsh,
            commands::start_managed_dsh,
            commands::stop_managed_dsh,
            commands::register_mcp_in_dsh,
            commands::get_dsh_logs,
            commands::get_mcp_status,
            commands::list_channels,
            commands::upsert_channel,
            commands::delete_channel,
            commands::reconnect_channel,
            commands::test_send_channel,
            commands::start_wecom_qr,
            commands::poll_wecom_qr,
            commands::import_legacy_channels,
            commands::list_bots,
            commands::save_bot,
            commands::delete_bot,
            commands::read_bot_soul,
            commands::write_bot_soul,
            commands::list_memories,
            commands::read_memory,
            commands::write_memory,
            commands::delete_memory,
            commands::search_memories,
            commands::list_schedules,
            commands::create_schedule,
            commands::edit_schedule,
            commands::run_schedule,
            commands::delete_schedule,
            commands::get_translator_config,
            commands::update_translator_config,
            commands::test_translator_config,
            commands::get_policy,
            commands::update_policy,
            commands::list_audit_logs,
            commands::list_catalogs,
            commands::list_directory,
        ])
        .build(tauri::generate_context!())
        .expect("error while building DSH Bot desktop application")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                if let Some(state) = app.try_state::<AppState>() {
                    let gw = state.gw.clone();
                    tauri::async_runtime::block_on(async move {
                        gw.stop().await;
                    });
                }
            }
        });
}
