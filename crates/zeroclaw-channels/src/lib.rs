//! Channel implementations and orchestration for ChaoBot (trimmed ZeroClaw).
//! Only WeCom AI Bot WebSocket (`wecom_ws`) and local CLI (`cli`) are retained.

#![cfg_attr(not(test), deny(clippy::string_slice))]

pub mod allowlist;
pub(crate) mod identity_persist;
pub mod listing;
pub mod login_events;
pub mod login_probe;
pub mod login_relink;
pub mod orchestrator;
pub mod paced_channel;
pub mod util;

// Always-compiled core channels and utilities
pub mod cli;
pub mod link_enricher;
pub mod voice;

// Active external IM channel: WeCom AI Bot WebSocket
#[cfg(feature = "channel-wecom-ws")]
pub mod wecom_ws;
