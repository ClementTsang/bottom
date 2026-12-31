pub mod data;
pub mod filter;
pub mod layout_manager;
pub mod states;

use std::time::Instant;

use data::*;
use filter::*;
use layout_manager::*;
use rustc_hash::FxHashMap as HashMap;
pub use states::*;

use crate::{
    canvas::{
        components::{
            data_table::{SortMode, SortOrder},
            time_series::LegendPosition,
        },
        dialogs::{command_dialog::CommandDialogState, process_kill_dialog::ProcessKillDialog},
    },
    collection::processes::ProcessDataRequestKind,
    components::time_series::TimeseriesState,
    constants,
    options::config::{cpu::CpuLegendPosition, flags::TableGap},
    utils::data_units::DataUnit,
    widgets::{
        DiskWidgetColumn, ProcWidgetColumn, ProcWidgetMode, TempWidgetColumn, TreeCollapsed,
    },
};

#[derive(Debug, Clone, Eq, PartialEq, Default, Copy)]
pub enum AxisScaling {
    #[default]
    Log,
    Linear,
}

/// AppConfigFields is meant to cover basic fields that would normally be set
/// by config files or launch options.
///
/// TODO: Clean this up, we probably don't need to have this duplicated.
#[derive(Debug, Default)]
#[cfg_attr(test, derive(PartialEq, Eq))]
pub struct AppConfigFields {
    pub update_rate: u64,
    pub temperature_type: TemperatureType,
    pub use_dot: bool,
    pub cpu_legend_position: CpuLegendPosition,
    pub show_average_cpu: bool, // TODO: Unify this in CPU options
    pub show_cpu_decimal: bool,
    pub use_current_cpu_total: bool,
    pub unnormalized_cpu: bool,
    pub process_data_request_kind: ProcessDataRequestKind,
    pub highlight_containers: bool,
    pub use_basic_mode: bool,
    pub default_time_value: u64,
    pub time_interval: u64,
    pub hide_time: bool,
    pub autohide_time: bool,
    pub use_old_network_legend: bool,
    pub table_gap: TableGap,
    pub disable_click: bool,
    pub disable_keys: bool,
    pub enable_gpu: bool,
    pub mem_short_gpu_names: bool,
    pub enable_cache_memory: bool,
    pub show_table_scroll_position: bool,
    pub show_table_scroll_bar: bool,
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd"))]
    pub is_advanced_kill: bool,
    pub is_read_only: bool,
    #[cfg(target_os = "linux")]
    pub get_threads: bool,
    #[cfg(target_os = "linux")]
    pub hide_k_threads: bool,
    #[cfg(feature = "zfs")]
    pub free_arc: bool,
    pub memory_legend_position: Option<LegendPosition>,
    // TODO: Remove these, move network details state-side.
    pub network_unit_type: DataUnit,
    pub network_legend_position: Option<LegendPosition>,
    pub network_scale_type: AxisScaling,
    pub network_use_binary_prefix: bool,
    pub network_show_packets: bool,
    pub network_start_zeroed: bool,
    pub retention_ms: u64,
    pub dedicated_average_row: bool,
    pub default_tree_collapse: bool,
    pub default_temp_sort_column: Option<TempWidgetColumn>,
    pub default_temp_sort_order: SortOrder,
    pub default_temp_sort_mode: SortMode,
    pub default_disk_sort_column: Option<DiskWidgetColumn>,
    pub default_disk_sort_order: SortOrder,
    pub default_disk_sort_mode: SortMode,
    pub temperature_legend_position: Option<LegendPosition>,
    pub disk_io_legend_position: Option<LegendPosition>,
    pub disk_show_unmounted: bool,
    pub disk_use_binary_prefix: bool,
    pub disk_io_graph_show_unmounted: bool,
    #[cfg(feature = "gpu")]
    pub gpu_usage_legend_position: Option<LegendPosition>,
    #[cfg(feature = "gpu")]
    pub gpu_usage_short_names: bool,
}

/// For filtering out information
#[derive(Debug, Clone, Default)]
pub struct DataFilters {
    pub disk_filter: Option<Filter>,
    pub mount_filter: Option<Filter>,
    pub temp_filter: Option<Filter>,
    pub temp_graph_filter: Option<Filter>,
    pub disk_io_graph_filter: Option<Filter>,
    pub net_filter: Option<Filter>,
}

/// A text field that character keys are typed into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextField {
    ProcSearch,
    HelpSearch,
}

#[derive(Clone, Copy)]
pub struct TerminalFeatures {
    pub bracketed_paste_enabled: bool,
    pub mouse_capture_enabled: bool,
    pub custom_name_enabled: bool,
    pub kitty_keyboard_enabled: bool,
}

impl Default for TerminalFeatures {
    fn default() -> Self {
        Self {
            bracketed_paste_enabled: true,
            mouse_capture_enabled: true,
            custom_name_enabled: false,
            kitty_keyboard_enabled: false,
        }
    }
}

pub struct App {
    awaiting_second_char: bool,
    second_char: Option<char>,
    pub data_store: DataStore,
    last_key_press: Instant,
    pub(crate) process_kill_dialog: ProcessKillDialog,
    pub(crate) command_dialog: CommandDialogState,
    pub help_dialog_state: AppHelpDialogState,
    pub is_expanded: bool,
    pub is_force_redraw: bool,
    pub is_determining_widget_boundary: bool,
    pub basic_mode_use_percent: bool,
    pub states: AppWidgetStates,
    pub app_config_fields: AppConfigFields,
    pub widget_map: HashMap<u64, BottomWidget>,
    pub current_widget: BottomWidget,
    pub used_widgets: UsedWidgets,
    pub filters: DataFilters,
    pub terminal_features: TerminalFeatures,
}

impl App {
    /// Create a new [`App`].
    pub fn new(
        app_config_fields: AppConfigFields, states: AppWidgetStates,
        widget_map: HashMap<u64, BottomWidget>, current_widget: BottomWidget,
        used_widgets: UsedWidgets, filters: DataFilters, is_expanded: bool,
    ) -> Self {
        let mut data_store = DataStore::new(used_widgets);
        data_store.set_filters(filters.clone());

        Self {
            awaiting_second_char: false,
            second_char: None,
            data_store,
            last_key_press: Instant::now(),
            process_kill_dialog: ProcessKillDialog::default(),
            command_dialog: CommandDialogState::default(),
            help_dialog_state: AppHelpDialogState::default(),
            is_expanded,
            is_force_redraw: false,
            is_determining_widget_boundary: false,
            basic_mode_use_percent: false,
            states,
            app_config_fields,
            widget_map,
            current_widget,
            used_widgets,
            filters,
            terminal_features: TerminalFeatures::default(),
        }
    }

    /// Update the data in the [`App`].
    pub fn update_data(&mut self) {
        let data_source = self.data_store.get_data();

        // FIXME: (points_rework_v1) maybe separate PR but would it make more
        // sense to store references of data? Would it also make more
        // sense to move the "data set" step to the draw step, and make
        // it only set if force update is set here?
        for proc in self.states.proc_state.widget_states.values_mut() {
            if proc.force_update_data {
                proc.set_table_data(data_source);
            }
        }

        for temp in self.states.temp_state.widget_states.values_mut() {
            if temp.force_update_data {
                temp.set_table_data(&data_source.temp_data);
            }
        }

        for cpu in self.states.cpu_state.widget_states.values_mut() {
            if cpu.force_update_data {
                cpu.set_legend_data(&data_source.cpu_harvest);
            }
        }

        for disk in self.states.disk_state.widget_states.values_mut() {
            if disk.force_update_data {
                disk.set_table_data(data_source);
            }
        }
    }

    pub fn reset(&mut self) {
        // Reset multi
        self.reset_multi_tap_keys();

        // Reset dialog state
        self.help_dialog_state.is_showing_help = false;
        self.process_kill_dialog.reset();
        self.command_dialog.close();

        // Close all searches and reset it
        self.states
            .proc_state
            .widget_states
            .values_mut()
            .for_each(|state| {
                state.proc_search.search_state.reset();
            });

        self.data_store.reset();

        // Reset zoom.
        // TODO: Make this suck less... should just make it so that calling
        // reset fixes this all (including above too).
        for widget_state in self.states.cpu_state.widget_states.values_mut() {
            widget_state.graph.state_mut().reset_zoom();
        }

        for widget_state in self.states.mem_state.widget_states.values_mut() {
            widget_state.graph.state_mut().reset_zoom();
        }

        for widget_state in self.states.net_state.widget_states.values_mut() {
            widget_state.graph.state_mut().reset_zoom();
        }

        for widget_state in self.states.temp_graph_state.widget_states.values_mut() {
            widget_state.graph.state_mut().reset_zoom();
        }

        #[cfg(feature = "gpu")]
        {
            for widget_state in self.states.gpu_graph_state.widget_states.values_mut() {
                widget_state.graph.state_mut().reset_zoom();
            }
        }
    }

    pub fn should_get_widget_bounds(&self) -> bool {
        self.is_force_redraw || self.is_determining_widget_boundary
    }

    pub fn on_esc(&mut self) {
        self.reset_multi_tap_keys();

        if self.command_dialog.is_open() {
            self.command_dialog.close();
            self.is_force_redraw = true;
        } else if self.process_kill_dialog.is_open() {
            self.process_kill_dialog.on_esc();
            self.is_force_redraw = true;
        } else if self.help_dialog_state.is_showing_help {
            if self.help_dialog_state.is_searching() {
                self.help_dialog_state.close_search();
                self.is_force_redraw = true;
            } else {
                self.help_dialog_state.is_showing_help = false;
                self.help_dialog_state.scroll_state.current_scroll_index = 0;
                self.is_force_redraw = true;
            }
        } else {
            match self.current_widget.widget_type {
                BottomWidgetType::Proc => {
                    if let Some(pws) = self
                        .states
                        .proc_state
                        .get_mut_widget_state(self.current_widget.widget_id)
                        && (pws.is_search_enabled() || pws.is_sort_open)
                    {
                        pws.proc_search.search_state.is_enabled = false;
                        pws.is_sort_open = false;
                        self.is_force_redraw = true;
                        return;
                    }
                }
                BottomWidgetType::ProcSearch => {
                    if let Some(pws) = self
                        .states
                        .proc_state
                        .get_mut_widget_state(self.current_widget.widget_id - 1)
                        && pws.is_search_enabled()
                    {
                        pws.proc_search.search_state.is_enabled = false;
                        self.move_widget_selection(&WidgetDirection::Up);
                        self.is_force_redraw = true;
                        return;
                    }
                }
                BottomWidgetType::ProcSort => {
                    if let Some(pws) = self
                        .states
                        .proc_state
                        .get_mut_widget_state(self.current_widget.widget_id - 2)
                        && pws.is_sort_open
                    {
                        pws.is_sort_open = false;
                        self.move_widget_selection(&WidgetDirection::Right);
                        self.is_force_redraw = true;
                        return;
                    }
                }
                _ => {}
            }

            if self.is_expanded {
                self.is_expanded = false;
                self.is_force_redraw = true;
            }
        }
    }

