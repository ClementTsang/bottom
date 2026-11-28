//! macOS-specific valid config tests.

#[cfg(feature = "default")]
use crate::util::run_and_kill_cfg;

#[cfg(feature = "default")]
#[test]
fn test_proc_columns_all_features_macos() {
    run_and_kill_cfg("./tests/valid_configs/os_specific/proc_columns_all_features_macos.toml");
}
