pub mod process_columns;
pub mod process_data;
pub mod query;
mod sort_table;

use std::{borrow::Cow, collections::BTreeMap, hash::Hash, sync::Arc};

use indexmap::IndexSet;
use itertools::Itertools;
pub use process_columns::*;
pub use process_data::*;
use query::{ProcessQuery, parse_query};
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
use sort_table::SortTableColumn;

#[cfg(unix)]
use crate::collection::processes::Gid;

use crate::{
    app::{
        AppConfigFields, AppSearchState,
        data::{InnerData, ProcessData},
    },
    canvas::components::data_table::{
        Column, ColumnHeader, ColumnWidthBounds, DataTable, DataTableColumn, DataTableProps,
        DataTableStyling, SortColumn, SortDataTable, SortDataTableProps, SortMode, SortOrder,
        SortsRow,
    },
    collection::processes::{Pid, ProcessHarvest, Uid},
    options::config::style::Styles,
    utils::int_hash::IntHashMap,
    widgets::query::QueryOptions,
};

/// ProcessSearchState only deals with process' search's current settings and
/// state.
#[derive(Default)]
pub struct ProcessSearchState {
    // TODO: Flatten AppSearchState as it's been generalized further.
    pub search_state: AppSearchState,
    pub query_options: QueryOptions,
}

impl ProcessSearchState {
    pub fn search_toggle_ignore_case(&mut self) {
        self.query_options.ignore_case = !self.query_options.ignore_case;
    }

    pub fn search_toggle_whole_word(&mut self) {
        self.query_options.whole_word = !self.query_options.whole_word;
    }

    pub fn search_toggle_regex(&mut self) {
        self.query_options.use_regex = !self.query_options.use_regex;
    }
}

/// Whether to expand or collapse by default.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum TreeCollapsed {
    DefaultCollapse { expanded_pids: HashSet<Pid> },
    DefaultExpand { collapsed_pids: HashSet<Pid> },
}

impl TreeCollapsed {
    /// Creates a new [`TreeCollapsed`].
    pub(crate) fn new(default_collapsed: bool) -> Self {
        if default_collapsed {
            TreeCollapsed::DefaultCollapse {
                expanded_pids: HashSet::default(),
            }
        } else {
            TreeCollapsed::DefaultExpand {
                collapsed_pids: HashSet::default(),
            }
        }
    }

    /// Check whether the given PID is collapsed.
    pub(crate) fn is_collapsed(&self, pid: Pid) -> bool {
        match self {
            TreeCollapsed::DefaultCollapse { expanded_pids } => !expanded_pids.contains(&pid),
            TreeCollapsed::DefaultExpand { collapsed_pids } => collapsed_pids.contains(&pid),
        }
    }

    /// Collapse the given PID.
    pub(crate) fn collapse(&mut self, pid: Pid) {
        match self {
            TreeCollapsed::DefaultCollapse { expanded_pids } => {
                expanded_pids.remove(&pid);
            }
            TreeCollapsed::DefaultExpand { collapsed_pids } => {
                collapsed_pids.insert(pid);
            }
        }
    }

    /// Expand the given PID.
    pub(crate) fn expand(&mut self, pid: Pid) {
        match self {
            TreeCollapsed::DefaultCollapse { expanded_pids } => {
                expanded_pids.insert(pid);
            }
            TreeCollapsed::DefaultExpand { collapsed_pids } => {
                collapsed_pids.remove(&pid);
            }
        }
    }

