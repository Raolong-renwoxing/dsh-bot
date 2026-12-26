mod approval;
pub mod dsh_bridge;
mod dsh_receipts;
mod execution;
pub mod llm;
pub mod models;
mod question_form;
mod questions;
pub mod risk;
pub mod routing;
pub mod server;
pub mod state;
pub mod tools;
mod wecom;

pub fn spawn_embedded_backend() {
    tauri::async_runtime::spawn(async {
        let app_state = state::BackendState::init().await;
        server::start_loopback_server(app_state).await;
    });
}

#[cfg(test)]
mod channel_tests;
