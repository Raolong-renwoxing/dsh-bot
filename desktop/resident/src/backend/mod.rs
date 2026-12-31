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
    let server = server::start_loopback_server(listener, state);
    // The bundled app owns both ends of a private pipe. Announce readiness
    // only after reserving the loopback port, and exit when the app exits.
    if std::env::var_os("CHAOBOT_APP_PIPE").is_some() {
        let (tx, rx) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            let _ = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
            let _ = tx.send(());
        });
        println!("CHAOBOT_READY");
        tokio::select! {
            _ = rx => Ok(()),
            result = server => result.map_err(|e| e.to_string()),
        }
    } else {
        server.await.map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod channel_tests;