    pub fn is_in_search_widget(&self) -> bool {
        matches!(
            self.current_widget.widget_type,
            BottomWidgetType::ProcSearch
        )
    }

    /// The current text field if we are currently in a text field; if not,
    /// returns [`None`].
    pub fn current_text_field(&self) -> Option<TextField> {
        if !self.ignore_normal_keybinds()
            && self.is_in_search_widget()
            && self
                .states
                .proc_state
                .get_widget_state(self.current_widget.widget_id - 1)
                .is_some_and(|state| state.is_search_enabled())
        {
            Some(TextField::ProcSearch)
        } else if !self.command_dialog.is_open() && self.help_dialog_state.is_help_searching() {
            Some(TextField::HelpSearch)
        } else {
            None
        }
    }

    /// Whether we are currently inside a text field.
    pub fn is_in_text_field(&self) -> bool {
        self.current_text_field().is_some()
    }

    fn reset_multi_tap_keys(&mut self) {
        self.awaiting_second_char = false;
        self.second_char = None;
    }

    fn is_in_dialog(&self) -> bool {
        self.command_dialog.is_open()
            || self.help_dialog_state.is_showing_help
            || self.process_kill_dialog.is_open()
    }

    fn ignore_normal_keybinds(&self) -> bool {
        self.is_in_dialog()
    }

    pub fn on_tab(&mut self) {
        // Allow usage whilst only in processes

        if !self.ignore_normal_keybinds()
            && let BottomWidgetType::Proc = self.current_widget.widget_type
            && let Some(proc_widget_state) = self
                .states
                .proc_state
                .get_mut_widget_state(self.current_widget.widget_id)
        {
            proc_widget_state.toggle_tab();
        }
    }

    pub fn on_slash(&mut self) {
        if !self.ignore_normal_keybinds() {
            match &self.current_widget.widget_type {
                BottomWidgetType::Proc | BottomWidgetType::ProcSort => {
                    // Toggle on
                    if let Some(proc_widget_state) = self.states.proc_state.get_mut_widget_state(
                        self.current_widget.widget_id
                            - match &self.current_widget.widget_type {
                                BottomWidgetType::ProcSort => 2,
                                _ => 0,
                            },
                    ) {
                        proc_widget_state.proc_search.search_state.is_enabled = true;
                        self.move_widget_selection(&WidgetDirection::Down);
                        self.is_force_redraw = true;
                    }
                }
                _ => {}
            }
        } else if self.help_dialog_state.is_showing_help {
            self.help_dialog_state.open_search();
            self.is_force_redraw = true;
        }
    }

    pub fn toggle_sort_menu(&mut self) {
        if self.ignore_normal_keybinds() {
            return;
        }

        let widget_id = self.current_widget.widget_id
            - match &self.current_widget.widget_type {
                BottomWidgetType::Proc => 0,
                BottomWidgetType::ProcSort => 2,
                _ => 0,
            };

        if let Some(pws) = self.states.proc_state.get_mut_widget_state(widget_id) {
            pws.is_sort_open = !pws.is_sort_open;
            pws.force_rerender = true;

            // If the sort is now open, move left. Otherwise, if the proc sort
            // was selected, force move right.
            if pws.is_sort_open {
                pws.sort_table.set_position(pws.table.sort_index());
                self.move_widget_selection(&WidgetDirection::Left);
            } else if let BottomWidgetType::ProcSort = self.current_widget.widget_type {
                self.move_widget_selection(&WidgetDirection::Right);
            }
            self.is_force_redraw = true;
        }
    }

    pub fn invert_sort(&mut self) {
        match &self.current_widget.widget_type {
            BottomWidgetType::Proc | BottomWidgetType::ProcSort => {
                let widget_id = self.current_widget.widget_id
                    - match &self.current_widget.widget_type {
                        BottomWidgetType::Proc => 0,
                        BottomWidgetType::ProcSort => 2,
                        _ => 0,
                    };

                if let Some(pws) = self.states.proc_state.get_mut_widget_state(widget_id) {
                    pws.table.toggle_order();
                    pws.force_data_update();
                }
            }
            _ => {}
        }
    }

    pub fn toggle_percentages(&mut self) {
        match &self.current_widget.widget_type {
            BottomWidgetType::BasicMem => {
                self.basic_mode_use_percent = !self.basic_mode_use_percent; // Oh god this is so lazy.
            }
            BottomWidgetType::Proc => {
                if let Some(proc_widget_state) = self
                    .states
                    .proc_state
                    .widget_states
                    .get_mut(&self.current_widget.widget_id)
                {
                    proc_widget_state.toggle_mem_percentage();
                }
            }

            _ => {}
        }
    }

    pub fn toggle_ignore_case(&mut self) {
        if self.ignore_normal_keybinds() {
            return;
        }

        let is_in_search_widget = self.is_in_search_widget();
        if let Some(proc_widget_state) = self
            .states
            .proc_state
            .widget_states
            .get_mut(&(self.current_widget.widget_id - 1))
            && is_in_search_widget
            && proc_widget_state.is_search_enabled()
        {
            proc_widget_state.proc_search.search_toggle_ignore_case();
            proc_widget_state.update_query();
        }
    }

    pub fn toggle_search_whole_word(&mut self) {
        if self.ignore_normal_keybinds() {
            return;
        }

        let is_in_search_widget = self.is_in_search_widget();
        if let Some(proc_widget_state) = self
            .states
            .proc_state
            .widget_states
            .get_mut(&(self.current_widget.widget_id - 1))
            && is_in_search_widget
            && proc_widget_state.is_search_enabled()
        {
            proc_widget_state.proc_search.search_toggle_whole_word();
            proc_widget_state.update_query();
        }
    }

    pub fn toggle_search_regex(&mut self) {
        if self.ignore_normal_keybinds() {
            return;
        }

        let is_in_search_widget = self.is_in_search_widget();
        if let Some(proc_widget_state) = self
            .states
            .proc_state
            .widget_states
            .get_mut(&(self.current_widget.widget_id - 1))
            && is_in_search_widget
            && proc_widget_state.is_search_enabled()
        {
            proc_widget_state.proc_search.search_toggle_regex();
            proc_widget_state.update_query();
        }
    }

    pub fn toggle_tree_mode(&mut self) {
        if self.ignore_normal_keybinds() {
            return;
        }

        if let Some(proc_widget_state) = self
            .states
            .proc_state
            .widget_states
            .get_mut(&(self.current_widget.widget_id))
        {
            match proc_widget_state.mode {
                ProcWidgetMode::Tree { .. } => {
                    proc_widget_state.mode = ProcWidgetMode::Normal;
                    proc_widget_state.force_rerender_and_update();
                }
                ProcWidgetMode::Normal => {
                    proc_widget_state.mode = ProcWidgetMode::Tree(TreeCollapsed::new(
                        self.app_config_fields.default_tree_collapse,
                    ));
                    proc_widget_state.force_rerender_and_update();
                }
                ProcWidgetMode::Grouped => {}
            }
        }
    }

    /// One of two functions allowed to run while in a dialog...
    pub fn on_enter(&mut self) {
        if self.process_kill_dialog.is_open() {
            // Not the best way of doing things for now but works as glue.
            self.process_kill_dialog.on_enter();
        } else if self.help_dialog_state.is_help_searching() {
            self.help_dialog_state.close_search();
            self.is_force_redraw = true;
        } else if !self.is_in_dialog() {
            match self.current_widget.widget_type {
                BottomWidgetType::ProcSearch => {
                    if let Some(proc_widget_state) = self
                        .states
                        .proc_state
                        .get_mut_widget_state(self.current_widget.widget_id - 1)
                        && proc_widget_state.is_search_enabled()
                    {
                        proc_widget_state.proc_search.search_state.is_enabled = false;
                        self.move_widget_selection(&WidgetDirection::Up);
                        self.is_force_redraw = true;
                    }
                }
                BottomWidgetType::ProcSort => {
                    if let Some(proc_widget_state) = self
                        .states
                        .proc_state
                        .get_mut_widget_state(self.current_widget.widget_id - 2)
                        && proc_widget_state.is_sort_open
                    {
                        proc_widget_state.use_sort_table_value();
                        self.move_widget_selection(&WidgetDirection::Right);
                        self.is_force_redraw = true;
                    }
                }
                _ => {}
            }
        }
    }

    pub fn on_delete(&mut self) {
        if self.help_dialog_state.is_help_searching() {
            self.help_dialog_state.search_input_state.delete_at_cursor();
            self.is_force_redraw = true;
            return;
        }

        if self.ignore_normal_keybinds() {
            return;
        }

        match self.current_widget.widget_type {
            BottomWidgetType::ProcSearch => {
                let is_in_search_widget = self.is_in_search_widget();
                if let Some(proc_widget_state) = self
                    .states
                    .proc_state
                    .widget_states
                    .get_mut(&(self.current_widget.widget_id - 1))
                    && is_in_search_widget
                    && proc_widget_state.proc_search.search_state.is_enabled
                {
                    proc_widget_state
                        .proc_search
                        .search_state
                        .input_field_state
                        .delete_at_cursor();

                    proc_widget_state.update_query();
                }
            }
            BottomWidgetType::Proc => {
                self.kill_current_process();
            }
            _ => {}
        }
    }

    pub fn on_backspace(&mut self) {
        if self.help_dialog_state.is_help_searching() {
            self.help_dialog_state
                .search_input_state
                .delete_behind_cursor();
            self.is_force_redraw = true;
        } else if !self.ignore_normal_keybinds()
            && let BottomWidgetType::ProcSearch = self.current_widget.widget_type
        {
            let is_in_search_widget = self.is_in_search_widget();
            if let Some(proc_widget_state) = self
                .states
                .proc_state
                .widget_states
                .get_mut(&(self.current_widget.widget_id - 1))
                && is_in_search_widget
                && proc_widget_state.proc_search.search_state.is_enabled
            {
                proc_widget_state
                    .proc_search
                    .search_state
                    .input_field_state
                    .delete_behind_cursor();

                proc_widget_state.update_query();
            }
        }
    }

    pub fn on_up_key(&mut self) {
        if !self.is_in_dialog() {
            self.decrement_position_count();
            self.reset_multi_tap_keys();
        } else if self.command_dialog.is_open() {
            self.command_dialog.scroll_up();
            self.reset_multi_tap_keys();
        } else if self.help_dialog_state.is_showing_help {
            self.help_scroll_up();
            self.reset_multi_tap_keys();
        } else if self.process_kill_dialog.is_open() {
            self.process_kill_dialog.on_up_key();
        }
    }

