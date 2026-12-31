mod approval;
pub mod dsh_bridge;
mod dsh_receipts;
mod execution;
mod history;
mod mobile;
pub mod llm;
pub mod models;
#[cfg(any(feature = "desktop", test))]
pub(crate) mod notifications;
mod question_form;
mod questions;
pub mod risk;
pub mod routing;
pub mod server;
pub mod state;
pub mod tools;
mod wecom;

pub(crate) async fn prepare(
    data_dir: Option<std::path::PathBuf>,
) -> Result<(tokio::net::TcpListener, std::sync::Arc<state::BackendState>), String> {
    // Reserve the endpoint before opening the state directory or recovering jobs.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:8787")
        .await
        .map_err(|e| format!("无法监听 127.0.0.1:8787：{e}"))?;
    let state = state::BackendState::init_at(data_dir.unwrap_or_else(state::resolve_data_dir)).await;
    Ok((listener, state))
}

#[cfg(feature = "headless")]
pub async fn run(data_dir: Option<std::path::PathBuf>) -> Result<(), String> {
    let (listener, state) = prepare(data_dir).await?;
    server::start_loopback_server(listener, state)
        .await
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod channel_tests;
