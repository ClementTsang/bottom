use std::{
    borrow::Cow,
    cmp::{Ordering, max},
    fmt::Display,
    num::NonZeroU16,
    ops::Add,
    sync::Arc,
    time::Duration,
};

use concat_string::concat_string;
use ratatui::widgets::Row;

use super::process_columns::ProcColumn;
#[cfg(target_os = "linux")]
use crate::canvas::components::data_table::DataToCellWithState;
#[cfg(unix)]
use crate::collection::processes::Gid;
#[cfg(target_os = "linux")]
use crate::collection::processes::ProcessType;
use crate::{
    canvas::{
        Painter,
        components::data_table::{DataTableColumn, DataToCell},
    },
    collection::processes::{Bytes, Pid, ProcessHarvest, Uid},
    dec_bytes_per_second_string,
    utils::data_units::{GIBI_LIMIT, GIGA_LIMIT, get_binary_bytes, get_decimal_bytes},
};

/// A value that may be merged from multiple processes, such as when grouping.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum MergedValue<T> {
    /// A value shared by all merged processes.
    One(Option<T>),
    /// The number of distinct values across the merged processes.
    Many(usize),
}

impl<T> From<Option<T>> for MergedValue<T> {
    fn from(value: Option<T>) -> Self {
        MergedValue::One(value)
    }
}

impl<T: Display> MergedValue<T> {
    /// Returns the value as a string, or the number of distinct values
    /// followed by `label` if there is more than one.
    fn to_labelled_string(&self, label: &str) -> String {
        match self {
            MergedValue::One(Some(value)) => value.to_string(),
            MergedValue::One(None) => "N/A".to_string(),
            MergedValue::Many(count) => format!("{count} {label}"),
        }
    }
}

#[derive(Clone, Debug)]
enum IdType {
    Name(String),
    Command(String),
}

#[derive(Clone, Debug)]
pub struct Id {
    id_type: IdType,
    prefix: Option<String>,
}

impl From<&'static str> for Id {
    fn from(s: &'static str) -> Self {
        Id {
            id_type: IdType::Name(s.to_string()),
            prefix: None,
        }
    }
}

impl Id {
    /// Returns the ID as a lowercase [`String`], with no prefix. This is
    /// primarily useful for cases like sorting where we treat everything as
    /// the same case (e.g. `Discord` comes before `dkms`).
    pub fn to_lowercase(&self) -> String {
        match &self.id_type {
            IdType::Name(name) => name.to_lowercase(),
            IdType::Command(cmd) => cmd.to_lowercase(),
        }
    }

    /// Return the ID as a borrowed [`str`] with no prefix.
    pub fn as_str(&self) -> &str {
        match &self.id_type {
            IdType::Name(name) => name.as_str(),
            IdType::Command(cmd) => cmd.as_str(),
        }
    }

    /// Returns the ID as a [`String`] with prefix.
    pub fn to_prefixed_string(&self) -> String {
        if let Some(prefix) = &self.prefix {
            concat_string!(
                prefix,
                match &self.id_type {
                    IdType::Name(name) => name,
                    IdType::Command(cmd) => cmd,
                }
            )
        } else {
            match &self.id_type {
                IdType::Name(name) => name.to_string(),
                IdType::Command(cmd) => cmd.to_string(),
            }
        }
    }
}

impl Display for Id {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(PartialEq, Clone, Debug, Copy)]
pub enum MemUsage {
    Percent(f32),
    Bytes(u64),
}

impl Add for MemUsage {
    type Output = Self;

    fn add(self, rhs: Self) -> Self::Output {
        match (self, rhs) {
            (MemUsage::Percent(a), MemUsage::Percent(b)) => MemUsage::Percent(a + b),
            (MemUsage::Bytes(a), MemUsage::Bytes(b)) => MemUsage::Bytes(a + b),
            (MemUsage::Bytes(_), MemUsage::Percent(_))
            | (MemUsage::Percent(_), MemUsage::Bytes(_)) => {
                unreachable!("trying to add together two different memory usage types!")
            }
        }
    }
}

