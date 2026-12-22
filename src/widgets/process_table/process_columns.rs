use std::{borrow::Cow, cmp::Reverse, sync::Arc};

use serde::Deserialize;

use super::{MergedValue, ProcWidgetColumn, ProcWidgetData};
use crate::{
    canvas::components::data_table::{ColumnHeader, SortMode, SortsRow},
    utils::{
        general::sort_partial_fn,
        natural_sort::{natural_str_cmp, natural_str_cmp_insensitive},
    },
};

/// A column in the process widget.
#[derive(Debug, PartialEq, Eq, Copy, Clone, Hash)]
#[cfg_attr(
    feature = "generate_schema",
    derive(schemars::JsonSchema, strum::VariantArray)
)]
pub enum ProcColumn {
    CpuPercent,
    MemValue,
    MemPercent,
    VirtualMem,
    Swap,
    Pid,
    Count,
    Name,
    Command,
    ReadPerSecond,
    WritePerSecond,
    TotalRead,
    TotalWrite,
    State,
    User,
    Uid,
    #[cfg(unix)]
    Gid,
    #[cfg(unix)]
    Group,
    Time,
    #[cfg(unix)]
    Nice,
    Priority,
    #[cfg(feature = "gpu")]
    GpuMemValue,
    #[cfg(feature = "gpu")]
    GpuMemPercent,
    #[cfg(feature = "gpu")]
    GpuUtilPercent,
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

impl ProcColumn {
    /// An ugly hack to generate the JSON schema.
    #[cfg(feature = "generate_schema")]
    pub fn get_schema_names(&self) -> &[&'static str] {
        match self {
            ProcColumn::Pid => &["PID"],
            ProcColumn::Count => &["Count"],
            ProcColumn::Name => &["Name"],
            ProcColumn::Command => &["Command"],
            ProcColumn::CpuPercent => &["CPU%"],
            // TODO: Change this
            ProcColumn::MemValue | ProcColumn::MemPercent => &["Mem", "Mem%", "Memory", "Memory%"],
            ProcColumn::VirtualMem => &["Virt", "Virtual", "VirtMem", "Virtual Memory"],
            ProcColumn::Swap => &["Swap"],
            ProcColumn::ReadPerSecond => &["R/s", "Read", "Rps"],
            ProcColumn::WritePerSecond => &["W/s", "Write", "Wps"],
            ProcColumn::TotalRead => &["T.Read", "TRead", "Total Read"],
            ProcColumn::TotalWrite => &["T.Write", "TWrite", "Total Write"],
            ProcColumn::State => &["State"],
            ProcColumn::User => &["User"],
            ProcColumn::Uid => &["Uid", "UID"],
            #[cfg(unix)]
            ProcColumn::Gid => &["Gid", "GID"],
            #[cfg(unix)]
            ProcColumn::Group => &["Group"],
            ProcColumn::Time => &["Time"],
            #[cfg(unix)]
            ProcColumn::Nice => &["Nice"],
            ProcColumn::Priority => &["Priority"],
            #[cfg(feature = "gpu")]
            // TODO: Change this
            ProcColumn::GpuMemValue | ProcColumn::GpuMemPercent => &["GMem", "GMem%"],
            #[cfg(feature = "gpu")]
            ProcColumn::GpuUtilPercent => &["GPU%"],
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            ProcColumn::Threads => &["Threads"],
            ProcColumn::TotalMem => &["TotalMem", "Total Mem", "Total Memory"],
            ProcColumn::TotalVirt => &[
                "TotalVirt",
                "Total Virt",
                "Total Virtual",
                "Total Virtual Memory",
            ],
            #[cfg(target_os = "linux")]
            ProcColumn::Container => &["Container", "Container Type"],
            #[cfg(target_os = "linux")]
            ProcColumn::Pss => &["PSS"],
            #[cfg(target_os = "linux")]
            ProcColumn::Private => &["Private"],
        }
    }
}

impl ColumnHeader for ProcColumn {
    fn text(&self) -> Cow<'static, str> {
        match self {
            ProcColumn::CpuPercent => "CPU%",
            ProcColumn::MemValue => "Mem",
            ProcColumn::MemPercent => "Mem%",
            ProcColumn::VirtualMem => "Virt",
            ProcColumn::Swap => "Swap",
            ProcColumn::Pid => "PID",
            ProcColumn::Count => "Count",
            ProcColumn::Name => "Name",
            ProcColumn::Command => "Command",
            ProcColumn::ReadPerSecond => "R/s",
            ProcColumn::WritePerSecond => "W/s",
            ProcColumn::TotalRead => "T.Read",
            ProcColumn::TotalWrite => "T.Write",
            ProcColumn::State => "State",
            ProcColumn::User => "User",
            ProcColumn::Uid => "UID", // TODO: For windows, should we switch this to SID?
            #[cfg(unix)]
            ProcColumn::Gid => "GID",
            #[cfg(unix)]
            ProcColumn::Group => "Group",
            ProcColumn::Time => "Time",
            #[cfg(unix)]
            ProcColumn::Nice => "Nice",
            ProcColumn::Priority => "Priority",
            #[cfg(feature = "gpu")]
            ProcColumn::GpuMemValue => "GMem",
            #[cfg(feature = "gpu")]
            ProcColumn::GpuMemPercent => "GMem%",
            #[cfg(feature = "gpu")]
            ProcColumn::GpuUtilPercent => "GPU%",
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            ProcColumn::Threads => "Threads",
            ProcColumn::TotalMem => "TotalMem",
            ProcColumn::TotalVirt => "TotalVirt",
            #[cfg(target_os = "linux")]
            ProcColumn::Container => "Container",
            #[cfg(target_os = "linux")]
            ProcColumn::Pss => "PSS",
            #[cfg(target_os = "linux")]
            ProcColumn::Private => "Private",
        }
        .into()
    }

