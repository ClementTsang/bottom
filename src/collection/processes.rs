//! Data collection for processes.
//!
//! For Linux, this is handled by a custom set of functions.
//! For Windows, macOS, FreeBSD, NetBSD, Android, and Linux, this is handled by sysinfo.

#[cfg(any(
    target_os = "linux",
    target_os = "windows",
    target_os = "macos",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "android",
    target_os = "ios"
))]
use sysinfo::ProcessStatus;

cfg_select! {
    target_os = "linux" => {
        pub mod linux;
        pub use self::linux::*;
    }
    target_os = "macos" => {
        pub mod macos;
        pub(crate) use self::macos::*;
    }
    target_os = "windows" => {
        pub mod windows;
        pub use self::windows::*;
    }
    target_os = "freebsd" => {
        pub mod freebsd;
        pub(crate) use self::freebsd::*;
    }
    any(target_os = "netbsd", target_os = "android", target_os = "ios") => {
        pub(crate) struct GenericProcessExt;
        impl UnixProcessExt for GenericProcessExt {}
    }
    _ => {}
}

cfg_select! {
    unix => {
        pub mod unix;
        pub use self::unix::*;
    }
    _ => {}
}

use std::{sync::Arc, time::Duration};

use super::{DataCollector, error::CollectionResult};

cfg_select! {
    target_family = "windows" => {
        /// A Windows process ID.
        pub type Pid = usize;
    }
    unix => {
        /// A UNIX process ID.
        pub type Pid = libc::pid_t;
    }
    _ => {}
}

pub type Bytes = u64;

/// (Extra) data we want when getting process data, to avoid
/// extra overhead when that data isn't requested.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ProcessDataRequestKind {
    pub(crate) get_threads: bool,
    pub(crate) get_swap: bool,
    #[cfg(target_os = "linux")]
    pub(crate) get_container_type: bool,
    #[cfg(target_os = "linux")]
    pub(crate) get_smaps: bool,
}

impl ProcessDataRequestKind {
    pub(crate) fn with_threads(mut self, get_threads: bool) -> Self {
        self.get_threads = get_threads;
        self
    }

    pub(crate) fn with_swap(mut self, get_swap: bool) -> Self {
        self.get_swap = get_swap;
        self
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn with_container_type(mut self, get_container_type: bool) -> Self {
        self.get_container_type = get_container_type;
        self
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn with_smaps(mut self, get_smaps: bool) -> Self {
        self.get_smaps = get_smaps;
        self
    }
}

cfg_select! {
    target_family = "windows" => {
        /// Windows UID (a SID; we reimport sysinfo's).
        type InnerUid = sysinfo::Uid;
    }
    unix => {
        /// Unix UID, pulled from libc.
        type InnerUid = libc::uid_t;
    }
    _ => {}
}

/// A user ID.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Uid {
    inner: InnerUid,
}

impl From<InnerUid> for Uid {
    fn from(inner: InnerUid) -> Self {
        Self { inner }
    }
}

impl Uid {
    /// Returns the inner UID.
    pub fn inner(&self) -> &InnerUid {
        &self.inner
    }
}

impl std::fmt::Display for Uid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        cfg_select! {
            target_family = "windows" => {
                write!(f, "{}", *self.inner)
            }
            unix => {
                write!(f, "{}", self.inner)
            }
        }
    }
}

/// Unix GID, pulled from libc.
#[cfg(unix)]
pub type Gid = libc::gid_t;

#[cfg(target_os = "linux")]
/// The process entry "type".
#[derive(Debug, Clone, Copy, Default)]
pub enum ProcessType {
    /// A regular user process.
    #[default]
    Regular,

    /// A kernel process.
    Kernel,

    /// A thread spawned by a regular user process.
    ProcessThread,
}

#[cfg(target_os = "linux")]
impl ProcessType {
    /// Returns `true` if this is a thread.
    pub fn is_thread(&self) -> bool {
        matches!(self, Self::ProcessThread)
    }

    /// Returns `true` if this is a kernel process.
    pub fn is_kernel(&self) -> bool {
        matches!(self, Self::Kernel)
    }
}

#[derive(Debug, Clone, Default)]
pub struct ProcessHarvest {
    /// The pid of the process.
    pub pid: Pid,

    /// The parent PID of the process. A `parent_pid` of 0 is usually the root.
    pub parent_pid: Option<Pid>,

    /// CPU usage as a percentage.
    pub cpu_usage_percent: f32,

    /// Memory usage as a percentage.
    ///
    /// TODO: Maybe calculate this on usage? Store the total mem along with the
    /// vector of results.
    pub mem_usage_percent: f32,

    /// Memory usage as bytes.
    pub mem_usage: Bytes,

    /// Virtual memory.
    pub virtual_mem: Bytes,

    /// Swapped memory.
    pub swap_bytes: Option<Bytes>,

    /// Proportional Set Size (PSS) of a process. Gotten from `/proc/<PID>/smaps_rollup`.
    ///
    /// See <https://unix.stackexchange.com/questions/33381/getting-information-about-a-process-memory-usage-from-proc-pid-smaps>,
    /// <https://man7.org/linux/man-pages/man5/proc_pid_smaps_rollup.5.html>, and <https://en.wikipedia.org/wiki/Proportional_set_size>
    /// for some info on this.
    #[cfg(target_os = "linux")]
    pub pss_bytes: Option<Bytes>,