impl PartialOrd for MemUsage {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        match (self, other) {
            (MemUsage::Percent(a), MemUsage::Percent(b)) => a.partial_cmp(b),
            (MemUsage::Bytes(a), MemUsage::Bytes(b)) => a.partial_cmp(b),
            _ => unreachable!(),
        }
    }
}

impl Display for MemUsage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MemUsage::Percent(percent) => f.write_fmt(format_args!("{percent:.1}%")),
            MemUsage::Bytes(bytes) => f.write_str(&binary_byte_string(*bytes)),
        }
    }
}

trait DurationExt {
    fn num_days(&self) -> u64;
    fn num_hours(&self) -> u64;
    fn num_minutes(&self) -> u64;
}

const SECS_PER_DAY: u64 = SECS_PER_HOUR * 24;
const SECS_PER_HOUR: u64 = SECS_PER_MINUTE * 60;
const SECS_PER_MINUTE: u64 = 60;

impl DurationExt for Duration {
    /// Number of full days in this duration.
    #[inline]
    fn num_days(&self) -> u64 {
        self.as_secs() / SECS_PER_DAY
    }

    /// Number of full hours in this duration.
    #[inline]
    fn num_hours(&self) -> u64 {
        self.as_secs() / SECS_PER_HOUR
    }

    /// Number of full minutes in this duration.
    #[inline]
    fn num_minutes(&self) -> u64 {
        self.as_secs() / SECS_PER_MINUTE
    }
}

fn format_time(dur: Duration) -> String {
    if dur.num_days() > 0 {
        format!(
            "{}d {}h {}m",
            dur.num_days(),
            dur.num_hours() % 24,
            dur.num_minutes() % 60
        )
    } else if dur.num_hours() > 0 {
        format!(
            "{}h {}m {}s",
            dur.num_hours(),
            dur.num_minutes() % 60,
            dur.as_secs() % 60
        )
    } else if dur.num_minutes() > 0 {
        format!(
            "{}m {}.{:02}s",
            dur.num_minutes(),
            dur.as_secs() % 60,
            dur.as_millis() % 1000 / 10
        )
    } else {
        format!("{}.{:03}s", dur.as_secs(), dur.as_millis() % 1000)
    }
}

/// Returns a string given a value that is converted to the closest binary
/// variant. If the value is greater than a gibibyte, then it will return a
/// decimal place.
#[inline]
fn binary_byte_string(value: u64) -> String {
    let converted_values = get_binary_bytes(value);
    if value >= GIBI_LIMIT {
        format!("{:.1}{}", converted_values.0, converted_values.1)
    } else {
        format!("{:.0}{}", converted_values.0, converted_values.1)
    }
}

/// Returns a string given a value that is converted to the closest SI-variant.
/// If the value is greater than a giga-X, then it will return a decimal place.
fn dec_bytes_string(value: u64) -> String {
    let converted_values = get_decimal_bytes(value);
    if value >= GIGA_LIMIT {
        format!("{:.1}{}", converted_values.0, converted_values.1)
    } else {
        format!("{:.0}{}", converted_values.0, converted_values.1)
    }
}