    pub fn on_down_key(&mut self) {
        if !self.is_in_dialog() {
            self.increment_position_count();
            self.reset_multi_tap_keys();
        } else if self.command_dialog.is_open() {
            self.command_dialog.scroll_down();
            self.reset_multi_tap_keys();
        } else if self.help_dialog_state.is_showing_help {
            self.help_scroll_down();
            self.reset_multi_tap_keys();
        } else if self.process_kill_dialog.is_open() {
            self.process_kill_dialog.on_down_key();
        }
    }

    pub fn on_left_key(&mut self) {
        if self.help_dialog_state.is_help_searching() {
            self.help_dialog_state.search_input_state.move_left();
            return;
        }

        if !self.is_in_dialog() {
            match self.current_widget.widget_type {
                BottomWidgetType::Proc => {
                    if let Some(proc_widget_state) = self
                        .states
                        .proc_state
                        .get_mut_widget_state(self.current_widget.widget_id)
                    {
                        proc_widget_state.collapse_current_tree_branch_entry();
                    }
                }
                BottomWidgetType::ProcSearch => {
                    let is_in_search_widget = self.is_in_search_widget();
                    if let Some(proc_widget_state) = self
                        .states
                        .proc_state
                        .get_mut_widget_state(self.current_widget.widget_id - 1)
                        && is_in_search_widget
                    {
                        proc_widget_state
                            .proc_search
                            .search_state
                            .input_field_state
                            .move_left();
                    }
                }
                BottomWidgetType::Battery => {
                    #[cfg(feature = "battery")]
                    if self.data_store.get_data().battery_harvest.len() > 1
                        && let Some(battery_widget_state) = self
                            .states
                            .battery_state
                            .get_mut_widget_state(self.current_widget.widget_id)
                        && battery_widget_state.currently_selected_battery_index > 0
                    {
                        battery_widget_state.currently_selected_battery_index -= 1;
                    }
                }
                _ => {}
            }
        } else if self.process_kill_dialog.is_open() {
            self.process_kill_dialog.on_left_key();
        }
    }

    pub fn on_right_key(&mut self) {
        if self.help_dialog_state.is_help_searching() {
            self.help_dialog_state.search_input_state.move_right();
            return;
        }

        if !self.is_in_dialog() {
            match self.current_widget.widget_type {
                BottomWidgetType::Proc => {
                    if let Some(proc_widget_state) = self
                        .states
                        .proc_state
                        .get_mut_widget_state(self.current_widget.widget_id)
                    {
                        proc_widget_state.expand_current_tree_branch_entry();
                    }
                }
                BottomWidgetType::ProcSearch => {
                    let is_in_search_widget = self.is_in_search_widget();
                    if let Some(proc_widget_state) = self
                        .states
                        .proc_state
                        .get_mut_widget_state(self.current_widget.widget_id - 1)
                        && is_in_search_widget
                    {
                        proc_widget_state
                            .proc_search
                            .search_state
                            .input_field_state
                            .move_right();
                    }
                }
                BottomWidgetType::Battery => {
                    #[cfg(feature = "battery")]
                    {
                        let battery_count = self.data_store.get_data().battery_harvest.len();
                        if battery_count > 1
                            && let Some(battery_widget_state) = self
                                .states
                                .battery_state
                                .get_mut_widget_state(self.current_widget.widget_id)
                            && battery_widget_state.currently_selected_battery_index
                                < battery_count - 1
                        {
                            battery_widget_state.currently_selected_battery_index += 1;
                        }
                    }
                }
                _ => {}
            }
        } else if self.process_kill_dialog.is_open() {
            self.process_kill_dialog.on_right_key();
        }
    }

    pub fn on_space_key(&mut self) {
        if !self.is_in_dialog() {
            if self.current_widget.widget_type == BottomWidgetType::Proc
                && let Some(proc_widget_state) = self
                    .states
                    .proc_state
                    .get_mut_widget_state(self.current_widget.widget_id)
            {
                proc_widget_state.toggle_current_tree_branch_entry();
            }
        } else if self.help_dialog_state.is_help_searching() {
            self.on_char_key(' ');
        }
    }

    pub fn on_page_up(&mut self) {
        if self.command_dialog.is_open() {
            self.command_dialog.page_up();
            self.reset_multi_tap_keys();
        } else if self.process_kill_dialog.is_open() {
            self.process_kill_dialog.on_page_up();
        } else if self.help_dialog_state.is_showing_help {
            let current = &mut self.help_dialog_state.scroll_state.current_scroll_index;
            let amount = self.help_dialog_state.height;
            *current = current.saturating_sub(amount);
        } else if self.current_widget.widget_type.is_widget_table()
            && let (Some((_tlc_x, tlc_y)), Some((_brc_x, brc_y))) = (
                &self.current_widget.top_left_corner,
                &self.current_widget.bottom_right_corner,
            )
        {
            let border_offset = u16::from(self.is_drawing_border());
            let header_offset = self.header_offset(&self.current_widget);
            let height = brc_y - tlc_y - 2 * border_offset - header_offset;
            self.change_position_count(-(height as i64));
        }
    }

    pub fn on_page_down(&mut self) {
        if self.command_dialog.is_open() {
            self.command_dialog.page_down();
            self.reset_multi_tap_keys();
        } else if self.process_kill_dialog.is_open() {
            self.process_kill_dialog.on_page_down();
        } else if self.help_dialog_state.is_showing_help {
            let current = self.help_dialog_state.scroll_state.current_scroll_index;
            let amount = self.help_dialog_state.height;

            self.help_scroll_to_or_max(current + amount);
        } else if self.current_widget.widget_type.is_widget_table()
            && let (Some((_tlc_x, tlc_y)), Some((_brc_x, brc_y))) = (
                &self.current_widget.top_left_corner,
                &self.current_widget.bottom_right_corner,
            )
        {
            let border_offset = u16::from(self.is_drawing_border());
            let header_offset = self.header_offset(&self.current_widget);
            let height = brc_y - tlc_y - 2 * border_offset - header_offset;
            self.change_position_count(height as i64);
        }
    }

    pub fn scroll_half_page_up(&mut self) {
        if self.command_dialog.is_open() {
            self.command_dialog.half_page_up();
            self.reset_multi_tap_keys();
        } else if self.help_dialog_state.is_showing_help {
            let current = &mut self.help_dialog_state.scroll_state.current_scroll_index;
            let amount = self.help_dialog_state.height / 2;

            *current = current.saturating_sub(amount);
        } else if self.current_widget.widget_type.is_widget_table()
            && let (Some((_tlc_x, tlc_y)), Some((_brc_x, brc_y))) = (
                &self.current_widget.top_left_corner,
                &self.current_widget.bottom_right_corner,
            )
        {
            let border_offset = u16::from(self.is_drawing_border());
            let header_offset = self.header_offset(&self.current_widget);
            let height = brc_y - tlc_y - 2 * border_offset - header_offset;
            self.change_position_count(-(height as i64) / 2);
        }
    }

    pub fn scroll_half_page_down(&mut self) {
        if self.command_dialog.is_open() {
            self.command_dialog.half_page_down();
            self.reset_multi_tap_keys();
        } else if self.help_dialog_state.is_showing_help {
            let current = self.help_dialog_state.scroll_state.current_scroll_index;
            let amount = self.help_dialog_state.height / 2;

            self.help_scroll_to_or_max(current + amount);
        } else if self.current_widget.widget_type.is_widget_table()
            && let (Some((_tlc_x, tlc_y)), Some((_brc_x, brc_y))) = (
                &self.current_widget.top_left_corner,
                &self.current_widget.bottom_right_corner,
            )
        {
            let border_offset = u16::from(self.is_drawing_border());
            let header_offset = self.header_offset(&self.current_widget);
            let height = brc_y - tlc_y - 2 * border_offset - header_offset;
            self.change_position_count(height as i64 / 2);
        }
    }

    pub fn skip_cursor_beginning(&mut self) {
        if self.help_dialog_state.is_help_searching() {
            self.help_dialog_state
                .search_input_state
                .skip_to_beginning();
            self.is_force_redraw = true;
        } else if !self.ignore_normal_keybinds()
            && let BottomWidgetType::ProcSearch = self.current_widget.widget_type
        {
            let is_in_search_widget = self.is_in_search_widget();
            if let Some(proc_widget_state) = self
                .states
                .proc_state
                .widget_states
                .get_mut(&(self.current_widget.widget_id - 1))
                && is_in_search_widget
            {
                proc_widget_state
                    .proc_search
                    .search_state
                    .input_field_state
                    .skip_to_beginning();
            }
        }
    }

    pub fn skip_cursor_end(&mut self) {
        if self.help_dialog_state.is_help_searching() {
            self.help_dialog_state.search_input_state.skip_to_end();
            self.is_force_redraw = true;
        } else if !self.ignore_normal_keybinds()
            && let BottomWidgetType::ProcSearch = self.current_widget.widget_type
        {
            let is_in_search_widget = self.is_in_search_widget();
            if let Some(proc_widget_state) = self
                .states
                .proc_state
                .widget_states
                .get_mut(&(self.current_widget.widget_id - 1))
                && is_in_search_widget
            {
                proc_widget_state
                    .proc_search
                    .search_state
                    .input_field_state
                    .skip_to_end();
            }
        }
    }

    pub fn clear_search(&mut self) {
        if self.help_dialog_state.is_help_searching() {
            self.help_dialog_state.search_input_state = Default::default();
            self.is_force_redraw = true;
        } else if !self.ignore_normal_keybinds()
            && let BottomWidgetType::ProcSearch = self.current_widget.widget_type
            && let Some(proc_widget_state) = self
                .states
                .proc_state
                .widget_states
                .get_mut(&(self.current_widget.widget_id - 1))
        {
            proc_widget_state.clear_search();
        }
    }

    pub fn clear_previous_word(&mut self) {
        if self.help_dialog_state.is_help_searching() {
            self.help_dialog_state
                .search_input_state
                .delete_previous_word();
            self.is_force_redraw = true;
        } else if !self.ignore_normal_keybinds()
            && let BottomWidgetType::ProcSearch = self.current_widget.widget_type
            && let Some(proc_widget_state) = self
                .states
                .proc_state
                .widget_states
                .get_mut(&(self.current_widget.widget_id - 1))
        {
            proc_widget_state
                .proc_search
                .search_state
                .input_field_state
                .delete_previous_word();

            proc_widget_state.update_query();
        }
    }