    /// Private clean + private dirty memory from `/proc/<PID>/smaps_rollup`.
    ///
    /// See <https://unix.stackexchange.com/questions/33381/getting-information-about-a-process-memory-usage-from-proc-pid-smaps>
    /// and <https://man7.org/linux/man-pages/man5/proc_pid_smaps_rollup.5.html> for some info on this.
    #[cfg(target_os = "linux")]
    pub private_bytes: Option<Bytes>,

    /// The name of the process.
    pub name: String,

    /// The exact command for the process.
    pub command: String,

    /// Bytes read per second.
    pub read_per_sec: Bytes,

    /// Bytes written per second.
    pub write_per_sec: Bytes,

    /// The total number of bytes read by the process.
    pub total_read: Bytes,

    /// The total number of bytes written by the process.
    pub total_write: Bytes,

    /// The current state of the process (e.g. zombie, asleep).
    pub process_state: (&'static str, char),

    /// Cumulative process uptime.
    pub time: Duration,

    /// This is the *effective* user ID of the process.
    /// On Unix it's a numeric UID, while on Windows it's a SID.
    pub uid: Option<Uid>,

    /// This is the process' user.
    pub user: Option<Arc<str>>,

    /// This is the *effective* group ID of the process.
    #[cfg(unix)]
    pub gid: Option<Gid>,

    /// This is the process' group, based on the effective group ID.
    #[cfg(unix)]
    pub group: Option<Arc<str>>,

    /// Gpu memory usage as bytes.
    #[cfg(feature = "gpu")]
    pub gpu_mem: u64,

    /// Gpu memory usage as percentage.
    ///
    /// TODO: Maybe calculate this on usage? Store the total GPU mem along with
    /// the vector of results.
    #[cfg(feature = "gpu")]
    pub gpu_mem_percent: f32,

    /// Gpu utilization as a percentage.
    #[cfg(feature = "gpu")]
    pub gpu_util: u32,

    /// The process entry "type".
    #[cfg(target_os = "linux")]
    pub process_type: ProcessType,

    /// The container name if the process is running under one.
    #[cfg(target_os = "linux")]
    pub container_type: Option<&'static str>,

    /// The nice value (user-settable scheduling hint).
    #[cfg(unix)]
    pub nice: i32,

    /// The kernel scheduling priority.
    pub priority: i32,

    /// The number of threads in the process. `None` if it could not be read
    /// (e.g. on macOS, processes owned by other users without root).
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub num_threads: Option<u32>,
    // TODO: Additional fields
    // pub rss_kb: u64,
    // pub virt_kb: u64,
}

impl DataCollector {
    pub(crate) fn get_processes(&mut self) -> CollectionResult<Vec<ProcessHarvest>> {
        cfg_select! {
            target_os = "linux" => {
                let time_diff = self
                    .data
                    .collection_time
                    .duration_since(self.last_collection_time)
                    .as_millis() as u64;

                linux_process_data(self, time_diff)
            }
            any(
                target_os = "freebsd",
                target_os = "macos",
                target_os = "windows",
                target_os = "android",
                target_os = "netbsd",
                target_os = "ios"
            ) => sysinfo_process_data(self),
            _ => Err(crate::collection::error::CollectionError::Unsupported),
        }
    }
}

/// Pulled from [`ProcessStatus::to_string`] to avoid an alloc.
#[cfg(any(
    target_os = "linux",
    target_os = "windows",
    target_os = "macos",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "android",
    target_os = "ios"
))]
pub(super) fn process_status_str(status: ProcessStatus) -> &'static str {
    cfg_select! {
        target_os = "linux" => match status {
            ProcessStatus::Idle => "Idle",
            ProcessStatus::Run => "Runnable",
            ProcessStatus::Sleep => "Sleeping",
            ProcessStatus::Stop => "Stopped",
            ProcessStatus::Zombie => "Zombie",
            ProcessStatus::Tracing => "Tracing",
            ProcessStatus::Dead => "Dead",
            ProcessStatus::Wakekill => "Wakekill",
            ProcessStatus::Waking => "Waking",
            ProcessStatus::Parked => "Parked",
            ProcessStatus::UninterruptibleDiskSleep => "UninterruptibleDiskSleep",
            _ => "Unknown",
        },
        target_os = "windows" => match status {
            ProcessStatus::Run => "Runnable",
            _ => "Unknown",
        },
        target_os = "macos" => match status {
            ProcessStatus::Idle => "Idle",
            ProcessStatus::Run => "Runnable",
            ProcessStatus::Sleep => "Sleeping",
            ProcessStatus::Stop => "Stopped",
            ProcessStatus::Zombie => "Zombie",
            _ => "Unknown",
        },
        target_os = "freebsd" => match status {
            ProcessStatus::Idle => "Idle",
            ProcessStatus::Run => "Runnable",
            ProcessStatus::Sleep => "Sleeping",
            ProcessStatus::Stop => "Stopped",
            ProcessStatus::Zombie => "Zombie",
            ProcessStatus::Dead => "Dead",
            ProcessStatus::LockBlocked => "LockBlocked",
            _ => "Unknown",
        },
        target_os = "netbsd" => match status {
            ProcessStatus::Idle => "Idle",
            ProcessStatus::Run => "Runnable",
            ProcessStatus::Sleep => "Sleeping",
            ProcessStatus::Stop => "Stopped",
            ProcessStatus::Zombie => "Zombie",
            ProcessStatus::Tracing => "Tracing",
            ProcessStatus::Suspended => "Suspended",
            _ => "Unknown",
        },
        _ => "Unknown",
    }
}