#[derive(Clone)]
pub struct ProcWidgetData {
    pub pid: Pid,
    #[allow(dead_code)]
    pub ppid: Option<Pid>,
    pub id: Id,
    pub cpu_usage_percent: f32,
    // TODO: Store both, we need this anyway for showing mem + percent at the same time :/
    pub mem_usage: MemUsage,
    pub mem_usage_bytes: Bytes,
    pub virtual_mem: Bytes,
    pub swap_bytes: Option<Bytes>,
    #[cfg(target_os = "linux")]
    pub pss_bytes: Option<Bytes>,
    #[cfg(target_os = "linux")]
    pub private_bytes: Option<Bytes>,
    pub rps: u64,
    pub wps: u64,
    pub total_read: u64,
    pub total_write: u64,
    pub process_state: &'static str,
    pub process_char: char,
    pub user: MergedValue<Arc<str>>,
    pub uid: MergedValue<Uid>,
    #[cfg(unix)]
    pub gid: MergedValue<Gid>,
    #[cfg(unix)]
    pub group: MergedValue<Arc<str>>,
    pub num_similar: u64,
    pub disabled: bool,
    pub time: Duration,
    #[cfg(feature = "gpu")]
    pub gpu_mem_usage: MemUsage,
    #[cfg(feature = "gpu")]
    pub gpu_usage: u32,
    /// The process "type". Used to colour things.
    #[cfg(target_os = "linux")]
    pub process_type: ProcessType,
    #[cfg(target_os = "linux")]
    pub container_type: MergedValue<Arc<str>>,
    #[cfg(unix)]
    pub nice: i32,
    pub priority: i32,
    /// The number of threads in the process.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub num_threads: Option<u32>,
}