    pub fn on_char_key(&mut self, caught_char: char) {
        // Skip control code chars
        if caught_char.is_control() {
            return;
        }

        const MAX_KEY_TIMEOUT_IN_MILLISECONDS: u64 = 1000;
        let now = Instant::now();
        if now.duration_since(self.last_key_press).as_millis()
            > MAX_KEY_TIMEOUT_IN_MILLISECONDS.into()
        {
            self.reset_multi_tap_keys();
        }
        self.last_key_press = now;

        match self.current_text_field() {
            Some(TextField::ProcSearch) => {
                if let Some(proc_widget_state) = self
                    .states
                    .proc_state
                    .get_mut_widget_state(self.current_widget.widget_id - 1)
                {
                    proc_widget_state
                        .proc_search
                        .search_state
                        .input_field_state
                        .insert_char(caught_char);

                    proc_widget_state.update_query();
                }

                return;
            }
            Some(TextField::HelpSearch) => {
                self.help_dialog_state
                    .search_input_state
                    .insert_char(caught_char);
                self.is_force_redraw = true;

                return;
            }
            None => {}
        }

        if !self.ignore_normal_keybinds() {
            self.handle_char(caught_char);
        } else if self.command_dialog.is_open() {
            match caught_char {
                'j' | 'k' | 'g' | 'G' => self.handle_char(caught_char),
                _ => self.reset_multi_tap_keys(),
            }
        } else if self.help_dialog_state.is_showing_help {
            // We checked the help dialog search state above.
            // TODO: When we refactor things make sure to move both things!

            match caught_char {
                '1'..='9' => {
                    let potential_index = caught_char.to_digit(10);
                    if let Some(potential_index) = potential_index {
                        let potential_index = potential_index as usize;
                        if (potential_index) < self.help_dialog_state.index_shortcuts.len() {
                            self.help_scroll_to_or_max(
                                self.help_dialog_state.index_shortcuts[potential_index],
                            );
                        }
                    }
                }
                'j' | 'k' | 'g' | 'G' => self.handle_char(caught_char),
                '/' => {
                    self.help_dialog_state.open_search();
                    self.is_force_redraw = true;
                }
                _ => {}
            }
        } else if self.process_kill_dialog.is_open() {
            self.process_kill_dialog.on_char(caught_char);
        }
    }

    /// Kill the currently selected process if we are in the process widget.
    ///
    /// TODO: This ideally gets abstracted out into a separate widget.
    pub(crate) fn kill_current_process(&mut self) {
        if self.ignore_normal_keybinds() || self.app_config_fields.is_read_only {
            return;
        }

        if let Some(pws) = self
            .states
            .proc_state
            .widget_states
            .get(&self.current_widget.widget_id)
            && let Some(current) = pws.table.current_item()
        {
            let id = current.id.to_string();
            if let Some(pids) = pws
                .id_pid_map
                .get(&id)
                .cloned()
                .or_else(|| Some(vec![current.pid]))
            {
                let current_process = (id, pids);

                let use_simple_selection = {
                    cfg_select! {
                        any(target_os = "linux", target_os = "macos", target_os = "freebsd") => {
                            !self.app_config_fields.is_advanced_kill
                        }
                        _ => true,
                    }
                };

                self.process_kill_dialog.start_process_kill(
                    current_process.0,
                    current_process.1,
                    use_simple_selection,
                );

                // TODO: I don't think most of this is needed.
                self.is_determining_widget_boundary = true;
            }
        }
    }

    // FIXME: Refactor this system...
    fn handle_char(&mut self, caught_char: char) {
        match caught_char {
            '/' => {
                self.on_slash();
            }
            'd' => {
                if let BottomWidgetType::Proc = self.current_widget.widget_type {
                    let mut is_first_d = true;
                    if let Some(second_char) = self.second_char
                        && self.awaiting_second_char
                        && second_char == 'd'
                    {
                        is_first_d = false;
                        self.awaiting_second_char = false;
                        self.second_char = None;

                        self.reset_multi_tap_keys();

                        self.kill_current_process();
                    }

                    if is_first_d {
                        self.awaiting_second_char = true;
                        self.second_char = Some('d');
                    }
                } else if let Some(disk) = self
                    .states
                    .disk_state
                    .get_mut_widget_state(self.current_widget.widget_id)
                {
                    disk.set_index(0);
                }
            }
            'g' => {
                let mut is_first_g = true;
                if let Some(second_char) = self.second_char
                    && self.awaiting_second_char
                    && second_char == 'g'
                {
                    is_first_g = false;
                    self.awaiting_second_char = false;
                    self.second_char = None;
                    self.skip_to_first();
                }

                if is_first_g {
                    self.awaiting_second_char = true;
                    self.second_char = Some('g');
                }
            }
            'G' => self.skip_to_last(),
            'k' => self.on_up_key(),
            'j' => self.on_down_key(),
            'f' => self.data_store.toggle_frozen(),
            'c' => {
                if let BottomWidgetType::Proc = self.current_widget.widget_type
                    && let Some(proc_widget_state) = self
                        .states
                        .proc_state
                        .get_mut_widget_state(self.current_widget.widget_id)
                {
                    proc_widget_state.select_column(ProcWidgetColumn::Cpu);
                } else if let BottomWidgetType::CpuLegend = self.current_widget.widget_type
                    && let Some(cpu) = self
                        .states
                        .cpu_state
                        .get_mut_widget_state(self.current_widget.widget_id - 1)
                {
                    cpu.set_index(0);
                }
            }
            'm' => {
                if let BottomWidgetType::Proc = self.current_widget.widget_type {
                    if let Some(proc_widget_state) = self
                        .states
                        .proc_state
                        .get_mut_widget_state(self.current_widget.widget_id)
                    {
                        proc_widget_state.select_column(ProcWidgetColumn::Mem);
                    }
                } else if let Some(disk) = self
                    .states
                    .disk_state
                    .get_mut_widget_state(self.current_widget.widget_id)
                {
                    disk.set_index(1);
                }
            }
            'p' => {
                if let BottomWidgetType::Proc = self.current_widget.widget_type {
                    if let Some(proc_widget_state) = self
                        .states
                        .proc_state
                        .get_mut_widget_state(self.current_widget.widget_id)
                    {
                        proc_widget_state.select_column(ProcWidgetColumn::PidOrCount);
                    }
                } else if let Some(disk) = self
                    .states
                    .disk_state
                    .get_mut_widget_state(self.current_widget.widget_id)
                {
                    disk.set_index(5);
                }
            }
            'P' => {
                if let BottomWidgetType::Proc = self.current_widget.widget_type
                    && let Some(proc_widget_state) = self
                        .states
                        .proc_state
                        .get_mut_widget_state(self.current_widget.widget_id)
                {
                    proc_widget_state.toggle_command();
                }
            }
            'n' => {
                if let BottomWidgetType::Proc = self.current_widget.widget_type {
                    if let Some(proc_widget_state) = self
                        .states
                        .proc_state
                        .get_mut_widget_state(self.current_widget.widget_id)
                    {
                        proc_widget_state.select_column(ProcWidgetColumn::ProcNameOrCommand);
                    }
                } else if let Some(disk) = self
                    .states
                    .disk_state
                    .get_mut_widget_state(self.current_widget.widget_id)
                {
                    disk.set_index(3);
                }
            }
            #[cfg(feature = "gpu")]
            'M' => {
                if let BottomWidgetType::Proc = self.current_widget.widget_type
                    && let Some(proc_widget_state) = self
                        .states
                        .proc_state
                        .get_mut_widget_state(self.current_widget.widget_id)
                {
                    proc_widget_state.select_column(ProcWidgetColumn::GpuMem);
                }
            }
            #[cfg(feature = "gpu")]
            'C' => {
                if let BottomWidgetType::Proc = self.current_widget.widget_type
                    && let Some(proc_widget_state) = self
                        .states
                        .proc_state
                        .get_mut_widget_state(self.current_widget.widget_id)
                {
                    proc_widget_state.select_column(ProcWidgetColumn::GpuUtil);
                }
            }
            '?' => {
                self.help_dialog_state.is_showing_help = true;
                self.is_force_redraw = true;
            }
            'H' | 'A' => self.move_widget_selection(&WidgetDirection::Left),
            'L' | 'D' => self.move_widget_selection(&WidgetDirection::Right),
            'K' | 'W' => self.move_widget_selection(&WidgetDirection::Up),
            'J' | 'S' => self.move_widget_selection(&WidgetDirection::Down),
            't' => {
                if let BottomWidgetType::Proc = self.current_widget.widget_type {
                    self.toggle_tree_mode()
                } else if let Some(temp) = self
                    .states
                    .temp_state
                    .get_mut_widget_state(self.current_widget.widget_id)
                {
                    temp.table.set_sort_index(1);
                    temp.force_data_update();
                } else if let Some(disk) = self
                    .states
                    .disk_state
                    .get_mut_widget_state(self.current_widget.widget_id)
                {
                    disk.set_index(4);
                }
            }
            '+' => self.on_plus(),
            '-' => self.on_minus(),
            '=' => self.reset_zoom(),
            'e' => self.toggle_expand_widget(),
            's' => {
                if let BottomWidgetType::Proc = self.current_widget.widget_type {
                    self.toggle_sort_menu()
                } else if let Some(temp) = self
                    .states
                    .temp_state
                    .get_mut_widget_state(self.current_widget.widget_id)
                {
                    temp.table.set_sort_index(0);
                    temp.force_data_update();
                    self.is_force_redraw = true;
                }
            }
            'u' => {
                if let BottomWidgetType::CpuLegend = self.current_widget.widget_type
                    && let Some(cpu) = self
                        .states
                        .cpu_state
                        .get_mut_widget_state(self.current_widget.widget_id - 1)
                {
                    cpu.set_index(1);
                } else if let Some(disk) = self
                    .states
                    .disk_state
                    .get_mut_widget_state(self.current_widget.widget_id)
                {
                    disk.set_index(2);
                }
            }
            'r' => {
                if let Some(disk) = self
                    .states
                    .disk_state
                    .get_mut_widget_state(self.current_widget.widget_id)
                {
                    disk.set_index(6);
                }
            }
            'w' => {
                if let BottomWidgetType::Proc = self.current_widget.widget_type
                    && let Some(state) = self
                        .states
                        .proc_state
                        .get_widget_state(self.current_widget.widget_id)
                    && let Some(selected) = state.table.current_item()
                {
                    if matches!(state.mode, ProcWidgetMode::Grouped) {
                        self.command_dialog = CommandDialogState::grouped();
                        self.is_force_redraw = true;
                    } else if let Some(process) = self
                        .data_store
                        .get_data()
                        .process_data
                        .process_harvest
                        .get(&selected.pid)
                        && !process.command.is_empty()
                    {
                        self.command_dialog =
                            CommandDialogState::command(selected.pid, process.command.clone());
                        self.is_force_redraw = true;
                    }
                } else if let Some(disk) = self
                    .states
                    .disk_state
                    .get_mut_widget_state(self.current_widget.widget_id)
                {
                    disk.set_index(7);
                }
            }
            'I' => self.invert_sort(),
            '%' => self.toggle_percentages(),
            #[cfg(target_os = "linux")]
            'z' => {
                if let BottomWidgetType::Proc = self.current_widget.widget_type
                    && let Some(proc_widget_state) = self
                        .states
                        .proc_state
                        .widget_states
                        .get_mut(&self.current_widget.widget_id)
                {
                    proc_widget_state.toggle_k_thread();
                }
            }
            _ => {}
        }

        if let Some(second_char) = self.second_char
            && self.awaiting_second_char
            && caught_char != second_char
        {
            self.awaiting_second_char = false;
        }
    }