    /// Toggle the given PID.
    pub(crate) fn toggle(&mut self, pid: Pid) {
        match self {
            TreeCollapsed::DefaultCollapse { expanded_pids } => {
                if expanded_pids.contains(&pid) {
                    expanded_pids.remove(&pid);
                } else {
                    expanded_pids.insert(pid);
                }
            }
            TreeCollapsed::DefaultExpand { collapsed_pids } => {
                if collapsed_pids.contains(&pid) {
                    collapsed_pids.remove(&pid);
                } else {
                    collapsed_pids.insert(pid);
                }
            }
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ProcWidgetMode {
    Tree(TreeCollapsed),
    Grouped,
    Normal,
}

type ProcessTable = SortDataTable<ProcWidgetData, ProcColumn>;
type SortTable = DataTable<Cow<'static, str>, SortTableColumn>;
type StringPidMap = HashMap<String, Vec<Pid>>;

fn make_column(column: ProcColumn) -> SortColumn<ProcColumn> {
    use ProcColumn::*;

    match column {
        CpuPercent => SortColumn::new(CpuPercent).default_descending(),
        MemValue => SortColumn::new(MemValue).default_descending(),
        MemPercent => SortColumn::new(MemPercent).default_descending(),
        VirtualMem => SortColumn::new(VirtualMem).default_descending(),
        Swap => SortColumn::new(Swap).default_descending(),
        Pid => SortColumn::new(Pid),
        Count => SortColumn::new(Count),
        Name => SortColumn::soft(Name, Some(0.3)),
        Command => SortColumn::soft(Command, Some(0.3)),
        ReadPerSecond => SortColumn::hard(ReadPerSecond, 8).default_descending(),
        WritePerSecond => SortColumn::hard(WritePerSecond, 8).default_descending(),
        TotalRead => SortColumn::hard(TotalRead, 8).default_descending(),
        TotalWrite => SortColumn::hard(TotalWrite, 8).default_descending(),
        User => SortColumn::soft(User, Some(0.05)),
        Uid => {
            cfg_select! {
                target_family = "unix" => SortColumn::soft(Uid, None),
                target_family = "windows" => {
                    // SIDs can get really long so just make it soft.
                    SortColumn::soft(Uid, Some(0.05))
                }
            }
        }
        #[cfg(unix)]
        Gid => SortColumn::soft(Gid, None),
        #[cfg(unix)]
        Group => SortColumn::soft(Group, Some(0.05)),
        State => SortColumn::hard(State, 9),
        Time => SortColumn::new(Time),
        Priority => SortColumn::new(Priority).default_descending(),
        #[cfg(unix)]
        Nice => SortColumn::new(Nice),
        #[cfg(feature = "gpu")]
        GpuMemValue => SortColumn::new(GpuMemValue).default_descending(),
        #[cfg(feature = "gpu")]
        GpuMemPercent => SortColumn::new(GpuMemPercent).default_descending(),
        #[cfg(feature = "gpu")]
        GpuUtilPercent => SortColumn::new(GpuUtilPercent).default_descending(),
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        Threads => SortColumn::new(Threads).default_descending(),
        TotalMem => SortColumn::new(TotalMem).default_descending(),
        TotalVirt => SortColumn::new(TotalVirt).default_descending(),
        #[cfg(target_os = "linux")]
        Container => SortColumn::soft(Container, Some(0.1)),
        #[cfg(target_os = "linux")]
        Pss => SortColumn::new(Pss).default_descending(),
        #[cfg(target_os = "linux")]
        Private => SortColumn::new(Private).default_descending(),
    }
}

#[derive(Clone, Copy, Default)]
pub struct ProcTableConfig {
    pub is_case_sensitive: bool,
    pub is_match_whole_word: bool,
    pub is_use_regex: bool,
    pub show_memory_as_values: bool,
    pub is_command: bool,
    pub default_sort: Option<ProcColumn>,
    pub sort_order: Option<SortOrder>,
    pub sort_mode: Option<SortMode>,
}

/// A hacky workaround for now.
#[derive(PartialEq, Eq, Hash, Clone, Copy, Debug)]
pub enum ProcWidgetColumn {
    PidOrCount,
    ProcNameOrCommand,
    Cpu,
    Mem,
    VirtualMem,
    Swap,
    ReadPerSecond,
    WritePerSecond,
    TotalRead,
    TotalWrite,
    User,
    Uid,
    #[cfg(unix)]
    Gid,
    #[cfg(unix)]
    Group,
    State,
    Time,
    Priority,
    #[cfg(unix)]
    Nice,
    #[cfg(feature = "gpu")]
    GpuMem,
    #[cfg(feature = "gpu")]
    GpuUtil,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    Threads,
    TotalMem,
    TotalVirt,
    #[cfg(target_os = "linux")]
    Container,
    #[cfg(target_os = "linux")]
    Pss,
    #[cfg(target_os = "linux")]
    Private,
}

// This is temporary. Switch back to `ProcColumn` later!
pub struct ProcWidgetState {
    pub(crate) mode: ProcWidgetMode,

    /// The state of the search box.
    pub proc_search: ProcessSearchState,

    /// The state of the main table.
    pub table: ProcessTable,

    /// The state of the togglable table that controls sorting.
    pub sort_table: SortTable,

    /// The internal column mapping as an [`IndexSet`], to allow us to do quick
    /// mappings of column type -> index.
    pub column_mapping: IndexSet<ProcWidgetColumn>,

    /// A name-to-pid mapping.
    pub id_pid_map: StringPidMap,

    /// The default sort index.
    default_sort_index: usize,

    /// The default sort order.
    default_sort_order: SortOrder,

    pub is_sort_open: bool,
    pub force_rerender: bool,
    pub force_update_data: bool,

    #[cfg(target_os = "linux")]
    pub(crate) highlight_containers: bool,

    #[cfg(target_os = "linux")]
    pub hide_k_threads: bool,

    #[cfg(target_os = "linux")]
    pub threads_enabled: bool,
}

// TODO: In grouped mode, should we merge state, priority, and nice, or show a
// message when there are multiple?
/// The distinct values of fields that can't be summed when grouping processes.
struct DistinctValues {
    users: HashSet<Option<Arc<str>>>,
    uids: HashSet<Option<Uid>>,
    #[cfg(unix)]
    gids: HashSet<Option<Gid>>,
    #[cfg(unix)]
    groups: HashSet<Option<Arc<str>>>,
    #[cfg(target_os = "linux")]
    container_types: HashSet<Option<Arc<str>>>,
}

impl DistinctValues {
    /// Creates a new [`DistinctValues`] from the first process in a group.
    fn new(first: &ProcWidgetData) -> Self {
        fn seed<T: Clone + Eq + Hash>(value: &MergedValue<T>) -> HashSet<Option<T>> {
            match value {
                MergedValue::One(value) => HashSet::from_iter([value.clone()]),
                MergedValue::Many(_) => HashSet::default(),
            }
        }

        Self {
            users: seed(&first.user),
            uids: seed(&first.uid),
            #[cfg(unix)]
            gids: seed(&first.gid),
            #[cfg(unix)]
            groups: seed(&first.group),
            #[cfg(target_os = "linux")]
            container_types: seed(&first.container_type),
        }
    }

    fn insert(&mut self, process: &ProcessHarvest) {
        self.users.insert(process.user.clone());
        self.uids.insert(process.uid.clone());
        #[cfg(unix)]
        {
            self.gids.insert(process.gid);
            self.groups.insert(process.group.clone());
        }
        #[cfg(target_os = "linux")]
        self.container_types
            .insert(process.container_type.map(Arc::from));
    }

    /// Replaces any fields with multiple distinct values with their count.
    fn apply(self, pwd: &mut ProcWidgetData) {
        fn merge<T>(value: &mut MergedValue<T>, distinct: HashSet<Option<T>>) {
            if distinct.len() > 1 {
                *value = MergedValue::Many(distinct.len());
            }
        }

        merge(&mut pwd.user, self.users);
        merge(&mut pwd.uid, self.uids);
        #[cfg(unix)]
        {
            merge(&mut pwd.gid, self.gids);
            merge(&mut pwd.group, self.groups);
        }
        #[cfg(target_os = "linux")]
        merge(&mut pwd.container_type, self.container_types);
    }
}

impl ProcWidgetState {
    fn new_sort_table(config: &AppConfigFields, palette: &Styles) -> SortTable {
        const COLUMNS: [Column<SortTableColumn>; 1] = [Column::hard(SortTableColumn, 7)];

        let props = DataTableProps {
            title: None,
            table_gap: config.table_gap,
            left_to_right: true,
            is_basic: false,
            show_table_scroll_position: false,
            show_table_scroll_bar: false,
            show_current_entry_when_unfocused: false,
        };
        let styling = DataTableStyling::from_palette(palette);

        DataTable::new(COLUMNS, props, styling)
    }

    fn new_process_table(
        config: &AppConfigFields, colours: &Styles, columns: Vec<SortColumn<ProcColumn>>,
        default_index: usize, default_order: SortOrder, default_mode: SortMode,
    ) -> ProcessTable {
        let inner_props = DataTableProps {
            title: Some(" Processes ".into()),
            table_gap: config.table_gap,
            left_to_right: true,
            is_basic: config.use_basic_mode,
            show_table_scroll_position: config.show_table_scroll_position,
            show_table_scroll_bar: config.show_table_scroll_bar,
            show_current_entry_when_unfocused: false,
        };
        let props = SortDataTableProps {
            inner: inner_props,
            sort_index: default_index,
            order: default_order,
            sort_mode: default_mode,
        };
        let styling = DataTableStyling::from_palette(colours);

        DataTable::new_sortable(columns, props, styling)
    }

    pub(crate) fn new(
        config: &AppConfigFields, mode: ProcWidgetMode, table_config: ProcTableConfig,
        colours: &Styles, config_columns: &Option<IndexSet<ProcWidgetColumn>>,
    ) -> Self {
        let process_search_state = {
            let mut pss = ProcessSearchState::default();

            if table_config.is_case_sensitive {
                // By default it's off.
                pss.search_toggle_ignore_case();
            }
            if table_config.is_match_whole_word {
                pss.search_toggle_whole_word();
            }
            if table_config.is_use_regex {
                pss.search_toggle_regex();
            }

            pss
        };

        let columns: Vec<SortColumn<ProcColumn>> = {
            use ProcColumn::*;

            let is_count = matches!(mode, ProcWidgetMode::Grouped);
            let is_command = table_config.is_command;
            let mem_as_values = table_config.show_memory_as_values;

            match config_columns {
                Some(columns) if !columns.is_empty() => columns
                    .into_iter()
                    .map(|c| {
                        let col = match c {
                            ProcWidgetColumn::PidOrCount => {
                                if is_count {
                                    Count
                                } else {
                                    Pid
                                }
                            }
                            ProcWidgetColumn::ProcNameOrCommand => {
                                if is_command {
                                    Command
                                } else {
                                    Name
                                }
                            }
                            ProcWidgetColumn::Cpu => CpuPercent,
                            ProcWidgetColumn::Mem => {
                                if mem_as_values {
                                    MemValue
                                } else {
                                    MemPercent
                                }
                            }
                            ProcWidgetColumn::VirtualMem => VirtualMem,
                            ProcWidgetColumn::Swap => Swap,
                            ProcWidgetColumn::ReadPerSecond => ReadPerSecond,
                            ProcWidgetColumn::WritePerSecond => WritePerSecond,
                            ProcWidgetColumn::TotalRead => TotalRead,
                            ProcWidgetColumn::TotalWrite => TotalWrite,
                            ProcWidgetColumn::User => User,
                            ProcWidgetColumn::State => State,
                            ProcWidgetColumn::Time => Time,
                            ProcWidgetColumn::Priority => Priority,
                            #[cfg(unix)]
                            ProcWidgetColumn::Nice => Nice,
                            ProcWidgetColumn::Uid => Uid,
                            #[cfg(unix)]
                            ProcWidgetColumn::Gid => Gid,
                            #[cfg(unix)]
                            ProcWidgetColumn::Group => Group,
                            #[cfg(feature = "gpu")]
                            ProcWidgetColumn::GpuMem => {
                                if mem_as_values {
                                    GpuMemValue
                                } else {
                                    GpuMemPercent
                                }
                            }
                            #[cfg(feature = "gpu")]
                            ProcWidgetColumn::GpuUtil => GpuUtilPercent,
                            #[cfg(any(target_os = "linux", target_os = "macos"))]
                            ProcWidgetColumn::Threads => Threads,
                            ProcWidgetColumn::TotalMem => TotalMem,
                            ProcWidgetColumn::TotalVirt => TotalVirt,
                            #[cfg(target_os = "linux")]
                            ProcWidgetColumn::Container => Container,
                            #[cfg(target_os = "linux")]
                            ProcWidgetColumn::Pss => Pss,
                            #[cfg(target_os = "linux")]
                            ProcWidgetColumn::Private => Private,
                        };

                        make_column(col)
                    })
                    .collect(),
                _ => {
                    let default_columns = [
                        if is_count { Count } else { Pid },
                        if is_command { Command } else { Name },
                        CpuPercent,
                        if mem_as_values { MemValue } else { MemPercent },
                        ReadPerSecond,
                        WritePerSecond,
                        TotalRead,
                        TotalWrite,
                        User,
                        State,
                        Time,
                        Priority,
                        // Maybe add nice back as a default when I can figure out how to do the
                        // default configs better for Windows? As currently otherwise there's a
                        // mismatch.
                    ];

                    default_columns.into_iter().map(make_column).collect()
                }
            }
        };

        let column_mapping = columns
            .iter()
            .map(|col| {
                use ProcColumn::*;

                match col.inner() {
                    CpuPercent => ProcWidgetColumn::Cpu,
                    MemValue | MemPercent => ProcWidgetColumn::Mem,
                    VirtualMem => ProcWidgetColumn::VirtualMem,
                    Swap => ProcWidgetColumn::Swap,
                    Pid | Count => ProcWidgetColumn::PidOrCount,
                    Name | Command => ProcWidgetColumn::ProcNameOrCommand,
                    ReadPerSecond => ProcWidgetColumn::ReadPerSecond,
                    WritePerSecond => ProcWidgetColumn::WritePerSecond,
                    TotalRead => ProcWidgetColumn::TotalRead,
                    TotalWrite => ProcWidgetColumn::TotalWrite,
                    State => ProcWidgetColumn::State,
                    User => ProcWidgetColumn::User,
                    Uid => ProcWidgetColumn::Uid,
                    #[cfg(unix)]
                    Gid => ProcWidgetColumn::Gid,
                    #[cfg(unix)]
                    Group => ProcWidgetColumn::Group,
                    Time => ProcWidgetColumn::Time,
                    Priority => ProcWidgetColumn::Priority,
                    #[cfg(unix)]
                    Nice => ProcWidgetColumn::Nice,
                    #[cfg(feature = "gpu")]
                    GpuMemValue | GpuMemPercent => ProcWidgetColumn::GpuMem,
                    #[cfg(feature = "gpu")]
                    GpuUtilPercent => ProcWidgetColumn::GpuUtil,
                    #[cfg(any(target_os = "linux", target_os = "macos"))]
                    Threads => ProcWidgetColumn::Threads,
                    TotalMem => ProcWidgetColumn::TotalMem,
                    TotalVirt => ProcWidgetColumn::TotalVirt,
                    #[cfg(target_os = "linux")]
                    Container => ProcWidgetColumn::Container,
                    #[cfg(target_os = "linux")]
                    Pss => ProcWidgetColumn::Pss,
                    #[cfg(target_os = "linux")]
                    Private => ProcWidgetColumn::Private,
                }
            })
            .collect::<IndexSet<_>>();

        let configured_default_sort = table_config.default_sort.and_then(|c| {
            let widget_col = ProcWidgetColumn::from(&c);
            column_mapping
                .get_index_of(&widget_col)
                .map(|index| (index, columns[index].default_order))
        });

        let (default_sort_index, mut default_sort_order) =
            if let Some(pair) = configured_default_sort {
                pair
            } else if matches!(mode, ProcWidgetMode::Tree { .. }) {
                if let Some(index) = column_mapping.get_index_of(&ProcWidgetColumn::PidOrCount) {
                    (index, columns[index].default_order)
                } else {
                    (0, columns[0].default_order)
                }
            } else if let Some(index) = column_mapping.get_index_of(&ProcWidgetColumn::Cpu) {
                (index, columns[index].default_order)
            } else {
                (0, columns[0].default_order)
            };

        // If configured, override the above setting it with this.
        if let Some(order) = table_config.sort_order {
            default_sort_order = order;
        }

        let default_sort_mode = table_config.sort_mode.unwrap_or_default();

        let sort_table = Self::new_sort_table(config, colours);
        let table = Self::new_process_table(
            config,
            colours,
            columns,
            default_sort_index,
            default_sort_order,
            default_sort_mode,
        );

        let id_pid_map = HashMap::default();

        let mut table = ProcWidgetState {
            proc_search: process_search_state,
            table,
            sort_table,
            id_pid_map,
            column_mapping,
            is_sort_open: false,
            mode,
            force_rerender: true,
            force_update_data: false,
            #[cfg(target_os = "linux")]
            highlight_containers: config.highlight_containers,
            default_sort_index,
            default_sort_order,
            #[cfg(target_os = "linux")]
            hide_k_threads: config.hide_k_threads,
            #[cfg(target_os = "linux")]
            threads_enabled: config.get_threads,
        };
        table.sort_table.set_data(table.column_text());

        table
    }

    pub fn is_using_command(&self) -> bool {
        self.column_mapping
            .get_index_of(&ProcWidgetColumn::ProcNameOrCommand)
            .and_then(|index| {
                self.table
                    .columns
                    .get(index)
                    .map(|col| matches!(col.inner(), ProcColumn::Command))
            })
            .unwrap_or(false)
    }

    pub fn is_mem_percent(&self) -> bool {
        self.column_mapping
            .get_index_of(&ProcWidgetColumn::Mem)
            .and_then(|index| self.table.columns.get(index))
            .map(|col| matches!(col.inner(), ProcColumn::MemPercent))
            .unwrap_or(false)
    }

    fn get_query(&self) -> &Option<ProcessQuery> {
        if self.proc_search.search_state.is_invalid_or_blank_search() {
            &None
        } else {
            &self.proc_search.search_state.query
        }
    }

    /// Update the current table data.
    ///
    /// This function *only* updates the displayed process data. If there is a
    /// need to update the actual *stored* data, call it before this
    /// function.
    pub fn set_table_data(&mut self, stored_data: &InnerData) {
        let data = match &self.mode {
            ProcWidgetMode::Grouped | ProcWidgetMode::Normal => {
                self.get_normal_data(&stored_data.process_data.process_harvest)
            }
            ProcWidgetMode::Tree(collapse) => self.get_tree_data(collapse, stored_data),
        };
        self.table.set_data(data);
        self.force_update_data = false;
    }

    fn get_tree_data(
        &self, collapsed: &TreeCollapsed, stored_data: &InnerData,
    ) -> Vec<ProcWidgetData> {
        const BRANCH_END: char = '└';
        const BRANCH_SPLIT: char = '├';
        const BRANCH_HORIZONTAL: char = '─';
        const SPACED_BRANCH_VERTICAL: &str = "│  ";

        let search_query = self.get_query();
        let is_using_command = self.is_using_command();
        let is_mem_percent = self.is_mem_percent();

        let ProcessData {
            process_harvest,
            process_parent_mapping,
            orphan_pids,
            ..
        } = &stored_data.process_data;

        // Only keep a set of the kept PIDs.
        let kept_pids = stored_data
            .process_data
            .process_harvest
            .iter()
            .filter_map(|(pid, process)| {
                if search_query
                    .as_ref()
                    .map(|q| q.check(process, is_using_command))
                    .unwrap_or(true)
                {
                    #[cfg(target_os = "linux")]
                    if self.hide_k_threads && process.process_type.is_kernel() {
                        return None;
                    }

                    Some(*pid)
                } else {
                    None
                }
            })
            .collect::<HashSet<_>>();

        #[inline]
        fn is_ancestor_shown(
            current_process: &ProcessHarvest, kept_pids: &HashSet<Pid>,
            process_harvest: &BTreeMap<Pid, ProcessHarvest>,
        ) -> bool {
            if let Some(ppid) = current_process.parent_pid {
                if kept_pids.contains(&ppid) {
                    true
                } else if let Some(parent) = process_harvest.get(&ppid) {
                    is_ancestor_shown(parent, kept_pids, process_harvest)
                } else {
                    false
                }
            } else {
                false
            }
        }

        // A process is shown under the filtered tree if at least one of these
        // conditions hold:
        // - The process itself matches.
        // - The process contains some descendant that matches.
        // - The process's parent (and only parent, not any ancestor) matches.
        let filtered_tree = {
            let mut filtered_tree: IntHashMap<Pid, Vec<Pid>> = IntHashMap::default();

            // We do a simple DFS traversal to build our filtered parent-to-tree
            // mappings.
            let mut visited_pids: IntHashMap<Pid, bool> = IntHashMap::default();
            let mut stack = orphan_pids
                .iter()
                .filter_map(|process| process_harvest.get(process))
                .collect_vec();

            while let Some(process) = stack.last() {
                let is_process_matching = kept_pids.contains(&process.pid);

                if let Some(children_pids) = process_parent_mapping.get(&process.pid) {
                    if children_pids
                        .iter()
                        .all(|pid| visited_pids.contains_key(pid))
                    {
                        let shown_children = children_pids
                            .iter()
                            .filter(|pid| visited_pids.get(*pid).copied().unwrap_or(false))
                            .collect_vec();

                        // Show the entry if it is:
                        // - Matches the filter.
                        // - Has at least one child (doesn't have to be direct)
                        //   that matches the filter.
                        // - Is the child of a shown process.
                        let is_shown = is_process_matching
                            || !shown_children.is_empty()
                            || is_ancestor_shown(process, &kept_pids, process_harvest);
                        visited_pids.insert(process.pid, is_shown);

                        if is_shown {
                            filtered_tree.insert(
                                process.pid,
                                shown_children
                                    .into_iter()
                                    .filter_map(|pid| {
                                        process_harvest.get(pid).map(|process| process.pid)
                                    })
                                    .collect_vec(),
                            );
                        }

                        stack.pop();
                    } else {
                        children_pids
                            .iter()
                            .filter_map(|process| process_harvest.get(process))
                            .rev()
                            .for_each(|process| {
                                stack.push(process);
                            });
                    }
                } else {
                    let is_shown = is_process_matching
                        || is_ancestor_shown(process, &kept_pids, process_harvest);

                    if is_shown {
                        filtered_tree.insert(process.pid, vec![]);
                    }

                    visited_pids.insert(process.pid, is_shown);
                    stack.pop();
                }
            }

            filtered_tree
        };

        let mut data = vec![];
        let mut prefixes = vec![];
        let mut stack = orphan_pids
            .iter()
            .filter_map(|pid| {
                if filtered_tree.contains_key(pid) {
                    process_harvest.get(pid).map(|process| {
                        tree_row_data(
                            process,
                            collapsed,
                            &filtered_tree,
                            process_harvest,
                            is_using_command,
                            is_mem_percent,
                        )
                    })
                } else {
                    None
                }
            })
            .collect_vec();

        stack.sort_unstable_by_key(|p| p.pid);

        let column = self
            .table
            .columns
            .get(self.table.sort_index())
            .expect("columns should contain the current sort index");
        sort_skip_pid_asc(
            column.inner(),
            &mut stack,
            self.table.order(),
            self.table.sort_mode(),
        );

        let mut length_stack = vec![stack.len()];
        stack.reverse();

        while let (Some(process), Some(siblings_left)) = (stack.pop(), length_stack.last_mut()) {
            *siblings_left -= 1;

            let disabled = !kept_pids.contains(&process.pid);
            let is_last = *siblings_left == 0;

            if collapsed.is_collapsed(process.pid) {
                let has_children = filtered_tree
                    .get(&process.pid)
                    .is_some_and(|children| !children.is_empty());

                // This is so that if an entry is "collapsed" but there are no
                // children, avoid drawing the "+".
                let prefix = if has_children {
                    if prefixes.is_empty() {
                        "+ ".to_string()
                    } else {
                        format!(
                            "{}{}{} + ",
                            prefixes.join(""),
                            if is_last { BRANCH_END } else { BRANCH_SPLIT },
                            BRANCH_HORIZONTAL
                        )
                    }
                } else if prefixes.is_empty() {
                    String::default()
                } else {
                    format!(
                        "{}{}{} ",
                        prefixes.join(""),
                        if is_last { BRANCH_END } else { BRANCH_SPLIT },
                        BRANCH_HORIZONTAL
                    )
                };

                data.push(process.prefix(Some(prefix)).disabled(disabled));
            } else {
                let prefix = if prefixes.is_empty() {
                    String::default()
                } else {
                    format!(
                        "{}{}{} ",
                        prefixes.join(""),
                        if is_last { BRANCH_END } else { BRANCH_SPLIT },
                        BRANCH_HORIZONTAL
                    )
                };
                let pid = process.pid;
                data.push(process.prefix(Some(prefix)).disabled(disabled));

                if let Some(children_pids) = filtered_tree.get(&pid) {
                    if prefixes.is_empty() {
                        prefixes.push("");
                    } else {
                        prefixes.push(if is_last {
                            "   "
                        } else {
                            SPACED_BRANCH_VERTICAL
                        });
                    }

                    let mut children = children_pids
                        .iter()
                        .filter_map(|child_pid| {
                            process_harvest.get(child_pid).map(|process| {
                                tree_row_data(
                                    process,
                                    collapsed,
                                    &filtered_tree,
                                    process_harvest,
                                    is_using_command,
                                    is_mem_percent,
                                )
                            })
                        })
                        .collect_vec();

                    column.sort_by(
                        &mut children,
                        self.table.order().rev(),
                        self.table.sort_mode(),
                    );

                    length_stack.push(children.len());
                    stack.extend(children);
                }
            }

            while let Some(children_left) = length_stack.last() {
                if *children_left == 0 {
                    length_stack.pop();
                    prefixes.pop();
                } else {
                    break;
                }
            }
        }

        data
    }

    fn get_normal_data(
        &mut self, process_harvest: &BTreeMap<Pid, ProcessHarvest>,
    ) -> Vec<ProcWidgetData> {
        let search_query = self.get_query();
        let is_using_command = self.is_using_command();
        let is_mem_percent = self.is_mem_percent();

        let filtered_iter = process_harvest.values().filter(|process| {
            #[cfg(target_os = "linux")]
            if self.hide_k_threads && process.process_type.is_kernel() {
                return false;
            }

            search_query
                .as_ref()
                .map(|query| query.check(process, is_using_command))
                .unwrap_or(true)
        });

        let mut id_pid_map = StringPidMap::default();
        let mut filtered_data: Vec<ProcWidgetData> = if let ProcWidgetMode::Grouped = self.mode {
            let mut process_id_process_mapping: HashMap<&String, ProcWidgetData> =
                HashMap::default();
            let mut process_id_distinct_values: HashMap<&String, DistinctValues> =
                HashMap::default();

            #[cfg(target_os = "linux")]
            let mut thread_maps = self
                .threads_enabled
                .then(|| (HashMap::default(), HashMap::default()));

            for process in filtered_iter {
                let id = if is_using_command {
                    &process.command
                } else {
                    &process.name
                };

                // For Linux, we do a separate thread vs process mapping to avoid grouping them together.
                #[cfg(target_os = "linux")]
                let (id_process_mapping, id_distinct_values) = if process.process_type.is_thread() {
                    if let Some((thread_id_process_mapping, thread_id_distinct_values)) =
                        thread_maps.as_mut()
                    {
                        (thread_id_process_mapping, thread_id_distinct_values)
                    } else {
                        (
                            &mut process_id_process_mapping,
                            &mut process_id_distinct_values,
                        )
                    }
                } else {
                    (
                        &mut process_id_process_mapping,
                        &mut process_id_distinct_values,
                    )
                };
                #[cfg(not(target_os = "linux"))]
                let (id_process_mapping, id_distinct_values) = (
                    &mut process_id_process_mapping,
                    &mut process_id_distinct_values,
                );
                let pid = process.pid;

                if let Some(entry) = id_pid_map.get_mut(id) {
                    entry.push(pid);
                } else {
                    id_pid_map.insert(id.clone(), vec![pid]);
                }

                if let Some(pwd) = id_process_mapping.get_mut(id) {
                    id_distinct_values
                        .entry(id)
                        .or_insert_with(|| DistinctValues::new(pwd))
                        .insert(process);

                    pwd.cpu_usage_percent += process.cpu_usage_percent;

                    match &mut pwd.mem_usage {
                        MemUsage::Percent(usage) => {
                            *usage += process.mem_usage_percent;
                        }
                        MemUsage::Bytes(usage) => {
                            *usage += process.mem_usage;
                        }
                    }

                    pwd.mem_usage_bytes += process.mem_usage;
                    pwd.virtual_mem += process.virtual_mem;
                    pwd.swap_bytes = match (pwd.swap_bytes, process.swap_bytes) {
                        (Some(a), Some(b)) => Some(a + b),
                        (Some(a), None) | (None, Some(a)) => Some(a),
                        (None, None) => None,
                    };

                    #[cfg(target_os = "linux")]
                    {
                        pwd.pss_bytes = match (pwd.pss_bytes, process.pss_bytes) {
                            (Some(a), Some(b)) => Some(a + b),
                            (Some(a), None) | (None, Some(a)) => Some(a),
                            (None, None) => None,
                        };

                        pwd.private_bytes = match (pwd.private_bytes, process.private_bytes) {
                            (Some(a), Some(b)) => Some(a + b),
                            (Some(a), None) | (None, Some(a)) => Some(a),
                            (None, None) => None,
                        };
                    }

                    pwd.rps += process.read_per_sec;
                    pwd.wps += process.write_per_sec;
                    pwd.total_read += process.total_read;
                    pwd.total_write += process.total_write;
                    pwd.time = pwd.time.max(process.time);
                    #[cfg(any(target_os = "linux", target_os = "macos"))]
                    {
                        pwd.num_threads = match (pwd.num_threads, process.num_threads) {
                            (Some(a), Some(b)) => Some(a + b),
                            (Some(a), None) | (None, Some(a)) => Some(a),
                            (None, None) => None,
                        };
                    }
                    #[cfg(feature = "gpu")]
                    {
                        pwd.gpu_usage += process.gpu_util;
                        match &mut pwd.gpu_mem_usage {
                            MemUsage::Percent(usage) => {
                                *usage += process.gpu_mem_percent;
                            }
                            MemUsage::Bytes(usage) => {
                                *usage += process.gpu_mem;
                            }
                        }
                    }

                    pwd.num_similar += 1;
                } else {
                    id_process_mapping.insert(
                        id,
                        ProcWidgetData::from_data(process, is_using_command, is_mem_percent),
                    );
                }
            }

            for (id, distinct_values) in process_id_distinct_values {
                if let Some(pwd) = process_id_process_mapping.get_mut(id) {
                    distinct_values.apply(pwd);
                }
            }

            // If we have a separate thread map, fold it in here.
            #[cfg(target_os = "linux")]
            let mut grouped = process_id_process_mapping.into_values().collect_vec();
            #[cfg(not(target_os = "linux"))]
            let grouped = process_id_process_mapping.into_values().collect_vec();
            #[cfg(target_os = "linux")]
            if let Some((mut thread_id_process_mapping, thread_id_distinct_values)) = thread_maps {
                for (id, distinct_values) in thread_id_distinct_values {
                    if let Some(pwd) = thread_id_process_mapping.get_mut(id) {
                        distinct_values.apply(pwd);
                    }
                }
                grouped.extend(thread_id_process_mapping.into_values());
            }
            grouped
        } else {
            filtered_iter
                .map(|process| ProcWidgetData::from_data(process, is_using_command, is_mem_percent))
                .collect()
        };

        self.id_pid_map = id_pid_map;

        if let Some(column) = self.table.columns.get(self.table.sort_index()) {
            sort_skip_pid_asc(
                column.inner(),
                &mut filtered_data,
                self.table.order(),
                self.table.sort_mode(),
            );
        }

        filtered_data
    }

    #[inline(always)]
    fn get_mut_proc_col(&mut self, index: usize) -> Option<&mut ProcColumn> {
        self.table.columns.get_mut(index).map(|col| col.inner_mut())
    }

    pub fn toggle_mem_percentage(&mut self) {
        if let Some(index) = self.column_mapping.get_index_of(&ProcWidgetColumn::Mem)
            && let Some(mem) = self.get_mut_proc_col(index)
        {
            match mem {
                ProcColumn::MemValue => {
                    *mem = ProcColumn::MemPercent;
                }
                ProcColumn::MemPercent => {
                    *mem = ProcColumn::MemValue;
                }
                _ => unreachable!(),
            }

            self.sort_table.set_data(self.column_text());
            self.force_data_update();
        }
        #[cfg(feature = "gpu")]
        if let Some(index) = self.column_mapping.get_index_of(&ProcWidgetColumn::GpuMem)
            && let Some(mem) = self.get_mut_proc_col(index)
        {
            match mem {
                ProcColumn::GpuMemValue => {
                    *mem = ProcColumn::GpuMemPercent;
                }
                ProcColumn::GpuMemPercent => {
                    *mem = ProcColumn::GpuMemValue;
                }
                _ => unreachable!(),
            }

            self.sort_table.set_data(self.column_text());
            self.force_data_update();
        }
    }

    /// Forces an update of the data stored.
    #[inline]
    pub fn force_data_update(&mut self) {
        self.force_update_data = true;
    }

    /// Forces an entire rerender and update of the data stored.
    #[inline]
    pub fn force_rerender_and_update(&mut self) {
        self.force_rerender = true;
        self.force_update_data = true;
    }

    #[cfg(target_os = "linux")]
    pub fn toggle_k_thread(&mut self) {
        self.hide_k_threads = !self.hide_k_threads;
        self.force_rerender_and_update();
    }

    /// Marks the selected column as hidden, and automatically resets the
    /// selected column to the default sort index and order.
    fn hide_column(&mut self, column: ProcWidgetColumn) {
        if let Some(index) = self.column_mapping.get_index_of(&column)
            && let Some(col) = self.table.columns.get_mut(index)
        {
            col.set_hidden(true);

            if self.table.sort_index() == index {
                self.table.set_sort_index(self.default_sort_index);
                self.table.set_order(self.default_sort_order);
            }
        }
    }

    /// Marks the selected column as shown.
    fn show_column(&mut self, column: ProcWidgetColumn) {
        if let Some(index) = self.column_mapping.get_index_of(&column)
            && let Some(col) = self.table.columns.get_mut(index)
        {
            col.set_hidden(false);
        }
    }

    /// Select a column. If the column is already selected, then just toggle the
    /// sort order.
    pub fn select_column(&mut self, column: ProcWidgetColumn) {
        if let Some(index) = self.column_mapping.get_index_of(&column) {
            self.table.set_sort_index(index);
            self.force_data_update();
        }
    }

    pub fn collapse_current_tree_branch_entry(&mut self) {
        if let ProcWidgetMode::Tree(collapsed) = &mut self.mode
            && let Some(process) = self.table.current_item()
        {
            collapsed.collapse(process.pid);
            self.force_data_update();
        }
    }

    pub fn expand_current_tree_branch_entry(&mut self) {
        if let ProcWidgetMode::Tree(collapsed) = &mut self.mode
            && let Some(process) = self.table.current_item()
        {
            collapsed.expand(process.pid);
            self.force_data_update();
        }
    }

    pub fn toggle_current_tree_branch_entry(&mut self) {
        if let ProcWidgetMode::Tree(collapsed) = &mut self.mode
            && let Some(process) = self.table.current_item()
        {
            collapsed.toggle(process.pid);
            self.force_data_update();
        }
    }

    pub fn toggle_command(&mut self) {
        if let Some(index) = self
            .column_mapping
            .get_index_of(&ProcWidgetColumn::ProcNameOrCommand)
            && let Some(col) = self.table.columns.get_mut(index)
        {
            let inner = col.inner_mut();
            match inner {
                ProcColumn::Name => {
                    *inner = ProcColumn::Command;
                    if let ColumnWidthBounds::Soft { max_percentage, .. } = col.bounds_mut() {
                        *max_percentage = Some(0.5);
                    }
                }
                ProcColumn::Command => {
                    *inner = ProcColumn::Name;
                    if let ColumnWidthBounds::Soft { max_percentage, .. } = col.bounds_mut() {
                        *max_percentage = match self.mode {
                            ProcWidgetMode::Tree { .. } => Some(0.5),
                            ProcWidgetMode::Grouped | ProcWidgetMode::Normal => Some(0.3),
                        };
                    }
                }
                _ => unreachable!(),
            }
            self.sort_table.set_data(self.column_text());
            self.force_rerender_and_update();
        }
    }

    /// Toggles the appropriate columns/settings when tab is pressed.
    ///
    /// If count is enabled, we should set the mode to
    /// [`ProcWidgetMode::Grouped`], and switch off the State
    /// column. We should also move the user off of the column if it was
    /// selected, as that column is now hidden (handled by internal
    /// method calls), and go back to the "defaults".
    ///
    /// Otherwise, if count is disabled, then if the column exists, the
    /// State column should be re-enabled, and the mode switched to
    /// [`ProcWidgetMode::Normal`].
    pub(crate) fn toggle_tab(&mut self) {
        if !matches!(self.mode, ProcWidgetMode::Tree { .. })
            && let Some(index) = self
                .column_mapping
                .get_index_of(&ProcWidgetColumn::PidOrCount)
            && let Some(sort_col) = self.table.columns.get_mut(index)
        {
            let col = sort_col.inner_mut();
            match col {
                ProcColumn::Pid => {
                    *col = ProcColumn::Count;
                    sort_col.default_order = SortOrder::Descending;

                    self.hide_column(ProcWidgetColumn::State);
                    self.mode = ProcWidgetMode::Grouped;
                }
                ProcColumn::Count => {
                    *col = ProcColumn::Pid;
                    sort_col.default_order = SortOrder::Ascending;

                    self.show_column(ProcWidgetColumn::State);
                    self.mode = ProcWidgetMode::Normal;
                }
                _ => unreachable!(),
            }

            self.sort_table.set_data(self.column_text());
            self.force_rerender_and_update();
        }
    }

    pub fn column_text(&self) -> Vec<Cow<'static, str>> {
        self.table
            .columns
            .iter()
            .filter(|c| !c.is_hidden())
            .map(|c| c.inner().text())
            .collect::<Vec<_>>()
    }

    pub fn is_search_enabled(&self) -> bool {
        self.proc_search.search_state.is_enabled
    }

    /// Update the current search query.
    ///
    /// TODO: Maybe debounce this.
    pub fn update_query(&mut self) {
        let current_query = self
            .proc_search
            .search_state
            .input_field_state
            .current_query();

        if current_query.is_empty() {
            self.proc_search.search_state.is_invalid_search = false;
            self.proc_search.search_state.error_message = None;
        } else {
            match parse_query(current_query, &self.proc_search.query_options) {
                Ok(parsed_query) => {
                    self.proc_search.search_state.query = Some(parsed_query);
                    self.proc_search.search_state.is_invalid_search = false;
                    self.proc_search.search_state.error_message = None;
                }
                Err(err) => {
                    self.proc_search.search_state.is_invalid_search = true;
                    self.proc_search.search_state.error_message = Some(err.to_string());
                }
            }
        }
        self.table.state.display_start_index = 0;
        self.table.state.current_index = 0;

        self.force_data_update();
    }

    pub fn clear_search(&mut self) {
        self.proc_search.search_state.reset();
        self.force_data_update();
    }

    /// Sets the [`ProcWidgetState`]'s current sort index to whatever was in the
    /// sort table if possible, then closes the sort table.
    pub(crate) fn use_sort_table_value(&mut self) {
        self.table.set_sort_index(self.sort_table.current_index());
        self.is_sort_open = false;
        self.force_rerender_and_update();
    }

    #[cfg(test)]
    pub(crate) fn test_equality(&self, other: &Self) -> bool {
        self.mode == other.mode
            && self.proc_search.query_options == other.proc_search.query_options
            && self
                .table
                .columns
                .iter()
                .map(|c| c.header())
                .collect::<Vec<_>>()
                == other
                    .table
                    .columns
                    .iter()
                    .map(|c| c.header())
                    .collect::<Vec<_>>()
    }
}

#[inline]
fn sort_skip_pid_asc(
    column: &ProcColumn, data: &mut [ProcWidgetData], order: SortOrder, sort_mode: SortMode,
) {
    let descending = matches!(order, SortOrder::Descending);
    match column {
        ProcColumn::Pid if !descending => {}
        _ => {
            column.sort_data(data, descending, sort_mode);
        }
    }
}

/// Gets a single "row" of the table while in tree mode, taking into account whether it may be collapsed.
fn tree_row_data(
    process: &ProcessHarvest, collapsed: &TreeCollapsed, filtered_tree: &IntHashMap<Pid, Vec<Pid>>,
    process_harvest: &BTreeMap<Pid, ProcessHarvest>, is_using_command: bool, is_mem_percent: bool,
) -> ProcWidgetData {
    let mut row = ProcWidgetData::from_data(process, is_using_command, is_mem_percent);
    if collapsed.is_collapsed(process.pid) {
        let mut descendants = filtered_tree.get(&process.pid).cloned().unwrap_or_default();

        while let Some(pid) = descendants.pop() {
            if let Some(descendant) = process_harvest.get(&pid) {
                cfg_select! {
                    target_os = "linux" => {
                        if !descendant.process_type.is_thread() {
                            row.add(&ProcWidgetData::from_data(
                                descendant,
                                is_using_command,
                                is_mem_percent,
                            ));
                        }
                    }
                    _ => {
                        row.add(&ProcWidgetData::from_data(
                            descendant,
                            is_using_command,
                            is_mem_percent,
                        ));
                    }
                }

                if let Some(children) = filtered_tree.get(&pid) {
                    descendants.extend(children.iter().copied());
                }
            }
        }
    }

    row
}

#[cfg(test)]
mod test {
    use std::time::Duration;

    use super::*;
    use crate::collection::processes::Uid;
    #[cfg(target_os = "linux")]
    use crate::collection::processes::{ProcessHarvest, ProcessType};
    use crate::widgets::MemUsage;

    #[test]
    fn test_proc_sort() {
        let a = ProcWidgetData {
            pid: 1,
            ppid: None,
            id: "A".into(),
            cpu_usage_percent: 0.0,
            mem_usage: MemUsage::Percent(1.1),
            mem_usage_bytes: 100,
            virtual_mem: 100,
            swap_bytes: Some(100),
            #[cfg(target_os = "linux")]
            pss_bytes: Some(100),
            #[cfg(target_os = "linux")]
            private_bytes: Some(50),
            rps: 0,
            wps: 0,
            total_read: 0,
            total_write: 0,
            process_state: "N/A",
            process_char: '?',
            #[cfg(unix)]
            user: Some("root".into()).into(),
            #[cfg(not(target_family = "unix"))]
            user: Some("N/A".into()).into(),
            uid: None.into(),
            #[cfg(unix)]
            gid: None.into(),
            #[cfg(unix)]
            group: None.into(),
            num_similar: 0,
            disabled: false,
            time: Duration::from_secs(0),
            #[cfg(feature = "gpu")]
            gpu_mem_usage: MemUsage::Percent(1.1),
            #[cfg(feature = "gpu")]
            gpu_usage: 0,
            #[cfg(target_os = "linux")]
            process_type: crate::collection::processes::ProcessType::Regular,
            #[cfg(target_os = "linux")]
            container_type: None.into(),
            #[cfg(unix)]
            nice: 0,
            priority: -20,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            num_threads: Some(0),
        };

        let b = ProcWidgetData {
            pid: 2,
            ppid: Some(1),
            id: "B".into(),
            cpu_usage_percent: 1.1,
            mem_usage: MemUsage::Percent(2.2),
            swap_bytes: Some(200),
            ..(a.clone())
        };

        let c = ProcWidgetData {
            pid: 3,
            ppid: Some(1),
            id: "C".into(),
            cpu_usage_percent: 2.2,
            mem_usage: MemUsage::Percent(0.0),
            swap_bytes: Some(50),
            ..(a.clone())
        };

        let d = ProcWidgetData {
            pid: 4,
            ppid: Some(2),
            id: "D".into(),
            cpu_usage_percent: 0.0,
            mem_usage: MemUsage::Percent(0.0),
            swap_bytes: None,
            ..(a.clone())
        };

        let mut data = vec![d.clone(), b.clone(), c.clone(), a.clone()];

        // Assume we had sorted over by pid.
        data.sort_by_key(|p| p.pid);
        sort_skip_pid_asc(
            &ProcColumn::CpuPercent,
            &mut data,
            SortOrder::Descending,
            SortMode::default(),
        );
        assert_eq!(
            [&c, &b, &a, &d].iter().map(|d| d.pid).collect::<Vec<_>>(),
            data.iter().map(|d| d.pid).collect::<Vec<_>>(),
        );

        // Note that the PID ordering for ties is still ascending.
        data.sort_by_key(|p| p.pid);
        sort_skip_pid_asc(
            &ProcColumn::CpuPercent,
            &mut data,
            SortOrder::Ascending,
            SortMode::default(),
        );
        assert_eq!(
            [&a, &d, &b, &c].iter().map(|d| d.pid).collect::<Vec<_>>(),
            data.iter().map(|d| d.pid).collect::<Vec<_>>(),
        );

        data.sort_by_key(|p| p.pid);
        sort_skip_pid_asc(
            &ProcColumn::MemPercent,
            &mut data,
            SortOrder::Descending,
            SortMode::default(),
        );
        assert_eq!(
            [&b, &a, &c, &d].iter().map(|d| d.pid).collect::<Vec<_>>(),
            data.iter().map(|d| d.pid).collect::<Vec<_>>(),
        );

        // Note that the PID ordering for ties is still ascending.
        data.sort_by_key(|p| p.pid);
        sort_skip_pid_asc(
            &ProcColumn::MemPercent,
            &mut data,
            SortOrder::Ascending,
            SortMode::default(),
        );
        assert_eq!(
            [&c, &d, &a, &b].iter().map(|d| d.pid).collect::<Vec<_>>(),
            data.iter().map(|d| d.pid).collect::<Vec<_>>(),
        );

        data.sort_by_key(|p| p.pid);
        sort_skip_pid_asc(
            &ProcColumn::Swap,
            &mut data,
            SortOrder::Descending,
            SortMode::default(),
        );
        assert_eq!(
            vec![2, 1, 3, 4],
            data.iter().map(|process| process.pid).collect::<Vec<_>>(),
        );

        data.sort_by_key(|p| p.pid);
        sort_skip_pid_asc(
            &ProcColumn::Swap,
            &mut data,
            SortOrder::Ascending,
            SortMode::default(),
        );
        assert_eq!(
            vec![4, 3, 1, 2],
            data.iter().map(|process| process.pid).collect::<Vec<_>>(),
        );

        #[cfg(unix)]
        {
            let mut data_gid = vec![a.clone(), b.clone(), c.clone(), d.clone()];
            data_gid[0].gid = Some(1000).into();
            data_gid[1].gid = Some(0).into();
            data_gid[2].gid = Some(500).into();
            data_gid[3].gid = Some(2000).into();

            data_gid.sort_by_key(|p| p.pid);
            sort_skip_pid_asc(
                &ProcColumn::Gid,
                &mut data_gid,
                SortOrder::Ascending,
                SortMode::default(),
            );

            // Sorted by gid ascending: 0, 500, 1000, 2000 => pids: 2, 3, 1, 4
            assert_eq!(
                vec![2, 3, 1, 4],
                data_gid
                    .iter()
                    .map(|process| process.pid)
                    .collect::<Vec<_>>(),
            );

            data_gid.sort_by_key(|p| p.pid);
            sort_skip_pid_asc(
                &ProcColumn::Gid,
                &mut data_gid,
                SortOrder::Descending,
                SortMode::default(),
            );

            // Sorted by gid descending: 2000, 1000, 500, 0 => pids: 4, 1, 3, 2
            assert_eq!(
                vec![4, 1, 3, 2],
                data_gid
                    .iter()
                    .map(|process| process.pid)
                    .collect::<Vec<_>>(),
            );
        }

        #[cfg(unix)]
        {
            let mut data_group = vec![a.clone(), b.clone(), c.clone(), d.clone()];
            data_group[0].group = Some("staff".into()).into();
            data_group[1].group = None.into();
            data_group[2].group = Some("root".into()).into();
            data_group[3].group = Some("wheel".into()).into();

            data_group.sort_by_key(|p| p.pid);
            sort_skip_pid_asc(
                &ProcColumn::Group,
                &mut data_group,
                SortOrder::Ascending,
                SortMode::default(),
            );

            // Sorted by group ascending: N/A, root, staff, wheel => pids: 2, 3, 1, 4
            assert_eq!(
                vec![2, 3, 1, 4],
                data_group
                    .iter()
                    .map(|process| process.pid)
                    .collect::<Vec<_>>(),
            );

            data_group.sort_by_key(|p| p.pid);
            sort_skip_pid_asc(
                &ProcColumn::Group,
                &mut data_group,
                SortOrder::Descending,
                SortMode::default(),
            );

            // Sorted by group descending: wheel, staff, root, N/A => pids: 4, 1, 3, 2
            assert_eq!(
                vec![4, 1, 3, 2],
                data_group
                    .iter()
                    .map(|process| process.pid)
                    .collect::<Vec<_>>(),
            );
        }

        // We have different behaviours for Windows vs. Unix due to the different
        // backing UID types.
        let uids: [Uid; 4] = cfg_select! {
            unix => [1000.into(), 0.into(), 500.into(), 2000.into()],
            target_family = "windows" => {
                // SIDs are ordered by their raw bytes, where each subauthority
                // is little-endian. Keeping the final RID below 256 makes this
                // match numeric order.
                [
                    "S-1-5-21-1-2-3-100",
                    "S-1-5-21-1-2-3-0",
                    "S-1-5-21-1-2-3-50",
                    "S-1-5-21-1-2-3-200",
                ]
                .map(|sid| sid.parse::<sysinfo::Uid>().unwrap().into())
            }
        };

        let mut data_uid = vec![a.clone(), b.clone(), c.clone(), d.clone()];
        for (process, uid) in data_uid.iter_mut().zip(uids) {
            process.uid = Some(uid).into();
        }

        data_uid.sort_by_key(|p| p.pid);
        sort_skip_pid_asc(
            &ProcColumn::Uid,
            &mut data_uid,
            SortOrder::Ascending,
            SortMode::default(),
        );

        // Sorted by uid ascending: 0, 500, 1000, 2000 => pids: 2, 3, 1, 4
        assert_eq!(
            vec![2, 3, 1, 4],
            data_uid
                .iter()
                .map(|process| process.pid)
                .collect::<Vec<_>>(),
        );

        data_uid.sort_by_key(|p| p.pid);
        sort_skip_pid_asc(
            &ProcColumn::Uid,
            &mut data_uid,
            SortOrder::Descending,
            SortMode::default(),
        );

        // Sorted by uid descending: 2000, 1000, 500, 0 => pids: 4, 1, 3, 2
        assert_eq!(
            vec![4, 1, 3, 2],
            data_uid
                .iter()
                .map(|process| process.pid)
                .collect::<Vec<_>>(),
        );
    }

    fn get_columns(table: &ProcessTable) -> Vec<ProcColumn> {
        table
            .columns
            .iter()
            .filter_map(|c| {
                if c.is_hidden() {
                    None
                } else {
                    Some(*c.inner())
                }
            })
            .collect::<Vec<_>>()
    }

    fn init_state(table_config: ProcTableConfig, columns: &[ProcWidgetColumn]) -> ProcWidgetState {
        let config = AppConfigFields::default();
        let styling = Styles::default();
        let columns = Some(columns.iter().cloned().collect());

        ProcWidgetState::new(
            &config,
            ProcWidgetMode::Normal,
            table_config,
            &styling,
            &columns,
        )
    }

    fn init_default_state(columns: &[ProcWidgetColumn]) -> ProcWidgetState {
        init_state(ProcTableConfig::default(), columns)
    }

    #[test]
    fn default_sort_honoured() {
        let init_columns = [
            ProcWidgetColumn::PidOrCount,
            ProcWidgetColumn::ProcNameOrCommand,
            ProcWidgetColumn::Cpu,
            ProcWidgetColumn::Mem,
        ];

        let state_default = init_default_state(&init_columns);
        assert_eq!(
            state_default.table.sort_index(),
            2,
            "default sort should be CPU (index 2 in init_columns)"
        );

        let table_config = ProcTableConfig {
            default_sort: Some(ProcColumn::MemPercent),
            ..Default::default()
        };
        let state_mem = init_state(table_config, &init_columns);
        assert_eq!(state_mem.table.sort_index(), 3);

        let table_config = ProcTableConfig {
            default_sort: Some(ProcColumn::Pid),
            ..Default::default()
        };
        let state_pid = init_state(table_config, &init_columns);
        assert_eq!(state_pid.table.sort_index(), 0);
    }

    #[test]
    fn default_sort_falls_back_when_column_absent() {
        // `default_sort` points at a column the user didn't include. We should
        // fall back to the built-in default rather than panic or pick column 0.
        let init_columns = [
            ProcWidgetColumn::PidOrCount,
            ProcWidgetColumn::ProcNameOrCommand,
            ProcWidgetColumn::Cpu,
        ];

        let table_config = ProcTableConfig {
            default_sort: Some(ProcColumn::MemPercent),
            ..Default::default()
        };
        let state = init_state(table_config, &init_columns);
        assert_eq!(state.table.sort_index(), 2);
    }

    #[test]
    fn custom_columns() {
        let init_columns = vec![
            ProcWidgetColumn::PidOrCount,
            ProcWidgetColumn::ProcNameOrCommand,
            ProcWidgetColumn::Mem,
            ProcWidgetColumn::State,
        ];
        let columns = vec![
            ProcColumn::Pid,
            ProcColumn::Name,
            ProcColumn::MemPercent,
            ProcColumn::State,
        ];
        let state = init_default_state(&init_columns);
        assert_eq!(get_columns(&state.table), columns);
    }

    #[test]
    fn toggle_count_pid() {
        let init_columns = [
            ProcWidgetColumn::PidOrCount,
            ProcWidgetColumn::ProcNameOrCommand,
            ProcWidgetColumn::Mem,
            ProcWidgetColumn::State,
        ];
        let original_columns = vec![
            ProcColumn::Pid,
            ProcColumn::Name,
            ProcColumn::MemPercent,
            ProcColumn::State,
        ];
        let new_columns = vec![ProcColumn::Count, ProcColumn::Name, ProcColumn::MemPercent];

        let mut state = init_default_state(&init_columns);
        assert_eq!(get_columns(&state.table), original_columns);

        // This should hide the state.
        state.toggle_tab();
        assert_eq!(get_columns(&state.table), new_columns);

        // This should re-reveal the state.
        state.toggle_tab();
        assert_eq!(get_columns(&state.table), original_columns);
    }

    #[test]
    fn toggle_count_pid_2() {
        let init_columns = [
            ProcWidgetColumn::ProcNameOrCommand,
            ProcWidgetColumn::Mem,
            ProcWidgetColumn::User,
            ProcWidgetColumn::State,
            ProcWidgetColumn::PidOrCount,
        ];
        let original_columns = vec![
            ProcColumn::Name,
            ProcColumn::MemPercent,
            ProcColumn::User,
            ProcColumn::State,
            ProcColumn::Pid,
        ];
        let new_columns = vec![
            ProcColumn::Name,
            ProcColumn::MemPercent,
            ProcColumn::User,
            ProcColumn::Count,
        ];

        let mut state = init_default_state(&init_columns);
        assert_eq!(get_columns(&state.table), original_columns);

        // This should hide the state.
        state.toggle_tab();
        assert_eq!(get_columns(&state.table), new_columns);

        // This should re-reveal the state.
        state.toggle_tab();
        assert_eq!(get_columns(&state.table), original_columns);
    }

    #[test]
    fn toggle_command() {
        let init_columns = [
            ProcWidgetColumn::PidOrCount,
            ProcWidgetColumn::State,
            ProcWidgetColumn::Mem,
            ProcWidgetColumn::ProcNameOrCommand,
        ];
        let original_columns = vec![
            ProcColumn::Pid,
            ProcColumn::State,
            ProcColumn::MemPercent,
            ProcColumn::Command,
        ];
        let new_columns = vec![
            ProcColumn::Pid,
            ProcColumn::State,
            ProcColumn::MemPercent,
            ProcColumn::Name,
        ];

        let table_config = ProcTableConfig {
            is_command: true,
            ..Default::default()
        };
        let mut state = init_state(table_config, &init_columns);
        assert_eq!(get_columns(&state.table), original_columns);

        state.toggle_command();
        assert_eq!(get_columns(&state.table), new_columns);

        state.toggle_command();
        assert_eq!(get_columns(&state.table), original_columns);
    }

    #[test]
    fn toggle_mem_percentage() {
        let init_columns = [
            ProcWidgetColumn::PidOrCount,
            ProcWidgetColumn::Mem,
            ProcWidgetColumn::State,
            ProcWidgetColumn::ProcNameOrCommand,
        ];
        let original_columns = vec![
            ProcColumn::Pid,
            ProcColumn::MemPercent,
            ProcColumn::State,
            ProcColumn::Name,
        ];
        let new_columns = vec![
            ProcColumn::Pid,
            ProcColumn::MemValue,
            ProcColumn::State,
            ProcColumn::Name,
        ];

        let mut state = init_default_state(&init_columns);
        assert_eq!(get_columns(&state.table), original_columns);

        state.toggle_mem_percentage();
        assert_eq!(get_columns(&state.table), new_columns);

        state.toggle_mem_percentage();
        assert_eq!(get_columns(&state.table), original_columns);
    }

    #[test]
    fn toggle_mem_percentage_2() {
        let init_columns = [
            ProcWidgetColumn::PidOrCount,
            ProcWidgetColumn::Mem,
            ProcWidgetColumn::State,
            ProcWidgetColumn::ProcNameOrCommand,
        ];
        let original_columns = vec![
            ProcColumn::Pid,
            ProcColumn::MemValue,
            ProcColumn::State,
            ProcColumn::Name,
        ];
        let new_columns = vec![
            ProcColumn::Pid,
            ProcColumn::MemPercent,
            ProcColumn::State,
            ProcColumn::Name,
        ];

        let table_config = ProcTableConfig {
            show_memory_as_values: true,
            ..Default::default()
        };
        let mut state = init_state(table_config, &init_columns);
        assert_eq!(get_columns(&state.table), original_columns);

        state.toggle_mem_percentage();
        assert_eq!(get_columns(&state.table), new_columns);

        state.toggle_mem_percentage();
        assert_eq!(get_columns(&state.table), original_columns);
    }

    #[test]
    fn columns_and_is_using_command() {
        let init_columns = [
            ProcWidgetColumn::PidOrCount,
            ProcWidgetColumn::Mem,
            ProcWidgetColumn::State,
            ProcWidgetColumn::ProcNameOrCommand,
        ];
        let original_columns = vec![
            ProcColumn::Pid,
            ProcColumn::MemPercent,
            ProcColumn::State,
            ProcColumn::Command,
        ];

        let table_config = ProcTableConfig {
            is_command: true,
            ..Default::default()
        };
        let mut state = init_state(table_config, &init_columns);
        assert_eq!(get_columns(&state.table), original_columns);
        assert!(state.is_using_command());

        state.toggle_command();
        assert!(!state.is_using_command());

        state.toggle_command();
        assert!(state.is_using_command());
    }

    #[test]
    fn columns_and_is_memory() {
        let init_columns = [
            ProcWidgetColumn::PidOrCount,
            ProcWidgetColumn::Mem,
            ProcWidgetColumn::State,
            ProcWidgetColumn::ProcNameOrCommand,
        ];
        let original_columns = vec![
            ProcColumn::Pid,
            ProcColumn::MemValue,
            ProcColumn::State,
            ProcColumn::Name,
        ];

        let table_config = ProcTableConfig {
            show_memory_as_values: true,
            ..Default::default()
        };
        let mut state = init_state(table_config, &init_columns);
        assert_eq!(get_columns(&state.table), original_columns);
        assert!(!state.is_mem_percent());

        state.toggle_mem_percentage();
        assert!(state.is_mem_percent());

        state.toggle_mem_percentage();
        assert!(!state.is_mem_percent());
    }

    /// Tests toggling if both mem and mem% columns are configured.
    ///
    /// Currently, this test doesn't really do much, since we treat these two
    /// columns as the same - this test is intended for use later when we
    /// might allow both at the same time.
    #[test]
    fn double_memory_sim_toggle() {
        let init_columns = [
            ProcWidgetColumn::Mem,
            ProcWidgetColumn::PidOrCount,
            ProcWidgetColumn::State,
            ProcWidgetColumn::ProcNameOrCommand,
            ProcWidgetColumn::Mem,
        ];
        let original_columns = vec![
            ProcColumn::MemPercent,
            ProcColumn::Pid,
            ProcColumn::State,
            ProcColumn::Name,
        ];
        let new_columns = vec![
            ProcColumn::MemValue,
            ProcColumn::Pid,
            ProcColumn::State,
            ProcColumn::Name,
        ];

        let mut state = init_default_state(&init_columns);
        assert_eq!(get_columns(&state.table), original_columns);

        state.toggle_mem_percentage();
        assert_eq!(get_columns(&state.table), new_columns);

        state.toggle_mem_percentage();
        assert_eq!(get_columns(&state.table), original_columns);
    }

    /// Tests toggling if both pid and count columns are configured.
    ///
    /// Currently, this test doesn't really do much, since we treat these two
    /// columns as the same - this test is intended for use later when we
    /// might allow both at the same time.
    #[test]
    fn pid_and_count_sim_toggle() {
        let init_columns = [
            ProcWidgetColumn::ProcNameOrCommand,
            ProcWidgetColumn::PidOrCount,
            ProcWidgetColumn::Mem,
            ProcWidgetColumn::State,
            ProcWidgetColumn::PidOrCount,
        ];
        let original_columns = vec![
            ProcColumn::Name,
            ProcColumn::Pid,
            ProcColumn::MemPercent,
            ProcColumn::State,
        ];
        let new_columns = vec![ProcColumn::Name, ProcColumn::Count, ProcColumn::MemPercent];

        let mut state = init_default_state(&init_columns);
        assert_eq!(get_columns(&state.table), original_columns);

        // This should hide the state.
        state.toggle_tab();
        assert_eq!(get_columns(&state.table), new_columns);

        // This should re-reveal the state.
        state.toggle_tab();
        assert_eq!(get_columns(&state.table), original_columns);
    }

    /// Tests toggling if both command and name columns are configured.
    ///
    /// Currently, this test doesn't really do much, since we treat these two
    /// columns as the same - this test is intended for use later when we
    /// might allow both at the same time.
    #[test]
    fn command_name_sim_toggle() {
        let init_columns = [
            ProcWidgetColumn::ProcNameOrCommand,
            ProcWidgetColumn::PidOrCount,
            ProcWidgetColumn::State,
            ProcWidgetColumn::Mem,
            ProcWidgetColumn::ProcNameOrCommand,
        ];
        let original_columns = vec![
            ProcColumn::Command,
            ProcColumn::Pid,
            ProcColumn::State,
            ProcColumn::MemPercent,
        ];
        let new_columns = vec![
            ProcColumn::Name,
            ProcColumn::Pid,
            ProcColumn::State,
            ProcColumn::MemPercent,
        ];

        let table_config = ProcTableConfig {
            is_command: true,
            ..Default::default()
        };
        let mut state = init_state(table_config, &init_columns);
        assert_eq!(get_columns(&state.table), original_columns);

        state.toggle_command();
        assert_eq!(get_columns(&state.table), new_columns);

        state.toggle_command();
        assert_eq!(get_columns(&state.table), original_columns);
    }

    /// Sanity test to ensure tree collapse logic works, both when
    /// enabled-by-default or disabled-by-default.
    #[test]
    fn test_tree_collapse() {
        {
            let mut collapsed_by_default = TreeCollapsed::new(true);

            assert!(collapsed_by_default.is_collapsed(1));

            collapsed_by_default.collapse(1);
            assert!(collapsed_by_default.is_collapsed(1));

            collapsed_by_default.expand(1);
            assert!(!collapsed_by_default.is_collapsed(1));

            collapsed_by_default.toggle(1);
            assert!(collapsed_by_default.is_collapsed(1));

            collapsed_by_default.toggle(1);
            assert!(!collapsed_by_default.is_collapsed(1));
        }

        {
            let mut expanded_by_default = TreeCollapsed::new(false);

            assert!(!expanded_by_default.is_collapsed(1));

            expanded_by_default.collapse(1);
            assert!(expanded_by_default.is_collapsed(1));

            expanded_by_default.expand(1);
            assert!(!expanded_by_default.is_collapsed(1));

            expanded_by_default.toggle(1);
            assert!(expanded_by_default.is_collapsed(1));

            expanded_by_default.toggle(1);
            assert!(!expanded_by_default.is_collapsed(1));
        }
    }

    #[test]
    fn test_tree_collapse_sorting() {
        let columns = [ProcWidgetColumn::PidOrCount, ProcWidgetColumn::TotalMem];
        let table_config = ProcTableConfig {
            default_sort: Some(ProcColumn::TotalMem),
            ..Default::default()
        };
        let mut state = init_state(table_config, &columns);
        let collapsed = TreeCollapsed::new(true);
        state.mode = ProcWidgetMode::Tree(collapsed.clone());

        let process_data = {
            let mut process_parent_mapping = IntHashMap::default();
            process_parent_mapping.insert(1, vec![2]);

            ProcessData {
                process_harvest: BTreeMap::from([
                    (
                        1,
                        ProcessHarvest {
                            pid: 1,
                            mem_usage: 10,
                            ..Default::default()
                        },
                    ),
                    (
                        2,
                        ProcessHarvest {
                            pid: 2,
                            parent_pid: Some(1),
                            mem_usage: 200,
                            ..Default::default()
                        },
                    ),
                    (
                        3,
                        ProcessHarvest {
                            pid: 3,
                            mem_usage: 100,
                            ..Default::default()
                        },
                    ),
                ]),
                process_parent_mapping,
                orphan_pids: vec![1, 3],
            }
        };

        let mut stored_data = InnerData::default();
        stored_data.process_data = process_data;

        let tree = state.get_tree_data(&collapsed, &stored_data);
        assert_eq!(
            tree.iter().map(|process| process.pid).collect::<Vec<_>>(),
            vec![1, 3]
        );
        assert_eq!(tree[0].total_mem_bytes(), 210);

        let mut collapsed = TreeCollapsed::new(false);
        collapsed.collapse(2);
        state.mode = ProcWidgetMode::Tree(collapsed.clone());

        let process_data = {
            let mut process_parent_mapping = IntHashMap::default();
            process_parent_mapping.insert(1, vec![2, 3]);
            process_parent_mapping.insert(2, vec![4]);

            ProcessData {
                process_harvest: BTreeMap::from([
                    (
                        1,
                        ProcessHarvest {
                            pid: 1,
                            ..Default::default()
                        },
                    ),
                    (
                        2,
                        ProcessHarvest {
                            pid: 2,
                            parent_pid: Some(1),
                            mem_usage: 5,
                            ..Default::default()
                        },
                    ),
                    (
                        3,
                        ProcessHarvest {
                            pid: 3,
                            parent_pid: Some(1),
                            mem_usage: 100,
                            ..Default::default()
                        },
                    ),
                    (
                        4,
                        ProcessHarvest {
                            pid: 4,
                            parent_pid: Some(2),
                            mem_usage: 200,
                            ..Default::default()
                        },
                    ),
                ]),
                process_parent_mapping,
                orphan_pids: vec![1],
            }
        };

        let mut stored_data = InnerData::default();
        stored_data.process_data = process_data;

        let tree = state.get_tree_data(&collapsed, &stored_data);
        assert_eq!(
            tree.iter().map(|process| process.pid).collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        assert_eq!(tree[1].total_mem_bytes(), 205);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_tree_collapse_linux_skips_threads() {
        let columns = [ProcWidgetColumn::PidOrCount, ProcWidgetColumn::TotalMem];
        let mut state = init_default_state(&columns);
        let collapsed = TreeCollapsed::new(true);
        state.mode = ProcWidgetMode::Tree(collapsed.clone());

        let mut process_parent_mapping = IntHashMap::default();
        process_parent_mapping.insert(1, vec![2, 10]);
        let process_harvest = BTreeMap::from([
            (
                1,
                ProcessHarvest {
                    pid: 1,
                    cpu_usage_percent: 40.0,
                    mem_usage: 100,
                    virtual_mem: 1000,
                    process_type: ProcessType::Regular,
                    ..Default::default()
                },
            ),
            (
                2,
                ProcessHarvest {
                    pid: 2,
                    parent_pid: Some(1),
                    cpu_usage_percent: 20.0,
                    mem_usage: 50,
                    virtual_mem: 500,
                    process_type: ProcessType::Regular,
                    ..Default::default()
                },
            ),
            (
                10,
                ProcessHarvest {
                    pid: 10,
                    parent_pid: Some(1),
                    cpu_usage_percent: 70.0,
                    mem_usage: 100,
                    virtual_mem: 1000,
                    process_type: ProcessType::ProcessThread,
                    ..Default::default()
                },
            ),
        ]);
        let mut stored_data = InnerData::default();
        stored_data.process_data = ProcessData {
            process_harvest,
            process_parent_mapping,
            orphan_pids: vec![1],
        };

        let collapsed_tree = state.get_tree_data(&collapsed, &stored_data);
        assert_eq!(collapsed_tree.len(), 1);
        assert_eq!(collapsed_tree[0].cpu_usage_percent, 60.0);
        assert_eq!(collapsed_tree[0].total_mem_bytes(), 150);
        assert_eq!(collapsed_tree[0].total_virt_bytes(), 1650);

        let expanded = TreeCollapsed::new(false);
        state.mode = ProcWidgetMode::Tree(expanded.clone());
        let expanded_tree = state.get_tree_data(&expanded, &stored_data);
        assert_eq!(expanded_tree.len(), 3);
        assert_eq!(get_pid(&expanded_tree, 10).cpu_usage_percent, 70.0);
        assert_eq!(get_pid(&expanded_tree, 10).total_mem_bytes(), 100);
    }

    #[cfg(target_os = "linux")]
    /// Sanity test to ensure kernel thread processes are toggled
    #[test]
    fn test_toggle_k_threads() {
        let init_columns = [
            ProcWidgetColumn::ProcNameOrCommand,
            ProcWidgetColumn::PidOrCount,
            ProcWidgetColumn::State,
            ProcWidgetColumn::Mem,
            ProcWidgetColumn::ProcNameOrCommand,
        ];
        let mut state = init_default_state(&init_columns);
        let process_harvest = ProcessHarvest {
            pid: 1,
            ..Default::default()
        };
        let k_process_harvest = ProcessHarvest {
            pid: 2,
            process_type: ProcessType::Kernel,
            ..Default::default()
        };
        // test get_normal_data default is filtered by toggle_k_thread
        let mut normal_proc_harvest: BTreeMap<Pid, ProcessHarvest> = BTreeMap::new();
        normal_proc_harvest.insert(1, process_harvest.clone());
        normal_proc_harvest.insert(2, k_process_harvest.clone());
        let default_normal_results = state.get_normal_data(&normal_proc_harvest).len();
        assert!(default_normal_results == 2);
        state.toggle_k_thread();
        let filtered_normal_results = state.get_normal_data(&normal_proc_harvest).len();
        assert!(filtered_normal_results == 1);
        // test that get_normal_data in grouped mode is still filtered
        state.mode = ProcWidgetMode::Grouped;
        let filtered_grouped_results = state.get_normal_data(&normal_proc_harvest).len();
        assert!(filtered_grouped_results == 1);
        // test that get_tree_data is filtered on toggle_k_thread
        let tree_collapsed = TreeCollapsed::new(false);
        state.mode = ProcWidgetMode::Tree(tree_collapsed.clone());
        state.hide_k_threads = false;
        let mut tree_proc_data = ProcessData::default();
        tree_proc_data.process_harvest.insert(1, process_harvest);
        tree_proc_data.process_harvest.insert(2, k_process_harvest);
        tree_proc_data.orphan_pids = vec![1, 2];
        let mut tree_stored_data = InnerData::default();
        tree_stored_data.process_data = tree_proc_data;
        let default_tree_results = state
            .get_tree_data(&tree_collapsed, &tree_stored_data)
            .len();
        assert!(default_tree_results == 2);
        state.toggle_k_thread();
        let filtered_tree_results = state
            .get_tree_data(&tree_collapsed, &tree_stored_data)
            .len();
        assert!(filtered_tree_results == 1);
    }

    fn try_get_pid(grouped_processes: &[ProcWidgetData], pid: Pid) -> Option<&ProcWidgetData> {
        grouped_processes.iter().find(|proc| proc.pid == pid)
    }

    fn get_pid(grouped_processes: &[ProcWidgetData], pid: Pid) -> &ProcWidgetData {
        try_get_pid(grouped_processes, pid).expect("pid exists")
    }

    #[test]
    fn test_grouping_merge_column_behaviour() {
        let init_columns = [
            ProcWidgetColumn::PidOrCount,
            ProcWidgetColumn::ProcNameOrCommand,
            ProcWidgetColumn::User,
        ];
        let mut state = init_default_state(&init_columns);
        state.mode = ProcWidgetMode::Grouped;

        let mut process_harvest = BTreeMap::new();
        for (pid, name, user) in [
            (1, "a", Some("root")),
            (2, "a", Some("root")),
            (3, "b", Some("root")),
            (4, "b", Some("user")),
            (5, "b", None),
        ] {
            process_harvest.insert(
                pid,
                ProcessHarvest {
                    pid,
                    name: name.into(),
                    user: user.map(Into::into),
                    ..Default::default()
                },
            );
        }

        let grouped = state.get_normal_data(&process_harvest);

        assert_eq!(
            get_pid(&grouped, 1).user,
            MergedValue::One(Some("root".into()))
        );
        assert_eq!(get_pid(&grouped, 3).user, MergedValue::Many(3));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_grouping_linux_thread_separation() {
        let columns = [
            ProcWidgetColumn::PidOrCount,
            ProcWidgetColumn::ProcNameOrCommand,
            ProcWidgetColumn::TotalMem,
        ];
        let mut state = init_default_state(&columns);
        state.mode = ProcWidgetMode::Grouped;
        state.threads_enabled = true;

        let process_harvest = BTreeMap::from([
            (
                1,
                ProcessHarvest {
                    pid: 1,
                    name: "same".into(),
                    mem_usage: 100,
                    process_type: ProcessType::Regular,
                    ..Default::default()
                },
            ),
            (
                2,
                ProcessHarvest {
                    pid: 2,
                    parent_pid: Some(1),
                    name: "same".into(),
                    mem_usage: 200,
                    process_type: ProcessType::ProcessThread,
                    ..Default::default()
                },
            ),
        ]);

        let grouped = state.get_normal_data(&process_harvest);
        assert_eq!(grouped.len(), 2);
        assert_eq!(get_pid(&grouped, 1).num_similar, 1);
        assert_eq!(get_pid(&grouped, 2).num_similar, 1);
        assert_eq!(get_pid(&grouped, 1).total_mem_bytes(), 100);
        assert_eq!(get_pid(&grouped, 2).total_mem_bytes(), 200);
        assert_eq!(state.id_pid_map.get("same"), Some(&vec![1, 2]));
    }

    /// Previously forgot to add these when grouping, this is a regression
    /// test for that :/
    #[test]
    fn test_grouping_sums_total_memory_column_values() {
        let columns = [
            ProcWidgetColumn::PidOrCount,
            ProcWidgetColumn::ProcNameOrCommand,
            ProcWidgetColumn::TotalMem,
            ProcWidgetColumn::TotalVirt,
        ];
        let mut state = init_default_state(&columns);
        state.mode = ProcWidgetMode::Grouped;

        let process_harvest = BTreeMap::from([
            (
                1,
                ProcessHarvest {
                    pid: 1,
                    name: "same".into(),
                    mem_usage: 100,
                    virtual_mem: 1000,
                    swap_bytes: Some(10),
                    ..Default::default()
                },
            ),
            (
                2,
                ProcessHarvest {
                    pid: 2,
                    name: "same".into(),
                    mem_usage: 200,
                    virtual_mem: 2000,
                    ..Default::default()
                },
            ),
        ]);

        let grouped = state.get_normal_data(&process_harvest);
        let process = get_pid(&grouped, 1);
        assert_eq!(process.total_mem_bytes(), 310);
        assert_eq!(process.total_virt_bytes(), 3310);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_grouping_pss_and_private_columns() {
        let init_columns = [
            ProcWidgetColumn::PidOrCount,
            ProcWidgetColumn::ProcNameOrCommand,
            ProcWidgetColumn::Pss,
            ProcWidgetColumn::Private,
        ];

        let mut state = init_default_state(&init_columns);
        state.mode = ProcWidgetMode::Grouped;

        let mut process_harvest = BTreeMap::new();
        for (pid, name, pss_bytes, private_bytes) in [
            (1, "a", Some(100), Some(40)),
            (2, "a", Some(200), Some(60)),
            (3, "b", Some(300), Some(70)),
            (4, "b", None, Some(80)),
            (5, "b", Some(100), None),
        ] {
            process_harvest.insert(
                pid,
                ProcessHarvest {
                    pid,
                    name: name.into(),
                    pss_bytes,
                    private_bytes,
                    ..Default::default()
                },
            );
        }

        let grouped = state.get_normal_data(&process_harvest);
        let complete_group = get_pid(&grouped, 1);
        let partial_group = get_pid(&grouped, 3);

        assert_eq!(complete_group.pss_bytes, Some(300));
        assert_eq!(complete_group.private_bytes, Some(100));
        assert_eq!(partial_group.pss_bytes, Some(400));
        assert_eq!(partial_group.private_bytes, Some(150));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_grouping_and_containers() {
        fn container_proc(
            pid: Pid, name: &str, container_type: Option<&'static str>,
        ) -> (Pid, ProcessHarvest) {
            (
                pid,
                ProcessHarvest {
                    pid,
                    name: name.into(),
                    container_type,
                    ..Default::default()
                },
            )
        }

        let init_columns = [
            ProcWidgetColumn::PidOrCount,
            ProcWidgetColumn::ProcNameOrCommand,
        ];
        let mut state = init_default_state(&init_columns);
        state.mode = ProcWidgetMode::Grouped;

        let process_harvest = BTreeMap::from([
            container_proc(1, "all-containerized", Some("Docker")),
            container_proc(2, "all-containerized", Some("Podman")),
            container_proc(3, "partly-containerized", Some("Docker")),
            container_proc(4, "partly-containerized", None),
        ]);

        let grouped = state.get_normal_data(&process_harvest);
        let highlighted = grouped.iter().find(|process| process.pid == 1).unwrap();
        let partly_containerized = grouped.iter().find(|process| process.pid == 3).unwrap();

        assert_eq!(highlighted.container_type, MergedValue::Many(2));
        assert_eq!(partly_containerized.container_type, MergedValue::Many(2));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn test_summed_num_threads() {
        let init_columns = [
            ProcWidgetColumn::PidOrCount,
            ProcWidgetColumn::ProcNameOrCommand,
            ProcWidgetColumn::Threads,
        ];
        let mut state = init_default_state(&init_columns);

        let parent = ProcessHarvest {
            pid: 1,
            name: "a".into(),
            num_threads: Some(3),
            ..Default::default()
        };
        let threads = [10, 11].map(|tid| ProcessHarvest {
            pid: tid,
            parent_pid: Some(1),
            name: "a".into(),
            #[cfg(target_os = "linux")]
            process_type: ProcessType::ProcessThread,
            num_threads: Some(0),
            ..Default::default()
        });
        let child = ProcessHarvest {
            pid: 2,
            parent_pid: Some(1),
            name: "a".into(),
            num_threads: Some(4),
            ..Default::default()
        };

        let mut process_data = ProcessData::default();
        for process in threads.into_iter().chain([parent, child]) {
            process_data.process_harvest.insert(process.pid, process);
        }
        process_data
            .process_parent_mapping
            .insert(1, vec![2, 10, 11]);
        process_data.orphan_pids = vec![1];

        state.mode = ProcWidgetMode::Grouped;
        #[cfg(target_os = "linux")]
        {
            state.threads_enabled = true;
        }
        let grouped = state.get_normal_data(&process_data.process_harvest);
        #[cfg(target_os = "linux")]
        {
            assert_eq!(grouped.len(), 2);
            let process_group = grouped.iter().find(|process| process.pid == 1).unwrap();
            let thread_group = grouped.iter().find(|process| process.pid == 10).unwrap();
            assert_eq!(process_group.num_similar, 2);
            assert_eq!(process_group.num_threads, Some(7));
            assert_eq!(thread_group.num_similar, 2);
            assert_eq!(thread_group.num_threads, Some(0));
        }
        #[cfg(not(target_os = "linux"))]
        {
            assert_eq!(grouped.len(), 1);
            assert_eq!(grouped[0].num_threads, Some(7));
        }

        let mut tree_collapsed = TreeCollapsed::new(false);
        tree_collapsed.collapse(1);
        state.mode = ProcWidgetMode::Tree(tree_collapsed.clone());
        let mut stored_data = InnerData::default();
        stored_data.process_data = process_data;
        let tree = state.get_tree_data(&tree_collapsed, &stored_data);
        assert_eq!(tree.len(), 1);
        assert_eq!(tree[0].num_threads, Some(7));
    }
}