impl ProcWidgetData {
    pub fn from_data(process: &ProcessHarvest, is_command: bool, is_mem_percent: bool) -> Self {
        let id = Id {
            id_type: if is_command {
                IdType::Command(process.command.clone())
            } else {
                IdType::Name(process.name.clone())
            },
            prefix: None,
        };

        let mem_usage = if is_mem_percent {
            MemUsage::Percent(process.mem_usage_percent)
        } else {
            MemUsage::Bytes(process.mem_usage)
        };

        Self {
            pid: process.pid,
            ppid: process.parent_pid,
            id,
            cpu_usage_percent: process.cpu_usage_percent,
            mem_usage,
            mem_usage_bytes: process.mem_usage,
            virtual_mem: process.virtual_mem,
            swap_bytes: process.swap_bytes,
            #[cfg(target_os = "linux")]
            pss_bytes: process.pss_bytes,
            #[cfg(target_os = "linux")]
            private_bytes: process.private_bytes,
            rps: process.read_per_sec,
            wps: process.write_per_sec,
            total_read: process.total_read,
            total_write: process.total_write,
            process_state: process.process_state.0,
            process_char: process.process_state.1,
            user: process.user.clone().into(),
            uid: process.uid.clone().into(),
            #[cfg(unix)]
            gid: process.gid.into(),
            #[cfg(unix)]
            group: process.group.clone().into(),
            num_similar: 1,
            disabled: false,
            time: process.time,
            #[cfg(feature = "gpu")]
            gpu_mem_usage: if is_mem_percent {
                MemUsage::Percent(process.gpu_mem_percent)
            } else {
                MemUsage::Bytes(process.gpu_mem)
            },
            #[cfg(feature = "gpu")]
            gpu_usage: process.gpu_util,
            #[cfg(target_os = "linux")]
            process_type: process.process_type,
            #[cfg(target_os = "linux")]
            container_type: process.container_type.map(Arc::from).into(),
            #[cfg(unix)]
            nice: process.nice,
            priority: process.priority,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            num_threads: process.num_threads,
        }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn prefix(mut self, prefix: Option<String>) -> Self {
        self.id.prefix = prefix;
        self
    }

    pub(crate) fn total_mem_bytes(&self) -> Bytes {
        self.mem_usage_bytes + self.swap_bytes.unwrap_or_default()
    }

    pub(crate) fn total_virt_bytes(&self) -> Bytes {
        self.total_mem_bytes() + self.virtual_mem
    }

    pub fn add(&mut self, other: &Self) {
        self.cpu_usage_percent += other.cpu_usage_percent;
        self.mem_usage = self.mem_usage + other.mem_usage;
        self.mem_usage_bytes += other.mem_usage_bytes;
        self.virtual_mem += other.virtual_mem;
        self.rps += other.rps;
        self.wps += other.wps;
        self.total_read += other.total_read;
        self.total_write += other.total_write;
        self.time = self.time.max(other.time);
        // TODO: Maybe make this built-in so I stop having to repeat it.
        self.swap_bytes = match (self.swap_bytes, other.swap_bytes) {
            (Some(a), Some(b)) => Some(a + b),
            (Some(a), None) | (None, Some(a)) => Some(a),
            (None, None) => None,
        };
        #[cfg(target_os = "linux")]
        {
            self.pss_bytes = match (self.pss_bytes, other.pss_bytes) {
                (Some(a), Some(b)) => Some(a + b),
                (Some(a), None) | (None, Some(a)) => Some(a),
                (None, None) => None,
            };
            self.private_bytes = match (self.private_bytes, other.private_bytes) {
                (Some(a), Some(b)) => Some(a + b),
                (Some(a), None) | (None, Some(a)) => Some(a),
                (None, None) => None,
            };
        }
        #[cfg(feature = "gpu")]
        {
            self.gpu_mem_usage = self.gpu_mem_usage + other.gpu_mem_usage;
            self.gpu_usage += other.gpu_usage;
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            self.num_threads = match (self.num_threads, other.num_threads) {
                (Some(a), Some(b)) => Some(a + b),
                (Some(a), None) | (None, Some(a)) => Some(a),
                (None, None) => None,
            };
        }
    }

    #[cfg(target_os = "linux")]
    fn container_type_string(&self) -> String {
        match &self.container_type {
            MergedValue::One(Some(container_type)) => container_type.to_string(),
            MergedValue::One(None) => "N/A".to_string(),
            MergedValue::Many(_) => "Mixed".to_string(),
        }
    }

    #[cfg(target_os = "linux")]
    fn has_container_type(&self) -> bool {
        matches!(
            &self.container_type,
            MergedValue::One(Some(_)) | MergedValue::Many(_)
        )
    }

    fn to_string(&self, column: &ProcColumn) -> String {
        match column {
            &ProcColumn::Priority => self.priority.to_string(),
            #[cfg(unix)]
            ProcColumn::Nice => self.nice.to_string(),
            ProcColumn::CpuPercent => format!("{:.1}%", self.cpu_usage_percent),
            ProcColumn::MemValue | ProcColumn::MemPercent => self.mem_usage.to_string(),
            ProcColumn::VirtualMem => binary_byte_string(self.virtual_mem),
            ProcColumn::Swap => self
                .swap_bytes
                .map(binary_byte_string)
                .unwrap_or_else(|| "N/A".to_string()),
            ProcColumn::Pid => self.pid.to_string(),
            ProcColumn::Count => self.num_similar.to_string(),
            ProcColumn::Name | ProcColumn::Command => self.id.to_prefixed_string(),
            ProcColumn::ReadPerSecond => dec_bytes_per_second_string(self.rps),
            ProcColumn::WritePerSecond => dec_bytes_per_second_string(self.wps),
            ProcColumn::TotalRead => dec_bytes_string(self.total_read),
            ProcColumn::TotalWrite => dec_bytes_string(self.total_write),
            ProcColumn::State => self.process_char.to_string(),
            ProcColumn::User => self.user.to_labelled_string("users"),
            ProcColumn::Uid => self.uid.to_labelled_string("UIDs"),
            #[cfg(unix)]
            ProcColumn::Gid => self.gid.to_labelled_string("GIDs"),
            #[cfg(unix)]
            ProcColumn::Group => self.group.to_labelled_string("groups"),
            ProcColumn::Time => format_time(self.time),
            #[cfg(feature = "gpu")]
            ProcColumn::GpuMemValue | ProcColumn::GpuMemPercent => self.gpu_mem_usage.to_string(),
            #[cfg(feature = "gpu")]
            ProcColumn::GpuUtilPercent => format!("{:.1}%", self.gpu_usage),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            ProcColumn::Threads => self
                .num_threads
                .map(|n| n.to_string())
                .unwrap_or_else(|| "N/A".to_string()),
            ProcColumn::TotalMem => binary_byte_string(self.total_mem_bytes()),
            ProcColumn::TotalVirt => binary_byte_string(self.total_virt_bytes()),
            #[cfg(target_os = "linux")]
            ProcColumn::Container => self.container_type_string(),
            #[cfg(target_os = "linux")]
            ProcColumn::Pss => self
                .pss_bytes
                .map(binary_byte_string)
                .unwrap_or_else(|| "N/A".to_string()),
            #[cfg(target_os = "linux")]
            ProcColumn::Private => self
                .private_bytes
                .map(binary_byte_string)
                .unwrap_or_else(|| "N/A".to_string()),
        }
    }
}

impl DataToCell<ProcColumn> for ProcWidgetData {
    fn to_cell_text(
        &self, column: &ProcColumn, calculated_width: NonZeroU16,
    ) -> Option<Cow<'static, str>> {
        // TODO: Optimize the string allocations here...
        // TODO: Also maybe just pull in the to_string call but add a variable
        // for the differences.
        Some(match column {
            #[cfg(unix)]
            ProcColumn::Nice => self.nice.to_string().into(),
            &ProcColumn::Priority => self.priority.to_string().into(),
            ProcColumn::CpuPercent => format!("{:.1}%", self.cpu_usage_percent).into(),
            ProcColumn::MemValue | ProcColumn::MemPercent => self.mem_usage.to_string().into(),
            ProcColumn::VirtualMem => binary_byte_string(self.virtual_mem).into(),
            ProcColumn::Swap => self
                .swap_bytes
                .map(binary_byte_string)
                .unwrap_or_else(|| "N/A".to_string())
                .into(),
            ProcColumn::Pid => self.pid.to_string().into(),
            ProcColumn::Count => self.num_similar.to_string().into(),
            ProcColumn::Name | ProcColumn::Command => self.id.to_prefixed_string().into(),
            ProcColumn::ReadPerSecond => dec_bytes_per_second_string(self.rps).into(),
            ProcColumn::WritePerSecond => dec_bytes_per_second_string(self.wps).into(),
            ProcColumn::TotalRead => dec_bytes_string(self.total_read).into(),
            ProcColumn::TotalWrite => dec_bytes_string(self.total_write).into(),
            ProcColumn::State => {
                if calculated_width.get() < 8 {
                    self.process_char.to_string().into()
                } else {
                    self.process_state.into()
                }
            }
            ProcColumn::User => self.user.to_labelled_string("users").into(),
            ProcColumn::Uid => self.uid.to_labelled_string("UIDs").into(),
            #[cfg(unix)]
            ProcColumn::Gid => self.gid.to_labelled_string("GIDs").into(),
            #[cfg(unix)]
            ProcColumn::Group => self.group.to_labelled_string("groups").into(),
            ProcColumn::Time => format_time(self.time).into(),
            #[cfg(feature = "gpu")]
            ProcColumn::GpuMemValue | ProcColumn::GpuMemPercent => {
                self.gpu_mem_usage.to_string().into()
            }
            #[cfg(feature = "gpu")]
            ProcColumn::GpuUtilPercent => format!("{:.1}%", self.gpu_usage).into(),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            ProcColumn::Threads => self
                .num_threads
                .map(|n| n.to_string())
                .unwrap_or_else(|| "N/A".to_string())
                .into(),
            ProcColumn::TotalMem => binary_byte_string(self.total_mem_bytes()).into(),
            ProcColumn::TotalVirt => binary_byte_string(self.total_virt_bytes()).into(),
            #[cfg(target_os = "linux")]
            ProcColumn::Container => self.container_type_string().into(),
            #[cfg(target_os = "linux")]
            ProcColumn::Pss => self
                .pss_bytes
                .map(binary_byte_string)
                .unwrap_or_else(|| "N/A".to_string())
                .into(),
            #[cfg(target_os = "linux")]
            ProcColumn::Private => self
                .private_bytes
                .map(binary_byte_string)
                .unwrap_or_else(|| "N/A".to_string())
                .into(),
        })
    }