    fn toggle_expand_widget(&mut self) {
        if self.is_expanded {
            self.is_expanded = false;
            self.is_force_redraw = true;
        } else {
            self.expand_widget();
        }
    }

    fn expand_widget(&mut self) {
        // TODO: [BASIC] Expansion in basic mode.
        if !self.ignore_normal_keybinds() && !self.app_config_fields.use_basic_mode {
            // Pop-out mode.  We ignore if in process search.

            match self.current_widget.widget_type {
                BottomWidgetType::ProcSearch => {}
                _ => {
                    self.is_expanded = true;
                    self.is_force_redraw = true;
                }
            }
        }
    }

    pub fn move_widget_selection(&mut self, direction: &WidgetDirection) {
        // Since we only want to call reset once, we do it like this to avoid
        // redundant calls on recursion.
        self.move_widget_selection_logic(direction);
        self.reset_multi_tap_keys();
    }

    fn move_widget_selection_logic(&mut self, direction: &WidgetDirection) {
        // The actual logic for widget movement.

        // We follow these following steps:
        // 1. Send a movement signal in `direction`.
        // 2. Check if this new widget we've landed on is hidden.  If not, halt.
        // 3. If it hidden, loop and either send:
        //    - A signal equal to the current direction, if it is opposite of
        //      the reflection.
        //    - Reflection direction.

        if !self.ignore_normal_keybinds() && !self.is_expanded {
            if let Some(new_widget_id) = &(match direction {
                WidgetDirection::Left => self.current_widget.left_neighbour,
                WidgetDirection::Right => self.current_widget.right_neighbour,
                WidgetDirection::Up => self.current_widget.up_neighbour,
                WidgetDirection::Down => self.current_widget.down_neighbour,
            }) && let Some(new_widget) = self.widget_map.get(new_widget_id)
            {
                match &new_widget.widget_type {
                    BottomWidgetType::Temp
                    | BottomWidgetType::Proc
                    | BottomWidgetType::ProcSort
                    | BottomWidgetType::Disk
                    | BottomWidgetType::Battery
                        if self.states.basic_table_widget_state.is_some()
                            && (*direction == WidgetDirection::Left
                                || *direction == WidgetDirection::Right) =>
                    {
                        // Gotta do this for the sort widget
                        if let BottomWidgetType::ProcSort = new_widget.widget_type {
                            if let Some(proc_widget_state) = self
                                .states
                                .proc_state
                                .widget_states
                                .get(&(new_widget_id - 2))
                            {
                                if proc_widget_state.is_sort_open {
                                    self.current_widget = new_widget.clone();
                                } else if let Some(next_new_widget_id) = match direction {
                                    WidgetDirection::Left => new_widget.left_neighbour,
                                    _ => new_widget.right_neighbour,
                                } && let Some(next_new_widget) =
                                    self.widget_map.get(&next_new_widget_id)
                                {
                                    self.current_widget = next_new_widget.clone();
                                }
                            }
                        } else {
                            self.current_widget = new_widget.clone();
                        }

                        if let Some(basic_table_widget_state) =
                            &mut self.states.basic_table_widget_state
                        {
                            basic_table_widget_state.currently_displayed_widget_id =
                                self.current_widget.widget_id;
                            basic_table_widget_state.currently_displayed_widget_type =
                                self.current_widget.widget_type.clone();
                        }

                        // And let's not forget:
                        self.is_determining_widget_boundary = true;
                    }
                    BottomWidgetType::BasicTables => {
                        match &direction {
                            WidgetDirection::Up => {
                                // Note this case would fail if it moved up into
                                // a hidden
                                // widget, but it's for basic so whatever, it's
                                // all hard-coded
                                // right now anyways...
                                if let Some(next_new_widget_id) = new_widget.up_neighbour
                                    && let Some(next_new_widget) =
                                        self.widget_map.get(&next_new_widget_id)
                                {
                                    self.current_widget = next_new_widget.clone();
                                }
                            }
                            WidgetDirection::Down => {
                                // Assuming we're in basic mode (BasicTables),
                                // then
                                // we want to move DOWN to the currently shown
                                // widget.
                                if let Some(basic_table_widget_state) =
                                    &mut self.states.basic_table_widget_state
                                {
                                    // We also want to move towards Proc if we
                                    // had set it to
                                    // ProcSort.
                                    if let BottomWidgetType::ProcSort =
                                        basic_table_widget_state.currently_displayed_widget_type
                                    {
                                        basic_table_widget_state.currently_displayed_widget_type =
                                            BottomWidgetType::Proc;
                                        basic_table_widget_state.currently_displayed_widget_id -= 2;
                                    }

                                    if let Some(next_new_widget) = self.widget_map.get(
                                        &basic_table_widget_state.currently_displayed_widget_id,
                                    ) {
                                        self.current_widget = next_new_widget.clone();
                                    }
                                }
                            }
                            _ => self.current_widget = new_widget.clone(),
                        }
                    }
                    _ if new_widget.parent_reflector.is_some() => {
                        // It may be hidden...
                        if let Some((parent_direction, offset)) = &new_widget.parent_reflector {
                            if direction.is_opposite(parent_direction) {
                                // Keep going in the current direction if
                                // hidden...
                                // unless we hit a wall of sorts.
                                let option_next_neighbour_id = match &direction {
                                    WidgetDirection::Left => new_widget.left_neighbour,
                                    WidgetDirection::Right => new_widget.right_neighbour,
                                    WidgetDirection::Up => new_widget.up_neighbour,
                                    WidgetDirection::Down => new_widget.down_neighbour,
                                };
                                match &new_widget.widget_type {
                                    BottomWidgetType::CpuLegend => {
                                        if let Some(cpu_widget_state) = self
                                            .states
                                            .cpu_state
                                            .widget_states
                                            .get(&(new_widget_id - *offset))
                                        {
                                            if cpu_widget_state.is_legend_hidden {
                                                if let Some(next_neighbour_id) =
                                                    option_next_neighbour_id
                                                    && let Some(next_neighbour_widget) =
                                                        self.widget_map.get(&next_neighbour_id)
                                                {
                                                    self.current_widget =
                                                        next_neighbour_widget.clone();
                                                }
                                            } else {
                                                self.current_widget = new_widget.clone();
                                            }
                                        }
                                    }
                                    BottomWidgetType::ProcSearch | BottomWidgetType::ProcSort => {
                                        if let Some(proc_widget_state) = self
                                            .states
                                            .proc_state
                                            .widget_states
                                            .get(&(new_widget_id - *offset))
                                        {
                                            match &new_widget.widget_type {
                                                BottomWidgetType::ProcSearch =>
                                                {
                                                    #[allow(clippy::collapsible_match)]
                                                    if !proc_widget_state.is_search_enabled() {
                                                        if let Some(next_neighbour_id) =
                                                            option_next_neighbour_id
                                                            && let Some(next_neighbour_widget) =
                                                                self.widget_map
                                                                    .get(&next_neighbour_id)
                                                        {
                                                            self.current_widget =
                                                                next_neighbour_widget.clone();
                                                        }
                                                    } else {
                                                        self.current_widget = new_widget.clone();
                                                    }
                                                }
                                                BottomWidgetType::ProcSort => {
                                                    #[allow(clippy::collapsible_match)]
                                                    if !proc_widget_state.is_sort_open {
                                                        if let Some(next_neighbour_id) =
                                                            option_next_neighbour_id
                                                            && let Some(next_neighbour_widget) =
                                                                self.widget_map
                                                                    .get(&next_neighbour_id)
                                                        {
                                                            self.current_widget =
                                                                next_neighbour_widget.clone();
                                                        }
                                                    } else {
                                                        self.current_widget = new_widget.clone();
                                                    }
                                                }
                                                _ => {
                                                    self.current_widget = new_widget.clone();
                                                }
                                            }
                                        }
                                    }
                                    _ => {
                                        self.current_widget = new_widget.clone();
                                    }
                                }
                            } else {
                                // Reflect
                                match &new_widget.widget_type {
                                    BottomWidgetType::CpuLegend => {
                                        if let Some(cpu_widget_state) = self
                                            .states
                                            .cpu_state
                                            .widget_states
                                            .get(&(new_widget_id - *offset))
                                        {
                                            if cpu_widget_state.is_legend_hidden {
                                                if let Some(parent_cpu_widget) =
                                                    self.widget_map.get(&(new_widget_id - *offset))
                                                {
                                                    self.current_widget = parent_cpu_widget.clone();
                                                }
                                            } else {
                                                self.current_widget = new_widget.clone();
                                            }
                                        }
                                    }
                                    BottomWidgetType::ProcSearch | BottomWidgetType::ProcSort => {
                                        if let Some(proc_widget_state) = self
                                            .states
                                            .proc_state
                                            .widget_states
                                            .get(&(new_widget_id - *offset))
                                        {
                                            match &new_widget.widget_type {
                                                BottomWidgetType::ProcSearch =>
                                                {
                                                    #[allow(clippy::collapsible_match)]
                                                    if !proc_widget_state.is_search_enabled() {
                                                        if let Some(parent_proc_widget) = self
                                                            .widget_map
                                                            .get(&(new_widget_id - *offset))
                                                        {
                                                            self.current_widget =
                                                                parent_proc_widget.clone();
                                                        }
                                                    } else {
                                                        self.current_widget = new_widget.clone();
                                                    }
                                                }
                                                BottomWidgetType::ProcSort => {
                                                    #[allow(clippy::collapsible_match)]
                                                    if !proc_widget_state.is_sort_open {
                                                        if let Some(parent_proc_widget) = self
                                                            .widget_map
                                                            .get(&(new_widget_id - *offset))
                                                        {
                                                            self.current_widget =
                                                                parent_proc_widget.clone();
                                                        }
                                                    } else {
                                                        self.current_widget = new_widget.clone();
                                                    }
                                                }
                                                _ => {
                                                    self.current_widget = new_widget.clone();
                                                }
                                            }
                                        }
                                    }
                                    _ => {
                                        self.current_widget = new_widget.clone();
                                    }
                                }
                            }
                        }
                    }
                    _ => {
                        // Cannot be hidden, does not special treatment.
                        self.current_widget = new_widget.clone();
                    }
                }

                let mut reflection_dir: Option<WidgetDirection> = None;
                if let Some((parent_direction, offset)) = &self.current_widget.parent_reflector {
                    match &self.current_widget.widget_type {
                        BottomWidgetType::CpuLegend => {
                            if let Some(cpu_widget_state) = self
                                .states
                                .cpu_state
                                .widget_states
                                .get(&(self.current_widget.widget_id - *offset))
                                && cpu_widget_state.is_legend_hidden
                            {
                                reflection_dir = Some(parent_direction.clone());
                            }
                        }
                        BottomWidgetType::ProcSearch | BottomWidgetType::ProcSort => {
                            if let Some(proc_widget_state) = self
                                .states
                                .proc_state
                                .widget_states
                                .get(&(self.current_widget.widget_id - *offset))
                            {
                                match &self.current_widget.widget_type {
                                    BottomWidgetType::ProcSearch
                                        if !proc_widget_state.is_search_enabled() =>
                                    {
                                        reflection_dir = Some(parent_direction.clone());
                                    }
                                    BottomWidgetType::ProcSort
                                        if !proc_widget_state.is_sort_open =>
                                    {
                                        reflection_dir = Some(parent_direction.clone());
                                    }
                                    _ => {}
                                }
                            }
                        }
                        _ => {}
                    }
                }

                if let Some(ref_dir) = &reflection_dir {
                    self.move_widget_selection_logic(ref_dir);
                }
            }
        } else {
            match direction {
                WidgetDirection::Left => self.handle_left_expanded_movement(),
                WidgetDirection::Right => self.handle_right_expanded_movement(),
                WidgetDirection::Up => {
                    if let BottomWidgetType::ProcSearch = self.current_widget.widget_type
                        && let Some(current_widget) =
                            self.widget_map.get(&self.current_widget.widget_id)
                        && let Some(new_widget_id) = current_widget.up_neighbour
                        && let Some(new_widget) = self.widget_map.get(&new_widget_id)
                    {
                        self.current_widget = new_widget.clone();
                    }
                }
                WidgetDirection::Down => match &self.current_widget.widget_type {
                    BottomWidgetType::Proc | BottomWidgetType::ProcSort => {
                        let widget_id = self.current_widget.widget_id
                            - match &self.current_widget.widget_type {
                                BottomWidgetType::ProcSort => 2,
                                _ => 0,
                            };
                        if let Some(current_widget) = self.widget_map.get(&widget_id)
                            && let Some(new_widget_id) = current_widget.down_neighbour
                            && let Some(new_widget) = self.widget_map.get(&new_widget_id)
                            && let Some(proc_widget_state) =
                                self.states.proc_state.get_widget_state(widget_id)
                            && proc_widget_state.is_search_enabled()
                        {
                            self.current_widget = new_widget.clone();
                        }
                    }
                    _ => {}
                },
            }
        }
    }

