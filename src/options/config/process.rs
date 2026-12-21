use serde::Deserialize;

use crate::{
    canvas::components::data_table::{SortMode, SortOrder},
    widgets::ProcColumn,
};

/// Process configuration fields.
#[derive(Clone, Debug, Default, Deserialize)]
#[cfg_attr(feature = "generate_schema", derive(schemars::JsonSchema))]
#[cfg_attr(test, serde(deny_unknown_fields), derive(PartialEq, Eq))]
pub(crate) struct ProcessesConfig {
    /// A list of process widget columns.
    #[serde(default)]
    pub columns: Vec<ProcColumn>, /* TODO: make this more composable(?) in the future, we might
                                   * need to rethink how it's done for custom widgets */

    /// The default sort column.
    #[serde(default)]
    pub default_sort: Option<ProcColumn>,

    /// The default sort order. If not set, defaults to column-specific defaults
    /// (e.g. CPU usage is descending, process names are ascending).
    #[serde(default)]
    pub(crate) sort_order: Option<SortOrder>,

    /// The default sort mode for string columns. One of "Lexical" or "Natural".
    ///
    /// Lexical is typical alphanumeric order, while natural will order numbers
    /// inside strings by their numerical value (e.g. proc10 comes after proc2).
    ///
    /// Defaults to "Lexical".
    #[serde(default)]
    pub(crate) sort_mode: Option<SortMode>,

    /// Whether to get process child threads.
    pub get_threads: Option<bool>,

    /// Hide kernel threads from being shown. Linux only.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub hide_k_threads: Option<bool>,

    /// Collapse the process tree by default when tree mode is set.
    pub tree_collapse: Option<bool>,

    /// Shows the full command name instead of the process name by default.
    pub process_command: Option<bool>,

    /// Disable the advanced kill dialog and just show the basic one with no
    /// options.
    #[cfg_attr(
        not(any(target_os = "linux", target_os = "macos", target_os = "freebsd")),
        allow(dead_code)
    )]
    pub disable_advanced_kill: Option<bool>,

    /// Defaults to showing process memory usage by value.
    pub default_memory_value: Option<bool>,

    /// Groups processes with the same name by default. No effect if `--tree` is
    /// set.
    pub default_grouped: Option<bool>,

    /// Enables regex by default while searching.
    pub regex: Option<bool>,

    /// Enables case sensitivity by default when searching.
    pub case_sensitive: Option<bool>,

    /// Enables whole-word matching by default while searching.
    pub whole_word: Option<bool>,

    /// Makes the process widget use tree mode by default.
    pub default_tree: Option<bool>,

    /// Calculates process CPU usage as a percentage of current usage rather
    /// than total usage.
    pub current_usage: Option<bool>,

    /// Show process CPU% usage without averaging over the number of CPU cores.
    pub unnormalized_cpu: Option<bool>,
}

#[cfg(test)]
mod test {
    use super::{ProcColumn, ProcessesConfig};
    use crate::widgets::ProcWidgetColumn;

    #[test]
    fn empty_column_setting() {
        let config = "";
        let generated: ProcessesConfig = toml_edit::de::from_str(config).unwrap();
        assert!(generated.columns.is_empty());
    }

    fn to_columns(columns: Vec<ProcColumn>) -> Vec<ProcWidgetColumn> {
        columns
            .iter()
            .map(ProcWidgetColumn::from)
            .collect::<Vec<_>>()
    }

    #[test]
    fn valid_process_column_config() {
        #[cfg(unix)]
        let config = r#"
            columns = ["CPU%", "PiD", "user", "MEM", "virt", "swap", "TotalMem", "total memory", "TotalVirt", "total virtual", "Tread", "T.Write", "Rps", "W/s", "tiMe", "USER", "state", "prioRity", "Nice"]
        "#;

        #[cfg(target_os = "windows")]
        let config = r#"
            columns = ["CPU%", "PiD", "user", "MEM", "virt", "swap", "TotalMem", "total memory", "TotalVirt", "total virtual", "Tread", "T.Write", "Rps", "W/s", "tiMe", "USER", "state", "prioRity"]
        "#;

        let generated: ProcessesConfig = toml_edit::de::from_str(config).unwrap();
        assert_eq!(
            to_columns(generated.columns),
            vec![
                ProcWidgetColumn::Cpu,
                ProcWidgetColumn::PidOrCount,
                ProcWidgetColumn::User,
                ProcWidgetColumn::Mem,
                ProcWidgetColumn::VirtualMem,
                ProcWidgetColumn::Swap,
                ProcWidgetColumn::TotalMem,
                ProcWidgetColumn::TotalMem,
                ProcWidgetColumn::TotalVirt,
                ProcWidgetColumn::TotalVirt,
                ProcWidgetColumn::TotalRead,
                ProcWidgetColumn::TotalWrite,
                ProcWidgetColumn::ReadPerSecond,
                ProcWidgetColumn::WritePerSecond,
                ProcWidgetColumn::Time,
                ProcWidgetColumn::User,
                ProcWidgetColumn::State,
                ProcWidgetColumn::Priority,
                #[cfg(unix)]
                ProcWidgetColumn::Nice,
            ],
        );
    }

