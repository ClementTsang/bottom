//! A collection of functions/utilities to get Intel GPU data.
//!
//! Note this currently only works on Linux. For Linux, we support both the
//! `i915` and `xe` DRM drivers. For more info, see <https://docs.kernel.org/gpu/drm-usage-stats.html>
//! for info on the fdinfo format.

mod i915;
mod xe;

use std::{
    cell::RefCell,
    fs::{File, OpenOptions},
    num::NonZeroU64,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use crate::{
    app::layout_manager::UsedWidgets,
    collection::{
        GpuKey,
        linux::drm::{
            collect_drm_fdinfo, enumerate_drm_devices, get_drm_render_nodes, get_pci_address,
        },
        memory::MemData,
        processes::Pid,
    },
    utils::int_hash::{IntHashMap, IntHashSet},
};

/// Which DRM driver backs a given Intel device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IntelDriver {
    I915,
    Xe,
}

impl IntelDriver {
    /// The kernel module name, i.e. the `/sys/module/<name>` directory.
    const fn module(self) -> &'static str {
        match self {
            IntelDriver::I915 => "i915",
            IntelDriver::Xe => "xe",
        }
    }

    /// Accumulate a single fdinfo keyword/value pair into a process's usage.
    fn accumulate_fdinfo(self, usage: &mut IntelGpuProc, entry: (&str, u64)) {
        match self {
            IntelDriver::I915 => i915::accumulate_fdinfo(usage, entry),
            IntelDriver::Xe => xe::accumulate_fdinfo(usage, entry),
        }
    }

    fn compute_util(self, prev: &IntelGpuProc, cur: &IntelGpuProc, interval: &Duration) -> u32 {
        match self {
            IntelDriver::I915 => i915::compute_util(prev, cur, interval),
            IntelDriver::Xe => xe::compute_util(prev, cur),
        }
    }

    /// The elapsed time for an engine class between two samples, in the same
    /// units as [`IntelGpuProc::busy`].
    fn engine_elapsed(
        self, prev: &IntelGpuProc, cur: &IntelGpuProc, class: usize, interval: &Duration,
    ) -> f64 {
        match self {
            IntelDriver::I915 => i915::engine_elapsed(interval),
            IntelDriver::Xe => xe::engine_elapsed(prev, cur, class),
        }
    }

    /// Query a device's memory regions, returning the raw query response.
    fn query_mem_regions(self, file: &File) -> Option<Vec<u8>> {
        match self {
            IntelDriver::I915 => i915::query_mem_regions(file),
            IntelDriver::Xe => xe::query_mem_regions(file),
        }
    }

    /// Parse a memory regions query response. Returns `None` if the device has
    /// no device-local memory.
    fn parse_vram(self, buffer: &[u8]) -> Option<IntelGpuMemory> {
        match self {
            IntelDriver::I915 => i915::parse_vram(buffer),
            IntelDriver::Xe => xe::parse_vram(buffer),
        }
    }
}

/// Intel GPU data.
///
/// TODO: May be able to clean up some of these, Option<Vec> for example is a
/// bit redundant.
pub struct IntelGpuData {
    pub memory: Option<Vec<(GpuKey, MemData)>>,
    pub process_data: Option<(u64, Vec<IntHashMap<Pid, (u64, u32)>>)>,
    pub overall_utilization: Option<Vec<(GpuKey, f32)>>,
}

/// Intel GPU VRAM usage.
pub struct IntelGpuMemory {
    pub total: u64,
    /// `None` if usage can't be determined, e.g. without CAP_PERFMON.
    pub used: Option<u64>,
}

/// Per-process accumulator. It holds fields for *both* drivers; only the subset
/// relevant to the device's driver is ever populated (see
/// [`get_intel_fdinfo`]).
#[derive(Debug, Clone, Default, Eq, PartialEq)]
struct IntelGpuProc {
    /// Per-engine-class busy counters (accumulating). i915 reports nanoseconds,
    /// xe reports cycles.
    busy: [u64; NUM_ENGINE_CLASSES],
    /// xe: per-engine-class elapsed cycle counters.
    total_cycles: [u64; NUM_ENGINE_CLASSES],
    /// Per-engine-class engine count. 0 means unreported, which implies 1.
    capacity: [u64; NUM_ENGINE_CLASSES],
    /// Per-process device-local GPU memory (VRAM), in bytes.
    mem_local: u64,
    /// i915: per-process GPU memory in shared system RAM, in bytes.
    mem_system: u64,
}

const NUM_ENGINE_CLASSES: usize = 5;