    fn handle_left_expanded_movement(&mut self) {
        if let BottomWidgetType::Proc = self.current_widget.widget_type {
            if let Some(new_widget_id) = self.current_widget.left_neighbour
                && let Some(proc_widget_state) = self
                    .states
                    .proc_state
                    .widget_states
                    .get(&self.current_widget.widget_id)
                && proc_widget_state.is_sort_open
                && let Some(proc_sort_widget) = self.widget_map.get(&new_widget_id)
            {
                self.current_widget = proc_sort_widget.clone(); // TODO: Could I remove this clone w/ static references?
            }
        } else if self.app_config_fields.cpu_legend_position == CpuLegendPosition::Left {
            if let BottomWidgetType::Cpu = self.current_widget.widget_type
                && let Some(current_widget) = self.widget_map.get(&self.current_widget.widget_id)
                && let Some(cpu_widget_state) = self
                    .states
                    .cpu_state
                    .widget_states
                    .get(&self.current_widget.widget_id)
                && !cpu_widget_state.is_legend_hidden
                && let Some(new_widget_id) = current_widget.left_neighbour
                && let Some(new_widget) = self.widget_map.get(&new_widget_id)
            {
                self.current_widget = new_widget.clone();
            }
        } else if let BottomWidgetType::CpuLegend = self.current_widget.widget_type
            && let Some(current_widget) = self.widget_map.get(&self.current_widget.widget_id)
            && let Some(new_widget_id) = current_widget.left_neighbour
            && let Some(new_widget) = self.widget_map.get(&new_widget_id)
        {
            self.current_widget = new_widget.clone();
        }
    }

    fn handle_right_expanded_movement(&mut self) {
        if let BottomWidgetType::ProcSort = self.current_widget.widget_type {
            if let Some(new_widget_id) = self.current_widget.right_neighbour
                && let Some(proc_sort_widget) = self.widget_map.get(&new_widget_id)
            {
                self.current_widget = proc_sort_widget.clone();
            }
        } else if self.app_config_fields.cpu_legend_position == CpuLegendPosition::Left {
            if let BottomWidgetType::CpuLegend = self.current_widget.widget_type
                && let Some(current_widget) = self.widget_map.get(&self.current_widget.widget_id)
                && let Some(new_widget_id) = current_widget.right_neighbour
                && let Some(new_widget) = self.widget_map.get(&new_widget_id)
            {
                self.current_widget = new_widget.clone();
            }
        } else if self.app_config_fields.cpu_legend_position == CpuLegendPosition::Right
            && let BottomWidgetType::Cpu = self.current_widget.widget_type
            && let Some(current_widget) = self.widget_map.get(&self.current_widget.widget_id)
            && let Some(cpu_widget_state) = self
                .states
                .cpu_state
                .widget_states
                .get(&self.current_widget.widget_id)
            && !cpu_widget_state.is_legend_hidden
            && let Some(new_widget_id) = current_widget.right_neighbour
            && let Some(new_widget) = self.widget_map.get(&new_widget_id)
        {
            self.current_widget = new_widget.clone();
        }
    }

    pub fn skip_to_first(&mut self) {
        if self.command_dialog.is_open() {
            self.command_dialog.scroll_to_start();
            self.reset_multi_tap_keys();
        } else if !self.ignore_normal_keybinds() {
            match self.current_widget.widget_type {
                BottomWidgetType::Proc => {
                    if let Some(proc_widget_state) = self
                        .states
                        .proc_state
                        .get_mut_widget_state(self.current_widget.widget_id)
                    {
                        proc_widget_state.table.scroll_to_first();
                    }
                }
                BottomWidgetType::ProcSort => {
                    if let Some(proc_widget_state) = self
                        .states
                        .proc_state
                        .get_mut_widget_state(self.current_widget.widget_id - 2)
                    {
                        proc_widget_state.sort_table.scroll_to_first();
                    }
                }
                BottomWidgetType::Temp => {
                    if let Some(temp_widget_state) = self
                        .states
                        .temp_state
                        .get_mut_widget_state(self.current_widget.widget_id)
                    {
                        temp_widget_state.table.scroll_to_first();
                    }
                }
                BottomWidgetType::Disk => {
                    if let Some(disk_widget_state) = self
                        .states
                        .disk_state
                        .get_mut_widget_state(self.current_widget.widget_id)
                    {
                        disk_widget_state.table.scroll_to_first();
                    }
                }
                BottomWidgetType::CpuLegend => {
                    if let Some(cpu_widget_state) = self
                        .states
                        .cpu_state
                        .get_mut_widget_state(self.current_widget.widget_id - 1)
                    {
                        cpu_widget_state.table.scroll_to_first();
                    }
                }

                _ => {}
            }
            self.reset_multi_tap_keys();
        } else if self.help_dialog_state.is_showing_help {
            self.help_dialog_state.scroll_state.current_scroll_index = 0;
        } else if self.process_kill_dialog.is_open() {
            self.process_kill_dialog.go_to_first();
        }
    }

    pub fn skip_to_last(&mut self) {
        if self.command_dialog.is_open() {
            self.command_dialog.scroll_to_end();
            self.reset_multi_tap_keys();
        } else if !self.ignore_normal_keybinds() {
            match self.current_widget.widget_type {
                BottomWidgetType::Proc => {
                    if let Some(proc_widget_state) = self
                        .states
                        .proc_state
                        .get_mut_widget_state(self.current_widget.widget_id)
                    {
                        proc_widget_state.table.scroll_to_last();
                    }
                }
                BottomWidgetType::ProcSort => {
                    if let Some(proc_widget_state) = self
                        .states
                        .proc_state
                        .get_mut_widget_state(self.current_widget.widget_id - 2)
                    {
                        proc_widget_state.sort_table.scroll_to_last();
                    }
                }
                BottomWidgetType::Temp => {
                    if let Some(temp_widget_state) = self
                        .states
                        .temp_state
                        .get_mut_widget_state(self.current_widget.widget_id)
                    {
                        temp_widget_state.table.scroll_to_last();
                    }
                }
                BottomWidgetType::Disk => {
                    if let Some(disk_widget_state) = self
                        .states
                        .disk_state
                        .get_mut_widget_state(self.current_widget.widget_id)
                        && !self.data_store.get_data().disk_harvest.is_empty()
                    {
                        disk_widget_state.table.scroll_to_last();
                    }
                }
                BottomWidgetType::CpuLegend => {
                    if let Some(cpu_widget_state) = self
                        .states
                        .cpu_state
                        .get_mut_widget_state(self.current_widget.widget_id - 1)
                    {
                        cpu_widget_state.table.scroll_to_last();
                    }
                }
                _ => {}
            }
            self.reset_multi_tap_keys();
        } else if self.help_dialog_state.is_showing_help {
            self.help_dialog_state.scroll_state.current_scroll_index =
                self.help_dialog_state.scroll_state.max_scroll_index;
        } else if self.process_kill_dialog.is_open() {
            self.process_kill_dialog.go_to_last();
        }
    }

    pub fn decrement_position_count(&mut self) {
        self.change_position_count(-1);
    }

    pub fn increment_position_count(&mut self) {
        self.change_position_count(1);
    }

    fn change_position_count(&mut self, amount: i64) {
        if !self.ignore_normal_keybinds() {
            match self.current_widget.widget_type {
                BottomWidgetType::Proc => {
                    self.change_process_position(amount);
                }
                BottomWidgetType::ProcSort => self.change_process_sort_position(amount),
                BottomWidgetType::Temp => self.change_temp_position(amount),
                BottomWidgetType::Disk => self.change_disk_position(amount),
                BottomWidgetType::CpuLegend => self.change_cpu_legend_position(amount),
                _ => {}
            }
        }
    }

    fn change_process_sort_position(&mut self, num_to_change_by: i64) {
        if let Some(proc_widget_state) = self
            .states
            .proc_state
            .get_mut_widget_state(self.current_widget.widget_id - 2)
        {
            proc_widget_state
                .sort_table
                .increment_position(num_to_change_by);
        }
    }

    fn change_cpu_legend_position(&mut self, num_to_change_by: i64) {
        if let Some(cpu_widget_state) = self
            .states
            .cpu_state
            .widget_states
            .get_mut(&(self.current_widget.widget_id - 1))
        {
            cpu_widget_state.table.increment_position(num_to_change_by);
        }
    }

    /// Returns the new position.
    fn change_process_position(&mut self, num_to_change_by: i64) -> Option<usize> {
        if let Some(proc_widget_state) = self
            .states
            .proc_state
            .get_mut_widget_state(self.current_widget.widget_id)
        {
            proc_widget_state.table.increment_position(num_to_change_by)
        } else {
            None
        }
    }