    #[test]
    fn bad_process_column_config() {
        let config = r#"columns = ["MEM", "TWrite", "Cpuz", "read", "wps"]"#;
        toml_edit::de::from_str::<ProcessesConfig>(config).expect_err("Should error out!");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn valid_container_column_config() {
        let config = r#"columns = ["container type"]"#;
        let generated: ProcessesConfig = toml_edit::de::from_str(config).unwrap();
        assert_eq!(
            to_columns(generated.columns),
            vec![ProcWidgetColumn::Container]
        );
    }

    #[test]
    fn valid_default_sort_config() {
        let config = r#"default_sort = "mem""#;
        let generated: ProcessesConfig = toml_edit::de::from_str(config).unwrap();
        assert_eq!(generated.default_sort, Some(ProcColumn::MemPercent));

        let config = r#"default_sort = "PID""#;
        let generated: ProcessesConfig = toml_edit::de::from_str(config).unwrap();
        assert_eq!(generated.default_sort, Some(ProcColumn::Pid));

        let config = r#"default_sort = "totalmem""#;
        let generated: ProcessesConfig = toml_edit::de::from_str(config).unwrap();
        assert_eq!(generated.default_sort, Some(ProcColumn::TotalMem));

        let config = r#"default_sort = "total virtual""#;
        let generated: ProcessesConfig = toml_edit::de::from_str(config).unwrap();
        assert_eq!(generated.default_sort, Some(ProcColumn::TotalVirt));

        let config = "";
        let generated: ProcessesConfig = toml_edit::de::from_str(config).unwrap();
        assert_eq!(generated.default_sort, None);
    }

    #[test]
    fn invalid_default_sort_config() {
        let config = r#"default_sort = "soup""#;
        toml_edit::de::from_str::<ProcessesConfig>(config).expect_err("Should error out!");
    }

    #[test]
    fn valid_process_column_config_2() {
        let config = r#"columns = ["Twrite", "T.Write"]"#;
        let generated: ProcessesConfig = toml_edit::de::from_str(config).unwrap();
        assert_eq!(
            to_columns(generated.columns),
            vec![ProcWidgetColumn::TotalWrite; 2]
        );

        let config = r#"columns = ["Tread", "T.read"]"#;
        let generated: ProcessesConfig = toml_edit::de::from_str(config).unwrap();
        assert_eq!(
            to_columns(generated.columns),
            vec![ProcWidgetColumn::TotalRead; 2]
        );

        let config = r#"columns = ["read", "rps", "r/s"]"#;
        let generated: ProcessesConfig = toml_edit::de::from_str(config).unwrap();
        assert_eq!(
            to_columns(generated.columns),
            vec![ProcWidgetColumn::ReadPerSecond; 3]
        );

        let config = r#"columns = ["write", "wps", "w/s"]"#;
        let generated: ProcessesConfig = toml_edit::de::from_str(config).unwrap();
        assert_eq!(
            to_columns(generated.columns),
            vec![ProcWidgetColumn::WritePerSecond; 3]
        );
    }

    /// Test that process enum variants that are advertised in the schema are
    /// valid.
    #[cfg(feature = "generate_schema")]
    #[test]
    fn ensure_process_column_schema_is_accepted() {
        use strum::VariantArray;

        use crate::options::{Config, ProcColumn};

        for column in ProcColumn::VARIANTS {
            for &name in column.get_schema_names() {
                let config = format!("[processes]\ncolumns = [\"{name}\"]\n");
                toml_edit::de::from_str::<Config>(&config).unwrap_or_else(|e| {
                    panic!("schema name {name:?} was rejected:\n{e}\nconfig was:\n{config}")
                });
            }
        }
    }
}