const DRM_IOCTL_BASE: u8 = b'd';
const DRM_COMMAND_BASE: u8 = 0x40;

/// `enum drm_i915_gem_memory_class` and `enum drm_xe_memory_class` both use 1
/// for device-local memory.
const MEMORY_CLASS_DEVICE: u16 = 1;

/// The size of both `struct drm_i915_memory_region_info` and `struct
/// drm_xe_mem_region`.
const MEM_REGION_SIZE: usize = 88;

impl IntelGpuProc {
    /// Accumulate a per-engine-class fdinfo value, if `keyword` is one.
    fn add_engine_stat(&mut self, engines: &[&str; NUM_ENGINE_CLASSES], keyword: &str, value: u64) {
        let class_of = |prefix: &str| {
            let name = keyword.strip_prefix(prefix)?;
            engines.iter().position(|engine| *engine == name)
        };

        if let Some(class) = class_of("drm-engine-capacity-") {
            self.capacity[class] = self.capacity[class].max(value);
        } else if let Some(class) = class_of("drm-engine-").or_else(|| class_of("drm-cycles-")) {
            self.busy[class] += value;
        } else if let Some(class) = class_of("drm-total-cycles-") {
            // This is a GPU timestamp rather than a per-client counter, so
            // don't sum it across a process's clients.
            self.total_cycles[class] = self.total_cycles[class].max(value);
        }
    }

    /// The GPU memory to report for this process, in bytes. If the device has
    /// VRAM, only VRAM is counted, as it's compared against the VRAM total.
    fn mem_used(&self, has_vram: bool) -> u64 {
        if has_vram {
            self.mem_local
        } else {
            self.mem_local + self.mem_system
        }
    }
}

/// Per-device state for VRAM queries.
enum VramSource {
    /// An open render node to query.
    Node(File),
    /// The device was queried successfully but has no device-local memory
    /// (e.g. integrated GPUs), so it isn't re-queried every refresh.
    NoVram,
}

// TODO: This is kind of a hack.
thread_local! {
    static PREV_PROC_DATA: RefCell<HashMap<PathBuf, IntHashMap<Pid, IntelGpuProc>>> = RefCell::new(HashMap::default());
    static LAST_CLEAN_COUNTER: RefCell<u32> = const { RefCell::new(0) };
    static VRAM_SOURCES: RefCell<HashMap<PathBuf, VramSource>> = RefCell::new(HashMap::default());
}

/// Apparently there's no marketing name to grab...?
///
/// TODO: Investigate this properly.
fn get_intel_name() -> String {
    "Intel GPU".to_string()
}

/// The fraction of each engine class's time spent on a client's work between
/// two samples.
fn engine_busy_fractions(
    driver: IntelDriver, prev: &IntelGpuProc, cur: &IntelGpuProc, interval: &Duration,
) -> [f64; NUM_ENGINE_CLASSES] {
    std::array::from_fn(|class| {
        let busy = cur.busy[class].saturating_sub(prev.busy[class]);
        let elapsed = driver.engine_elapsed(prev, cur, class, interval);

        if elapsed > 0.0 {
            busy as f64 / elapsed
        } else {
            0.0
        }
    })
}

/// Overall GPU utilization as a percentage, taken as the busiest engine class
/// (normalized by the number of engines in that class).
fn busiest_engine_util(
    busy: &[f64; NUM_ENGINE_CLASSES], capacity: &[u64; NUM_ENGINE_CLASSES],
) -> f32 {
    let busiest = busy
        .iter()
        .zip(capacity)
        .map(|(busy, capacity)| busy / *capacity as f64)
        .fold(0.0, f64::max);

    (busiest.clamp(0.0, 1.0) * 100.0) as f32
}

/// VRAM used for a device.
fn get_intel_vram(device_path: &Path, driver: IntelDriver) -> Option<IntelGpuMemory> {
    VRAM_SOURCES.with_borrow_mut(|sources| {
        if !sources.contains_key(device_path) {
            let node = open_render_node(device_path)?;
            sources.insert(device_path.to_path_buf(), VramSource::Node(node));
        }

        let VramSource::Node(node) = sources.get(device_path)? else {
            return None;
        };

        let Some(buffer) = driver.query_mem_regions(node) else {
            // This may be transient, so reopen and retry on the next refresh.
            sources.remove(device_path);
            return None;
        };

        let vram = driver.parse_vram(&buffer);

        if vram.is_none() {
            sources.insert(device_path.to_path_buf(), VramSource::NoVram);
        }

        vram
    })
}

