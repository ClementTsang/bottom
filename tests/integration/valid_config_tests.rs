//! Tests config files that should be valid.

#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
mod linux_general;

#[cfg(target_os = "macos")]
mod macos;
