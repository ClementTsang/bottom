//! OS-specific process-killing techniques.

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::kill_process_given_pid;

#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "windows")]
pub(crate) use windows::{get_process_creation_time, kill_process_given_pid};