    fn header(&self) -> Cow<'static, str> {
        match self {
            ProcColumn::CpuPercent => "CPU%(c)".into(),
            ProcColumn::MemValue => "Mem(m)".into(),
            ProcColumn::MemPercent => "Mem%(m)".into(),
            ProcColumn::Pid => "PID(p)".into(),
            ProcColumn::Name => "Name(n)".into(),
            ProcColumn::Command => "Command(n)".into(),
            #[cfg(unix)]
            ProcColumn::Nice => "Nice".into(),
            ProcColumn::Priority => "Priority".into(),
            _ => self.text(),
        }
    }
}

/// Sort by an optional name, such as a user or group.
fn sort_by_name(
    data: &mut [ProcWidgetData], descending: bool, mode: SortMode,
    name: impl Fn(&ProcWidgetData) -> &MergedValue<Arc<str>>,
) {
    match mode {
        SortMode::Lexical => {
            // FIXME: Is there a better way here to keep the
            // to_lowercase? Usually it shouldn't matter but...
            // Also note that names are `Arc` so clones are relatively
            // cheap.
            if descending {
                data.sort_by_cached_key(|pd| Reverse(name(pd).clone()));
            } else {
                data.sort_by_cached_key(|pd| name(pd).clone());
            }
        }
        SortMode::Natural => {
            data.sort_by(|a, b| match (name(a), name(b)) {
                (MergedValue::One(Some(a_name)), MergedValue::One(Some(b_name))) => {
                    let ord = natural_str_cmp(a_name, b_name);
                    if descending { ord.reverse() } else { ord }
                }
                (a_name, b_name) => {
                    // Reverse the comparison result instead of cloning.
                    let ord = a_name.cmp(b_name);
                    if descending { ord.reverse() } else { ord }
                }
            });
        }
    }
}

impl SortsRow for ProcColumn {
    type DataType = ProcWidgetData;

