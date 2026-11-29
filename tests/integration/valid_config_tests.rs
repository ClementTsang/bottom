//! Tests config files that should be valid.

#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
mod linux_general;

#[cfg(target_os = "macos")]
mod macos;

#[cfg(any(
    all(target_arch = "x86_64", target_os = "linux"),
    all(feature = "default", target_os = "macos")
))]
#[test]
fn test_disk_space_graph() {
    crate::util::run_and_kill_cfg("./tests/valid_configs/widget/disk_space_graph.toml");
}
