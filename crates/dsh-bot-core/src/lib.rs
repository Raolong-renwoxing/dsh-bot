pub mod bots;
pub mod config;
pub mod dsh;
pub mod fs_util;
pub mod gateway;
pub mod mcp;
pub mod memory;
pub mod schedule;
pub mod wecom;

pub fn core_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