    fn sort_data(&self, data: &mut [ProcWidgetData], descending: bool, mode: SortMode) {
        match self {
            ProcColumn::CpuPercent => {
                data.sort_by(|a, b| {
                    sort_partial_fn(descending)(a.cpu_usage_percent, b.cpu_usage_percent)
                });
            }
            ProcColumn::MemValue | ProcColumn::MemPercent => {
                data.sort_by(|a, b| sort_partial_fn(descending)(&a.mem_usage, &b.mem_usage));
            }
            ProcColumn::VirtualMem => {
                data.sort_by(|a, b| sort_partial_fn(descending)(&a.virtual_mem, &b.virtual_mem));
            }
            ProcColumn::Swap => {
                data.sort_by(|a, b| sort_partial_fn(descending)(&a.swap_bytes, &b.swap_bytes));
            }
            ProcColumn::Pid => {
                data.sort_by(|a, b| sort_partial_fn(descending)(a.pid, b.pid));
            }
            ProcColumn::Count => {
                data.sort_by(|a, b| sort_partial_fn(descending)(a.num_similar, b.num_similar));
            }
            ProcColumn::Name | ProcColumn::Command => match mode {
                SortMode::Lexical => {
                    if descending {
                        data.sort_by_cached_key(|pd| Reverse(pd.id.to_lowercase()));
                    } else {
                        data.sort_by_cached_key(|pd| pd.id.to_lowercase());
                    }
                }
                SortMode::Natural => {
                    // TODO: Is there a better way to do this? Can we be more
                    // performant?
                    data.sort_by(|a, b| {
                        let ord = natural_str_cmp_insensitive(a.id.as_str(), b.id.as_str());
                        if descending { ord.reverse() } else { ord }
                    });
                }
            },
            ProcColumn::ReadPerSecond => {
                data.sort_by(|a, b| sort_partial_fn(descending)(a.rps, b.rps));
            }
            ProcColumn::WritePerSecond => {
                data.sort_by(|a, b| sort_partial_fn(descending)(a.wps, b.wps));
            }
            ProcColumn::TotalRead => {
                data.sort_by(|a, b| sort_partial_fn(descending)(a.total_read, b.total_read));
            }
            ProcColumn::TotalWrite => {
                data.sort_by(|a, b| sort_partial_fn(descending)(a.total_write, b.total_write));
            }
            ProcColumn::State => match mode {
                SortMode::Lexical => {
                    if descending {
                        data.sort_by_cached_key(|pd| Reverse(pd.process_state));
                    } else {
                        data.sort_by_cached_key(|pd| pd.process_state);
                    }
                }
                SortMode::Natural => {
                    data.sort_by(|a, b| {
                        let ord = natural_str_cmp(a.process_state, b.process_state);
                        if descending { ord.reverse() } else { ord }
                    });
                }
            },
            ProcColumn::User => sort_by_name(data, descending, mode, |pd| &pd.user),
            ProcColumn::Uid => {
                data.sort_by(|a, b| sort_partial_fn(descending)(&a.uid, &b.uid));
            }
            #[cfg(unix)]
            ProcColumn::Gid => {
                data.sort_by(|a, b| sort_partial_fn(descending)(&a.gid, &b.gid));
            }
            #[cfg(unix)]
            ProcColumn::Group => sort_by_name(data, descending, mode, |pd| &pd.group),
            ProcColumn::Time => {
                data.sort_by(|a, b| sort_partial_fn(descending)(a.time, b.time));
            }
            ProcColumn::Priority => {
                data.sort_by(|a, b| sort_partial_fn(descending)(a.priority, b.priority));
            }
            #[cfg(unix)]
            ProcColumn::Nice => {
                data.sort_by(|a, b| sort_partial_fn(descending)(a.nice, b.nice));
            }
            #[cfg(feature = "gpu")]
            ProcColumn::GpuMemValue | ProcColumn::GpuMemPercent => {
                data.sort_by(|a, b| {
                    sort_partial_fn(descending)(&a.gpu_mem_usage, &b.gpu_mem_usage)
                });
            }
            #[cfg(feature = "gpu")]
            ProcColumn::GpuUtilPercent => {
                data.sort_by(|a, b| sort_partial_fn(descending)(a.gpu_usage, b.gpu_usage));
            }
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            ProcColumn::Threads => {
                data.sort_by(|a, b| sort_partial_fn(descending)(&a.num_threads, &b.num_threads));
            }
            ProcColumn::TotalMem => {
                data.sort_by(|a, b| {
                    sort_partial_fn(descending)(a.total_mem_bytes(), b.total_mem_bytes())
                });
            }
            ProcColumn::TotalVirt => {
                data.sort_by(|a, b| {
                    sort_partial_fn(descending)(a.total_virt_bytes(), b.total_virt_bytes())
                });
            }
            #[cfg(target_os = "linux")]
            ProcColumn::Container => {
                sort_by_name(data, descending, mode, |pd| &pd.container_type);
            }
            #[cfg(target_os = "linux")]
            ProcColumn::Pss => {
                data.sort_by(|a, b| sort_partial_fn(descending)(&a.pss_bytes, &b.pss_bytes));
            }
            #[cfg(target_os = "linux")]
            ProcColumn::Private => {
                data.sort_by(|a, b| sort_partial_fn(descending)(&a.private_bytes, &b.private_bytes))
            }
        }
    }
}

