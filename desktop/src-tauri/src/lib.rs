mod backend;

#[cfg(feature = "desktop")]
mod shell;

#[cfg(feature = "desktop")]
pub use shell::run;

#[cfg(feature = "headless")]
pub use backend::run as run_core;