/// Open one of a device's render nodes. Primary (`card*`) nodes are avoided,
/// as opening one when there is no DRM master makes us the master.
fn open_render_node(device_path: &Path) -> Option<File> {
    get_drm_render_nodes(device_path)?
        .iter()
        .filter(|node| {
            node.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("render"))
        })
        .find_map(|node| OpenOptions::new().read(true).write(true).open(node).ok())
}

fn read_u16(buffer: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_ne_bytes(
        buffer.get(offset..offset + 2)?.try_into().ok()?,
    ))
}

fn read_u32(buffer: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_ne_bytes(
        buffer.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

fn read_u64(buffer: &[u8], offset: usize) -> Option<u64> {
    Some(u64::from_ne_bytes(
        buffer.get(offset..offset + 8)?.try_into().ok()?,
    ))
}

/// Sum the device-local regions of a memory regions query response. Each
/// region starts with a `u16` memory class, followed by two `u64`s at offsets
/// 8 and 16; these are passed to `region_usage` to get the `(total, used)`
/// bytes of that region.
///
/// Returns `None` if there are no device-local regions.
fn sum_device_regions(
    buffer: &[u8], header_size: usize, region_usage: impl Fn(u64, u64) -> (u64, u64),
) -> Option<IntelGpuMemory> {
    let num_regions = usize::try_from(read_u32(buffer, 0)?).ok()?;
    let mut total = 0;
    let mut used = 0;

    for index in 0..num_regions {
        let offset = header_size + index * MEM_REGION_SIZE;

        if read_u16(buffer, offset)? != MEMORY_CLASS_DEVICE {
            continue;
        }

        let (region_total, region_used) = region_usage(
            read_u64(buffer, offset + 8)?,
            read_u64(buffer, offset + 16)?,
        );
        total += region_total;
        used += region_used;
    }

    // Both drivers report no usage without CAP_PERFMON (on xe, only on older
    // kernels), so treat 0 as unknown.
    (total > 0).then_some(IntelGpuMemory {
        total,
        used: (used > 0).then_some(used),
    })
}

fn get_intel_fdinfo(
    device_path: &Path, driver: IntelDriver,
) -> Option<IntHashMap<Pid, IntelGpuProc>> {
    let drm_paths = get_drm_render_nodes(device_path)?;

    collect_drm_fdinfo(&drm_paths, |usage: &mut IntelGpuProc, entry| {
        driver.accumulate_fdinfo(usage, entry)
    })
}

pub fn get_intel_gpu_data(
    widgets_to_harvest: &UsedWidgets, prev_time: Instant,
) -> Option<IntelGpuData> {
    // TODO: Add caching for this.
    let mut i915_devices: Vec<PathBuf> = vec![];
    let mut xe_devices: Vec<PathBuf> = vec![];

    if let Some(paths) = enumerate_drm_devices(IntelDriver::I915.module()) {
        i915_devices.extend(paths);
    }

    if let Some(paths) = enumerate_drm_devices(IntelDriver::Xe.module()) {
        xe_devices.extend(paths);
    }

    if i915_devices.is_empty() && xe_devices.is_empty() {
        return None;
    }

    let interval = Instant::now().duration_since(prev_time);
    let num_gpus = i915_devices.len() + xe_devices.len();
    let mut mem_vec = Vec::with_capacity(num_gpus);
    let mut proc_vec = Vec::with_capacity(num_gpus);
    let mut overall_util_vec = Vec::with_capacity(num_gpus);
    let mut total_mem = 0;

    let device_path_set = i915_devices
        .iter()
        .chain(xe_devices.iter())
        .collect::<HashSet<_>>();
    PREV_PROC_DATA.with_borrow_mut(|prev_proc_data| {
        prev_proc_data.retain(|k, _| device_path_set.contains(k));
    });
    VRAM_SOURCES.with_borrow_mut(|sources| {
        sources.retain(|k, _| device_path_set.contains(k));
    });

    let devices = [
        (IntelDriver::I915, i915_devices),
        (IntelDriver::Xe, xe_devices),
    ];

    for (device_path, driver) in devices.into_iter().flat_map(|(driver, devices)| {
        devices
            .into_iter()
            .map(move |device_path| (device_path, driver))
    }) {
        let key = get_pci_address(&device_path).map(|address| GpuKey {
            address,
            name: get_intel_name(),
        });

        let vram = if widgets_to_harvest.use_mem || widgets_to_harvest.use_proc {
            get_intel_vram(&device_path, driver)
        } else {
            None
        };

        if let Some(mem) = &vram {
            if widgets_to_harvest.use_mem
                && let Some(key) = &key
                && let Some(total_bytes) = NonZeroU64::new(mem.total)
                && let Some(used_bytes) = mem.used
            {
                mem_vec.push((
                    key.clone(),
                    MemData {
                        total_bytes,
                        used_bytes,
                    },
                ));
            }

            total_mem += mem.total;
        }

        if (widgets_to_harvest.use_proc || widgets_to_harvest.use_gpu_graph)
            && let Some(procs) = get_intel_fdinfo(&device_path, driver)
        {
            PREV_PROC_DATA.with_borrow_mut(|prev_proc_data| {
                let has_prev_sample = prev_proc_data.contains_key(&device_path);
                let prev_fdinfo = prev_proc_data.entry(device_path).or_default();
                let mut seen_pids = IntHashSet::default();
                let mut engine_busy = [0.0; NUM_ENGINE_CLASSES];
                let mut engine_capacity = [1; NUM_ENGINE_CLASSES];

                let mut procs_map = IntHashMap::default();
                for (proc_pid, proc_usage) in procs {
                    seen_pids.insert(proc_pid);

                    for (capacity, &reported) in
                        engine_capacity.iter_mut().zip(&proc_usage.capacity)
                    {
                        *capacity = (*capacity).max(reported);
                    }

                    if let Some(prev_usage) = prev_fdinfo.get_mut(&proc_pid) {
                        let gpu_util = driver.compute_util(prev_usage, &proc_usage, &interval);

                        let mem_used = proc_usage.mem_used(vram.is_some());
                        if gpu_util > 0 || mem_used > 0 {
                            procs_map.insert(proc_pid, (mem_used, gpu_util));
                        }

                        let fractions =
                            engine_busy_fractions(driver, prev_usage, &proc_usage, &interval);
                        for (busy, fraction) in engine_busy.iter_mut().zip(fractions) {
                            *busy += fraction;
                        }

                        *prev_usage = proc_usage;
                    } else {
                        prev_fdinfo.insert(proc_pid, proc_usage);
                    }
                }

                prev_fdinfo.retain(|k, _| seen_pids.contains(k));

                if widgets_to_harvest.use_proc && !procs_map.is_empty() {
                    proc_vec.push(procs_map);
                }

                if widgets_to_harvest.use_gpu_graph
                    && has_prev_sample
                    && let Some(key) = key
                {
                    overall_util_vec
                        .push((key, busiest_engine_util(&engine_busy, &engine_capacity)));
                }
            });
        }
    }

    // Bit of a hacky way to keep this trimmed. Ain't pretty but it should work.
    LAST_CLEAN_COUNTER.with_borrow_mut(|counter| {
        *counter += 1;

        if *counter >= 300 {
            PREV_PROC_DATA.with_borrow_mut(|prev_proc_data| {
                for prev_fdinfo in prev_proc_data.values_mut() {
                    prev_fdinfo.shrink_to_fit();
                }

                prev_proc_data.shrink_to_fit();
            });

            *counter = 0;
        }
    });

    Some(IntelGpuData {
        memory: (!mem_vec.is_empty()).then_some(mem_vec),
        process_data: (!proc_vec.is_empty()).then_some((total_mem, proc_vec)),
        overall_utilization: (!overall_util_vec.is_empty()).then_some(overall_util_vec),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proc_mem_used() {
        let usage = IntelGpuProc {
            mem_local: 6 << 30,
            mem_system: 4 << 30,
            ..Default::default()
        };

        assert_eq!(usage.mem_used(true), 6 << 30);
        assert_eq!(usage.mem_used(false), 10 << 30);
    }
}

#[cfg(test)]
mod test_utils {
    use super::MEM_REGION_SIZE;

    /// Build a memory region entry with the given class and two `u64` fields.
    pub(super) fn region(class: u16, first: u64, second: u64) -> [u8; MEM_REGION_SIZE] {
        let mut region = [0; MEM_REGION_SIZE];
        region[0..2].copy_from_slice(&class.to_ne_bytes());
        region[8..16].copy_from_slice(&first.to_ne_bytes());
        region[16..24].copy_from_slice(&second.to_ne_bytes());
        region
    }

    /// Build a memory regions query response.
    pub(super) fn response(header_size: usize, regions: &[[u8; MEM_REGION_SIZE]]) -> Vec<u8> {
        let mut buffer = vec![0; header_size];
        buffer[0..4].copy_from_slice(&(regions.len() as u32).to_ne_bytes());
        for region in regions {
            buffer.extend_from_slice(region);
        }
        buffer
    }
}