    #[cfg(target_os = "linux")]
    #[inline(always)]
    fn style_cell(&self, column: &ProcColumn, painter: &Painter) -> Option<ratatui::style::Style> {
        match column {
            ProcColumn::Name | ProcColumn::Command if self.process_type.is_thread() => {
                Some(painter.styles.thread_text_style)
            }
            _ => None,
        }
    }

    #[inline(always)]
    fn style_row<'a>(&self, row: Row<'a>, painter: &Painter) -> Row<'a> {
        if self.disabled {
            row.style(painter.styles.disabled_text_style)
        } else {
            row
        }
    }

    fn column_widths<C: DataTableColumn<ProcColumn>>(data: &[Self], columns: &[C]) -> Vec<u16>
    where
        Self: Sized,
    {
        let mut widths = vec![0; columns.len()];

        for d in data {
            for (w, c) in widths.iter_mut().zip(columns) {
                *w = max(*w, d.to_string(c.inner()).len() as u16);
            }
        }

        widths
    }
}

#[cfg(target_os = "linux")]
impl DataToCellWithState<ProcColumn, bool> for ProcWidgetData {
    fn style_cell_with_state(
        &self, column: &ProcColumn, painter: &Painter, highlight_containers: &bool,
    ) -> Option<ratatui::style::Style> {
        self.style_cell(column, painter).or_else(|| {
            if matches!(column, ProcColumn::Name | ProcColumn::Command)
                && *highlight_containers
                && self.has_container_type()
            {
                Some(painter.styles.container_text_style)
            } else {
                None
            }
        })
    }
}