    fn change_temp_position(&mut self, num_to_change_by: i64) {
        if let Some(temp_widget_state) = self
            .states
            .temp_state
            .widget_states
            .get_mut(&self.current_widget.widget_id)
        {
            temp_widget_state.table.increment_position(num_to_change_by);
        }
    }

    fn change_disk_position(&mut self, num_to_change_by: i64) {
        if let Some(disk_widget_state) = self
            .states
            .disk_state
            .widget_states
            .get_mut(&self.current_widget.widget_id)
        {
            disk_widget_state.table.increment_position(num_to_change_by);
        }
    }

    fn help_scroll_up(&mut self) {
        if self.help_dialog_state.scroll_state.current_scroll_index > 0 {
            self.help_dialog_state.scroll_state.current_scroll_index -= 1;
        }
    }

    fn help_scroll_down(&mut self) {
        if self.help_dialog_state.scroll_state.current_scroll_index
            < self.help_dialog_state.scroll_state.max_scroll_index
        {
            self.help_dialog_state.scroll_state.current_scroll_index += 1;
        }
    }

    fn help_scroll_to_or_max(&mut self, new_position: u16) {
        if new_position <= self.help_dialog_state.scroll_state.max_scroll_index {
            self.help_dialog_state.scroll_state.current_scroll_index = new_position;
        } else {
            self.help_dialog_state.scroll_state.current_scroll_index =
                self.help_dialog_state.scroll_state.max_scroll_index;
        }
    }

    pub fn handle_scroll_up(&mut self) {
        if self.command_dialog.is_open() {
            self.command_dialog.scroll_up();
            self.reset_multi_tap_keys();
        } else if self.process_kill_dialog.is_open() {
            self.process_kill_dialog.on_scroll_up();
        } else if self.help_dialog_state.is_showing_help {
            self.help_scroll_up();
        } else if self.current_widget.widget_type.is_widget_graph() {
            self.zoom_in();
        } else if self.current_widget.widget_type.is_widget_table() {
            self.decrement_position_count();
        }
    }

    pub fn handle_scroll_down(&mut self) {
        if self.command_dialog.is_open() {
            self.command_dialog.scroll_down();
            self.reset_multi_tap_keys();
        } else if self.process_kill_dialog.is_open() {
            self.process_kill_dialog.on_scroll_down();
        } else if self.help_dialog_state.is_showing_help {
            self.help_scroll_down();
        } else if self.current_widget.widget_type.is_widget_graph() {
            self.zoom_out();
        } else if self.current_widget.widget_type.is_widget_table() {
            self.increment_position_count();
        }
    }

    fn on_plus(&mut self) {
        if let BottomWidgetType::Proc = self.current_widget.widget_type {
            // Toggle collapsing if tree
            self.toggle_collapsing_process_branch();
        } else {
            self.zoom_in();
        }
    }

    fn on_minus(&mut self) {
        if let BottomWidgetType::Proc = self.current_widget.widget_type {
            // Toggle collapsing if tree
            self.toggle_collapsing_process_branch();
        } else {
            self.zoom_out();
        }
    }

    fn toggle_collapsing_process_branch(&mut self) {
        if let Some(pws) = self
            .states
            .proc_state
            .widget_states
            .get_mut(&self.current_widget.widget_id)
        {
            pws.toggle_current_tree_branch_entry();
        }
    }

    #[inline]
    fn current_ts_state(&mut self) -> Option<&mut TimeseriesState> {
        match self.current_widget.widget_type {
            BottomWidgetType::Cpu
                if let Some(widget_state) = self
                    .states
                    .cpu_state
                    .get_mut_widget_state(self.current_widget.widget_id) =>
            {
                Some(widget_state.graph.state_mut())
            }
            BottomWidgetType::Mem
                if let Some(widget_state) = self
                    .states
                    .mem_state
                    .get_mut_widget_state(self.current_widget.widget_id) =>
            {
                Some(widget_state.graph.state_mut())
            }
            BottomWidgetType::Net
                if let Some(widget_state) = self
                    .states
                    .net_state
                    .get_mut_widget_state(self.current_widget.widget_id) =>
            {
                Some(widget_state.graph.state_mut())
            }
            BottomWidgetType::TempGraph
                if let Some(widget_state) = self
                    .states
                    .temp_graph_state
                    .get_mut_widget_state(self.current_widget.widget_id) =>
            {
                Some(widget_state.graph.state_mut())
            }
            BottomWidgetType::DiskIoGraph
                if let Some(widget_state) = self
                    .states
                    .disk_io_graph_state
                    .get_mut_widget_state(self.current_widget.widget_id) =>
            {
                Some(widget_state.graph.state_mut())
            }
            #[cfg(feature = "gpu")]
            BottomWidgetType::GpuUsageGraph
                if let Some(widget_state) = self
                    .states
                    .gpu_graph_state
                    .get_mut_widget_state(self.current_widget.widget_id) =>
            {
                Some(widget_state.graph.state_mut())
            }
            _ => None,
        }
    }

    fn zoom_out(&mut self) {
        if let Some(ts_state) = self.current_ts_state() {
            ts_state.zoom_out();
        }
    }

    fn zoom_in(&mut self) {
        if let Some(ts_state) = self.current_ts_state() {
            ts_state.zoom_in();
        }
    }

    fn reset_zoom(&mut self) {
        if let Some(ts_state) = self.current_ts_state() {
            ts_state.reset_zoom();
        }
    }

