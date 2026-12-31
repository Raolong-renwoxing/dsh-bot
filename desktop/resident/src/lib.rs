mod backend;

pub use backend::models::{task_display_state, TaskDisplayState, TaskStatusTone};

#[cfg(all(windows, feature = "desktop"))]
mod resident;

#[cfg(all(windows, feature = "desktop"))]
pub use resident::run;

#[cfg(feature = "headless")]
pub use backend::run as run_core;