#[cfg(test)]
mod test {
    use std::time::Duration;

    use super::*;
    use crate::utils::data_units::*;

    #[test]
    fn test_format_time() {
        const ONE_DAY: u64 = 24 * 60 * 60;

        assert_eq!(format_time(Duration::from_millis(500)), "0.500s");
        assert_eq!(format_time(Duration::from_millis(900)), "0.900s");
        assert_eq!(format_time(Duration::from_secs(1)), "1.000s");
        assert_eq!(format_time(Duration::from_secs(10)), "10.000s");
        assert_eq!(format_time(Duration::from_secs(60)), "1m 0.00s");
        assert_eq!(format_time(Duration::from_secs(61)), "1m 1.00s");
        assert_eq!(format_time(Duration::from_secs(600)), "10m 0.00s");
        assert_eq!(format_time(Duration::from_secs(601)), "10m 1.00s");
        assert_eq!(format_time(Duration::from_secs(3600)), "1h 0m 0s");
        assert_eq!(format_time(Duration::from_secs(3601)), "1h 0m 1s");
        assert_eq!(format_time(Duration::from_secs(3660)), "1h 1m 0s");
        assert_eq!(format_time(Duration::from_secs(3661)), "1h 1m 1s");
        assert_eq!(format_time(Duration::from_secs(ONE_DAY - 1)), "23h 59m 59s");
        assert_eq!(format_time(Duration::from_secs(ONE_DAY)), "1d 0h 0m");
        assert_eq!(format_time(Duration::from_secs(ONE_DAY + 1)), "1d 0h 0m");
        assert_eq!(format_time(Duration::from_secs(ONE_DAY + 60)), "1d 0h 1m");
        assert_eq!(
            format_time(Duration::from_secs(ONE_DAY + 3600 - 1)),
            "1d 0h 59m"
        );
        assert_eq!(format_time(Duration::from_secs(ONE_DAY + 3600)), "1d 1h 0m");
        assert_eq!(
            format_time(Duration::from_secs(ONE_DAY * 365 - 1)),
            "364d 23h 59m"
        );
    }