    /// Moves the mouse to the widget that was clicked on, then propagates the
    /// click down to be handled by the widget specifically.
    pub fn on_left_mouse_up(&mut self, x: u16, y: u16) {
        if self.is_in_dialog() {
            if self.process_kill_dialog.is_open() {
                self.process_kill_dialog.on_click(x, y);
            }
            return;
        }

        // Pretty dead simple - iterate through the widget map and go to the
        // widget where the click is within.

        // TODO: [REFACTOR] might want to refactor this, it's really ugly.
        // TODO: [REFACTOR] Might wanna refactor ALL state things in general,
        // currently everything is grouped up as an app state.  We
        // should separate stuff like event state and gui state and etc.

        // TODO: [MOUSE] double click functionality...?  We would do this above
        // all other actions and SC if needed.

        // Short circuit if we're in basic table... we might have to handle the
        // basic table arrow case here...

        if let Some(bt) = &mut self.states.basic_table_widget_state
            && let (
                Some((left_tlc_x, left_tlc_y)),
                Some((left_brc_x, left_brc_y)),
                Some((right_tlc_x, right_tlc_y)),
                Some((right_brc_x, right_brc_y)),
            ) = (bt.left_tlc, bt.left_brc, bt.right_tlc, bt.right_brc)
        {
            if (x >= left_tlc_x && y >= left_tlc_y) && (x < left_brc_x && y < left_brc_y) {
                // Case for the left "button" in the simple arrow.
                if let Some(new_widget) = self.widget_map.get(&(bt.currently_displayed_widget_id)) {
                    // We have to move to the current table widget first...
                    self.current_widget = new_widget.clone();

                    if let BottomWidgetType::Proc = &new_widget.widget_type
                        && let Some(proc_widget_state) = self
                            .states
                            .proc_state
                            .get_widget_state(new_widget.widget_id)
                        && proc_widget_state.is_sort_open
                    {
                        self.move_widget_selection(&WidgetDirection::Left);
                    }
                    self.move_widget_selection(&WidgetDirection::Left);
                    return;
                }
            } else if (x >= right_tlc_x && y >= right_tlc_y) && (x < right_brc_x && y < right_brc_y)
            {
                // Case for the right "button" in the simple arrow.
                if let Some(new_widget) = self.widget_map.get(&(bt.currently_displayed_widget_id)) {
                    // We have to move to the current table widget first...
                    self.current_widget = new_widget.clone();

                    if let BottomWidgetType::ProcSort = &new_widget.widget_type
                        && let Some(proc_widget_state) = self
                            .states
                            .proc_state
                            .get_widget_state(new_widget.widget_id - 2)
                        && proc_widget_state.is_sort_open
                    {
                        self.move_widget_selection(&WidgetDirection::Right);
                    }
                }
                self.move_widget_selection(&WidgetDirection::Right);
                // Bit extra logic to ensure you always land on a proc widget,
                // not the sort
                if let BottomWidgetType::ProcSort = &self.current_widget.widget_type {
                    self.move_widget_selection(&WidgetDirection::Right);
                }
                return;
            }
        }

        let mut failed_to_get = true;
        for (new_widget_id, widget) in &self.widget_map {
            if let (Some((tlc_x, tlc_y)), Some((brc_x, brc_y))) =
                (widget.top_left_corner, widget.bottom_right_corner)
                && (x >= tlc_x && y >= tlc_y)
                && (x < brc_x && y < brc_y)
                && let Some(new_widget) = self.widget_map.get(new_widget_id)
            {
                self.current_widget = new_widget.clone();
                match &self.current_widget.widget_type {
                    BottomWidgetType::Temp
                    | BottomWidgetType::Proc
                    | BottomWidgetType::ProcSort
                    | BottomWidgetType::Disk
                    | BottomWidgetType::Battery => {
                        if let Some(basic_table_widget_state) =
                            &mut self.states.basic_table_widget_state
                        {
                            basic_table_widget_state.currently_displayed_widget_id =
                                self.current_widget.widget_id;
                            basic_table_widget_state.currently_displayed_widget_type =
                                self.current_widget.widget_type.clone();
                        }
                    }
                    _ => {}
                }

                failed_to_get = false;
                break;
            }
        }

        if failed_to_get {
            return;
        }

        // Now handle click propagation down to widget.
        if let (Some((_tlc_x, tlc_y)), Some((_brc_x, brc_y))) = (
            &self.current_widget.top_left_corner,
            &self.current_widget.bottom_right_corner,
        ) {
            let border_offset = u16::from(self.is_drawing_border());

            // This check ensures the click isn't actually just clicking on the
            // bottom border.
            if y < (brc_y - border_offset) {
                match &self.current_widget.widget_type {
                    BottomWidgetType::Proc
                    | BottomWidgetType::ProcSort
                    | BottomWidgetType::CpuLegend
                    | BottomWidgetType::Temp
                    | BottomWidgetType::Disk => {
                        // Get our index...
                        let clicked_entry = y - *tlc_y;
                        let header_offset = self.header_offset(&self.current_widget);
                        let offset = border_offset + header_offset;
                        if clicked_entry >= offset {
                            let offset_clicked_entry = clicked_entry - offset;
                            match &self.current_widget.widget_type {
                                BottomWidgetType::Proc => {
                                    if let Some(proc_widget_state) = self
                                        .states
                                        .proc_state
                                        .get_widget_state(self.current_widget.widget_id)
                                        && let Some(visual_index) =
                                            proc_widget_state.table.ratatui_selected()
                                    {
                                        let is_tree_mode = matches!(
                                            proc_widget_state.mode,
                                            ProcWidgetMode::Tree { .. }
                                        );
                                        let change =
                                            offset_clicked_entry as i64 - visual_index as i64;

                                        self.change_process_position(change);

                                        // If in tree mode, also check to see if
                                        // this click is
                                        // on
                                        // the same entry as the already
                                        // selected one - if it
                                        // is,
                                        // then we minimize.
                                        if is_tree_mode && change == 0 {
                                            self.toggle_collapsing_process_branch();
                                        }
                                    }
                                }
                                BottomWidgetType::ProcSort => {
                                    // TODO: [Feature] This could sort if you
                                    // double click!
                                    if let Some(proc_widget_state) = self
                                        .states
                                        .proc_state
                                        .get_widget_state(self.current_widget.widget_id - 2)
                                        && let Some(visual_index) =
                                            proc_widget_state.sort_table.ratatui_selected()
                                    {
                                        self.change_process_sort_position(
                                            offset_clicked_entry as i64 - visual_index as i64,
                                        );
                                    }
                                }
                                BottomWidgetType::CpuLegend => {
                                    if let Some(cpu_widget_state) = self
                                        .states
                                        .cpu_state
                                        .get_widget_state(self.current_widget.widget_id - 1)
                                        && let Some(visual_index) =
                                            cpu_widget_state.table.ratatui_selected()
                                    {
                                        self.change_cpu_legend_position(
                                            offset_clicked_entry as i64 - visual_index as i64,
                                        );
                                    }
                                }
                                BottomWidgetType::Temp => {
                                    if let Some(temp_widget_state) = self
                                        .states
                                        .temp_state
                                        .get_widget_state(self.current_widget.widget_id)
                                        && let Some(visual_index) =
                                            temp_widget_state.table.ratatui_selected()
                                    {
                                        self.change_temp_position(
                                            offset_clicked_entry as i64 - visual_index as i64,
                                        );
                                    }
                                }
                                BottomWidgetType::Disk => {
                                    if let Some(disk_widget_state) = self
                                        .states
                                        .disk_state
                                        .get_widget_state(self.current_widget.widget_id)
                                        && let Some(visual_index) =
                                            disk_widget_state.table.ratatui_selected()
                                    {
                                        self.change_disk_position(
                                            offset_clicked_entry as i64 - visual_index as i64,
                                        );
                                    }
                                }
                                _ => {}
                            }
                        } else {
                            // We might have clicked on a header!  Check if we
                            // only exceeded the
                            // table + border offset, and it's implied
                            // we exceeded the gap offset.
                            if clicked_entry == border_offset {
                                match &self.current_widget.widget_type {
                                    BottomWidgetType::Proc => {
                                        if let Some(state) = self
                                            .states
                                            .proc_state
                                            .get_mut_widget_state(self.current_widget.widget_id)
                                            && state.table.try_select_location(x, y).is_some()
                                        {
                                            state.force_data_update();
                                        }
                                    }
                                    BottomWidgetType::Temp => {
                                        if let Some(temp) = self
                                            .states
                                            .temp_state
                                            .get_mut_widget_state(self.current_widget.widget_id)
                                            && temp.table.try_select_location(x, y).is_some()
                                        {
                                            temp.force_data_update();
                                        }
                                    }
                                    BottomWidgetType::Disk => {
                                        if let Some(disk) = self
                                            .states
                                            .disk_state
                                            .get_mut_widget_state(self.current_widget.widget_id)
                                            && disk.table.try_select_location(x, y).is_some()
                                        {
                                            disk.force_data_update();
                                        }
                                    }
                                    BottomWidgetType::CpuLegend => {
                                        if let Some(cpu) = self
                                            .states
                                            .cpu_state
                                            .get_mut_widget_state(self.current_widget.widget_id - 1)
                                            && cpu.table.try_select_location(x, y).is_some()
                                        {
                                            cpu.force_data_update();
                                        }
                                    }
                                    _ => (),
                                }
                            }
                        }
                    }
                    BottomWidgetType::Battery => {
                        #[cfg(feature = "battery")]
                        if let Some(battery_widget_state) = self
                            .states
                            .battery_state
                            .get_mut_widget_state(self.current_widget.widget_id)
                            && let Some(tab_spacing) = &battery_widget_state.tab_click_locs
                        {
                            for (itx, ((tlc_x, tlc_y), (brc_x, brc_y))) in
                                tab_spacing.iter().enumerate()
                            {
                                if (x >= *tlc_x && y >= *tlc_y) && (x <= *brc_x && y <= *brc_y) {
                                    let num_batteries =
                                        self.data_store.get_data().battery_harvest.len();
                                    if itx >= num_batteries {
                                        // range check to keep within current
                                        // data
                                        battery_widget_state.currently_selected_battery_index =
                                            num_batteries - 1;
                                    } else {
                                        battery_widget_state.currently_selected_battery_index = itx;
                                    }
                                    break;
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn is_drawing_border(&self) -> bool {
        self.is_expanded || !self.app_config_fields.use_basic_mode
    }

    fn header_offset(&self, widget: &BottomWidget) -> u16 {
        if let (Some((_tlc_x, tlc_y)), Some((_brc_x, brc_y))) =
            (widget.top_left_corner, widget.bottom_right_corner)
        {
            let height_diff = brc_y - tlc_y;
            if height_diff >= constants::TABLE_GAP_HEIGHT_LIMIT {
                1 + self.app_config_fields.table_gap.height()
            } else {
                let min_height_for_header = if self.is_drawing_border() { 3 } else { 1 };
                u16::from(height_diff > min_height_for_header)
            }
        } else {
            1 + self.app_config_fields.table_gap.height()
        }
    }

    /// A quick and dirty way to handle paste events.
    pub fn handle_paste(&mut self, paste: String) {
        if self.ignore_normal_keybinds() {
            return;
        }

        let is_in_search_widget = self.is_in_search_widget();
        if let Some(proc_widget_state) = self
            .states
            .proc_state
            .widget_states
            .get_mut(&(self.current_widget.widget_id - 1))
            && is_in_search_widget
            && proc_widget_state.is_search_enabled()
        {
            proc_widget_state
                .proc_search
                .search_state
                .input_field_state
                .insert_string(paste);

            proc_widget_state.update_query();
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser;
    use crossterm::event::{
        KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers, ModifierKeyCode,
    };

    use super::*;
    use crate::{
        args::BottomArgs,
        event::handle_key_event_or_break,
        options::{Config, init_app},
    };

    fn create_simple_app() -> App {
        let args = BottomArgs::parse_from(["btm", "--default_widget_type", "proc"]);
        init_app(args, Config::default()).unwrap().0
    }

    fn type_chars(app: &mut App, text: &str) {
        for c in text.chars() {
            app.on_char_key(c);
        }
    }

    fn proc_search_query(app: &App) -> &str {
        app.states
            .proc_state
            .get_widget_state(app.current_widget.widget_id - 1)
            .unwrap()
            .proc_search
            .search_state
            .input_field_state
            .current_query()
    }

    #[test]
    fn no_text_field_by_default() {
        let app = create_simple_app();

        assert_eq!(app.current_widget.widget_type, BottomWidgetType::Proc);
        assert_eq!(app.current_text_field(), None);
        assert!(!app.is_in_text_field());
    }

    #[test]
    fn proc_search_is_a_text_field() {
        let mut app = create_simple_app();

        app.on_char_key('/');
        assert_eq!(app.current_text_field(), Some(TextField::ProcSearch));
        assert!(app.is_in_text_field());

        // These are keybinds outside of a text field (e.g. `dd` kills a process).
        type_chars(&mut app, "ddJ?");
        assert_eq!(proc_search_query(&app), "ddJ?");
        assert!(!app.process_kill_dialog.is_open());
        assert!(!app.help_dialog_state.is_showing_help);
        assert_eq!(app.current_text_field(), Some(TextField::ProcSearch));

        app.on_esc();
        assert_eq!(app.current_widget.widget_type, BottomWidgetType::Proc);
        assert_eq!(app.current_text_field(), None);
    }

    #[test]
    fn proc_search_is_not_a_text_field_under_a_dialog() {
        let mut app = create_simple_app();

        app.on_char_key('/');
        app.help_dialog_state.is_showing_help = true;

        assert_eq!(app.current_widget.widget_type, BottomWidgetType::ProcSearch);
        assert_eq!(app.current_text_field(), None);
    }

    #[test]
    fn help_search_is_a_text_field() {
        let mut app = create_simple_app();

        app.on_char_key('?');
        assert!(app.help_dialog_state.is_showing_help);
        assert_eq!(app.current_text_field(), None);

        app.on_char_key('/');
        assert_eq!(app.current_text_field(), Some(TextField::HelpSearch));

        type_chars(&mut app, "jk1");
        assert_eq!(
            app.help_dialog_state.search_input_state.current_query(),
            "jk1"
        );

        app.on_esc();
        assert!(app.help_dialog_state.is_showing_help);
        assert_eq!(app.current_text_field(), None);
    }

    fn key(code: KeyCode, modifiers: KeyModifiers, state: KeyEventState) -> KeyEvent {
        KeyEvent::new_with_kind_and_state(code, modifiers, KeyEventKind::Press, state)
    }

    #[test]
    fn shift_with_lowercase_letter_is_uppercase() {
        // A terminal may not send the shifted letter in all-keys mode.
        let (sender, _receiver) = std::sync::mpsc::channel();
        let mut app = create_simple_app();

        app.on_char_key('/');
        handle_key_event_or_break(
            key(KeyCode::Char('a'), KeyModifiers::SHIFT, KeyEventState::NONE),
            &mut app,
            &sender,
        );
        assert_eq!(proc_search_query(&app), "A");

        app.on_esc();
        assert!(handle_key_event_or_break(
            key(KeyCode::Char('q'), KeyModifiers::SHIFT, KeyEventState::NONE),
            &mut app,
            &sender,
        ));
    }

    #[test]
    fn multi_tap_keys_work_with_caps_lock() {
        let (sender, _receiver) = std::sync::mpsc::channel();
        let mut app = create_simple_app();

        // How `g` and a lone Shift press arrive in Kitty's all-keys mode with Caps Lock on.
        let g = key(
            KeyCode::Char('g'),
            KeyModifiers::NONE,
            KeyEventState::CAPS_LOCK,
        );
        let shift = key(
            KeyCode::Modifier(ModifierKeyCode::LeftShift),
            KeyModifiers::SHIFT,
            KeyEventState::CAPS_LOCK,
        );

        handle_key_event_or_break(g, &mut app, &sender);
        assert!(app.awaiting_second_char);
        assert_eq!(app.second_char, Some('g'));

        handle_key_event_or_break(shift, &mut app, &sender);
        assert!(app.awaiting_second_char);

        handle_key_event_or_break(g, &mut app, &sender);
        assert!(!app.awaiting_second_char);
        assert_eq!(app.second_char, None);
    }
}