impl ProcColumn {
    /// Parse a column name, case-insensitively, accepting any of the aliases
    /// recognized in the config file.
    pub fn parse_column_name(name: &str) -> Option<Self> {
        match name.to_lowercase().as_str() {
            "cpu%" => Some(ProcColumn::CpuPercent),
            "mem" | "mem%" | "memory" | "memory%" => Some(ProcColumn::MemPercent),
            "virt" | "virtual" | "virtmem" | "virtual memory" => Some(ProcColumn::VirtualMem),
            "swap" => Some(ProcColumn::Swap),
            "pid" => Some(ProcColumn::Pid),
            "count" => Some(ProcColumn::Count),
            "name" => Some(ProcColumn::Name),
            "command" => Some(ProcColumn::Command),
            "read" | "r/s" | "rps" => Some(ProcColumn::ReadPerSecond),
            "write" | "w/s" | "wps" => Some(ProcColumn::WritePerSecond),
            "tread" | "t.read" | "total read" => Some(ProcColumn::TotalRead),
            "twrite" | "t.write" | "total write" => Some(ProcColumn::TotalWrite),
            "state" => Some(ProcColumn::State),
            "user" => Some(ProcColumn::User),
            "uid" => Some(ProcColumn::Uid),
            #[cfg(unix)]
            "gid" => Some(ProcColumn::Gid),
            #[cfg(unix)]
            "group" => Some(ProcColumn::Group),
            "time" => Some(ProcColumn::Time),
            #[cfg(unix)]
            "nice" => Some(ProcColumn::Nice),
            "priority" => Some(ProcColumn::Priority),
            #[cfg(feature = "gpu")]
            "gmem" | "gmem%" => Some(ProcColumn::GpuMemPercent),
            #[cfg(feature = "gpu")]
            "gpu%" => Some(ProcColumn::GpuUtilPercent),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            "threads" => Some(ProcColumn::Threads),
            "totalmem" | "total mem" | "total memory" => Some(ProcColumn::TotalMem),
            "totalvirt" | "total virt" | "total virtual" | "total virtual memory" => {
                Some(ProcColumn::TotalVirt)
            }
            #[cfg(target_os = "linux")]
            "container" | "container type" => Some(ProcColumn::Container),
            #[cfg(target_os = "linux")]
            "pss" => Some(ProcColumn::Pss),
            #[cfg(target_os = "linux")]
            "private" => Some(ProcColumn::Private),
            _ => None,
        }
    }
}

impl<'de> Deserialize<'de> for ProcColumn {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        ProcColumn::parse_column_name(&value)
            .ok_or_else(|| serde::de::Error::custom("doesn't match any process column name"))
    }
}

impl From<&ProcColumn> for ProcWidgetColumn {
    fn from(value: &ProcColumn) -> Self {
        match value {
            ProcColumn::Pid | ProcColumn::Count => ProcWidgetColumn::PidOrCount,
            ProcColumn::Name | ProcColumn::Command => ProcWidgetColumn::ProcNameOrCommand,
            ProcColumn::CpuPercent => ProcWidgetColumn::Cpu,
            ProcColumn::MemPercent | ProcColumn::MemValue => ProcWidgetColumn::Mem,
            ProcColumn::VirtualMem => ProcWidgetColumn::VirtualMem,
            ProcColumn::Swap => ProcWidgetColumn::Swap,
            ProcColumn::ReadPerSecond => ProcWidgetColumn::ReadPerSecond,
            ProcColumn::WritePerSecond => ProcWidgetColumn::WritePerSecond,
            ProcColumn::TotalRead => ProcWidgetColumn::TotalRead,
            ProcColumn::TotalWrite => ProcWidgetColumn::TotalWrite,
            ProcColumn::State => ProcWidgetColumn::State,
            ProcColumn::User => ProcWidgetColumn::User,
            ProcColumn::Uid => ProcWidgetColumn::Uid,
            #[cfg(unix)]
            ProcColumn::Gid => ProcWidgetColumn::Gid,
            #[cfg(unix)]
            ProcColumn::Group => ProcWidgetColumn::Group,
            ProcColumn::Time => ProcWidgetColumn::Time,
            ProcColumn::Priority => ProcWidgetColumn::Priority,
            #[cfg(unix)]
            ProcColumn::Nice => ProcWidgetColumn::Nice,
            #[cfg(feature = "gpu")]
            ProcColumn::GpuMemPercent | ProcColumn::GpuMemValue => ProcWidgetColumn::GpuMem,
            #[cfg(feature = "gpu")]
            ProcColumn::GpuUtilPercent => ProcWidgetColumn::GpuUtil,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            ProcColumn::Threads => ProcWidgetColumn::Threads,
            ProcColumn::TotalMem => ProcWidgetColumn::TotalMem,
            ProcColumn::TotalVirt => ProcWidgetColumn::TotalVirt,
            #[cfg(target_os = "linux")]
            ProcColumn::Container => ProcWidgetColumn::Container,
            #[cfg(target_os = "linux")]
            ProcColumn::Pss => ProcWidgetColumn::Pss,
            #[cfg(target_os = "linux")]
            ProcColumn::Private => ProcWidgetColumn::Private,
        }
    }
}