    #[test]
    fn test_binary_byte_string() {
        assert_eq!(binary_byte_string(0), "0B".to_string());
        assert_eq!(binary_byte_string(1), "1B".to_string());
        assert_eq!(binary_byte_string(1000), "1000B".to_string());
        assert_eq!(binary_byte_string(1023), "1023B".to_string());
        assert_eq!(binary_byte_string(KIBI_LIMIT), "1KiB".to_string());
        assert_eq!(binary_byte_string(KIBI_LIMIT + 1), "1KiB".to_string());
        assert_eq!(binary_byte_string(MEBI_LIMIT), "1MiB".to_string());
        assert_eq!(binary_byte_string(GIBI_LIMIT), "1.0GiB".to_string());
        assert_eq!(binary_byte_string(2 * GIBI_LIMIT), "2.0GiB".to_string());
        assert_eq!(
            binary_byte_string((2.5 * GIBI_LIMIT as f64) as u64),
            "2.5GiB".to_string()
        );
        assert_eq!(
            binary_byte_string((10.34 * TEBI_LIMIT as f64) as u64),
            "10.3TiB".to_string()
        );
        assert_eq!(
            binary_byte_string((10.36 * TEBI_LIMIT as f64) as u64),
            "10.4TiB".to_string()
        );
    }

    #[test]
    fn test_swap_addition() {
        let process = ProcessHarvest {
            swap_bytes: Some(100),
            ..Default::default()
        };
        let other = ProcessHarvest {
            swap_bytes: Some(200),
            ..Default::default()
        };
        let mut data = ProcWidgetData::from_data(&process, false, false);
        let other = ProcWidgetData::from_data(&other, false, false);

        data.add(&other);
        assert_eq!(data.swap_bytes, Some(300));

        let unknown = ProcWidgetData::from_data(&ProcessHarvest::default(), false, false);
        data.add(&unknown);
        assert_eq!(data.swap_bytes, Some(300));

        let known = ProcWidgetData::from_data(&process, false, false);
        let mut unknown = ProcWidgetData::from_data(&ProcessHarvest::default(), false, false);
        unknown.add(&known);
        assert_eq!(unknown.swap_bytes, Some(100));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn test_num_threads_addition() {
        let process = ProcessHarvest {
            num_threads: Some(3),
            ..Default::default()
        };
        let other = ProcessHarvest {
            num_threads: Some(4),
            ..Default::default()
        };
        let mut data = ProcWidgetData::from_data(&process, false, false);
        data.add(&ProcWidgetData::from_data(&other, false, false));
        assert_eq!(data.num_threads, Some(7));

        let unknown = ProcessHarvest::default();
        data.add(&ProcWidgetData::from_data(&unknown, false, false));
        assert_eq!(data.num_threads, Some(7));

        let mut unknown = ProcWidgetData::from_data(&unknown, false, false);
        unknown.add(&ProcWidgetData::from_data(
            &ProcessHarvest::default(),
            false,
            false,
        ));
        assert_eq!(unknown.num_threads, None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_container_type_cell_values() {
        let process = ProcessHarvest {
            container_type: Some("Docker"),
            ..Default::default()
        };
        let data = ProcWidgetData::from_data(&process, false, false);
        assert_eq!(data.to_string(&ProcColumn::Container), "Docker");

        let unknown = ProcWidgetData::from_data(&ProcessHarvest::default(), false, false);
        assert_eq!(unknown.to_string(&ProcColumn::Container), "N/A");

        let mut mixed = data;
        mixed.container_type = MergedValue::Many(2);
        assert_eq!(mixed.to_string(&ProcColumn::Container), "Mixed");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_highlighting_containers_merged() {
        let containerized = ProcWidgetData::from_data(
            &ProcessHarvest {
                container_type: Some("Docker"),
                ..Default::default()
            },
            false,
            false,
        );
        assert!(containerized.has_container_type());

        let unrecognized = ProcWidgetData::from_data(&ProcessHarvest::default(), false, false);
        assert!(!unrecognized.has_container_type());

        let mut mixed = containerized;
        mixed.container_type = MergedValue::Many(2);
        assert!(mixed.has_container_type());
    }
}
