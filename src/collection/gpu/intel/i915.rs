//! `i915` driver specific logic.
//!
//! See the kernel uAPI header and memory region query implementation:
//! - <https://github.com/torvalds/linux/blob/v7.4-rc5/include/uapi/drm/i915_drm.h>
//! - <https://github.com/torvalds/linux/blob/v7.4-rc5/drivers/gpu/drm/i915/i915_query.c>

use std::{fs::File, time::Duration};

use rustix::ioctl::{Opcode, Updater, ioctl, opcode};

use super::{
    DRM_COMMAND_BASE, DRM_IOCTL_BASE, IntelGpuMemory, IntelGpuProc, NUM_ENGINE_CLASSES,
    sum_device_regions,
};
use crate::collection::linux::drm::diff_usage;

/// i915 fdinfo engine class names. A name's index in this array is the index
/// used for that engine class in [`IntelGpuProc`]'s `busy`, `total_cycles`, and
/// `capacity` arrays.
const ENGINES: [&str; NUM_ENGINE_CLASSES] = ["render", "copy", "video", "video-enhance", "compute"];

/// `struct drm_i915_query`.
#[repr(C)]
struct DrmI915Query {
    num_items: u32,
    flags: u32,
    items_ptr: u64,
}

/// `struct drm_i915_query_item`.
#[repr(C)]
struct DrmI915QueryItem {
    query_id: u64,
    length: i32,
    flags: u32,
    data_ptr: u64,
}

const DRM_IOCTL_I915_QUERY: Opcode =
    opcode::read_write::<DrmI915Query>(DRM_IOCTL_BASE, DRM_COMMAND_BASE + 0x39);
const DRM_I915_QUERY_MEMORY_REGIONS: u64 = 4;
const REGIONS_HEADER_SIZE: usize = 16;

/// Gets fdinfo memory keys and stores it in `usage`.
pub(super) fn accumulate_fdinfo(usage: &mut IntelGpuProc, (keyword, value): (&str, u64)) {
    match keyword {
        // Memory keys are in KiB:
        // - local0 = discrete VRAM
        // - system0 = shared system RAM
        "drm-total-local0" => usage.mem_local += value << 10,
        "drm-total-system0" => usage.mem_system += value << 10,
        _ => usage.add_engine_stat(&ENGINES, keyword, value),
    }
}

/// Get util usage. This is obtained by summing the busy-time deltas over the given interval,
/// summed across engines.
pub(super) fn compute_util(prev: &IntelGpuProc, cur: &IntelGpuProc, interval: &Duration) -> u32 {
    let util: u64 = prev
        .busy
        .iter()
        .zip(&cur.busy)
        .map(|(&prev, &cur)| diff_usage(prev, cur, interval))
        .sum();

    util.try_into().unwrap_or(0)
}

/// Busy counters are in nanoseconds, so the elapsed time is just the interval.
pub(super) fn engine_elapsed(interval: &Duration) -> f64 {
    interval.as_nanos() as f64
}

pub(super) fn query_mem_regions(file: &File) -> Option<Vec<u8>> {
    let mut item = DrmI915QueryItem {
        query_id: DRM_I915_QUERY_MEMORY_REGIONS,
        length: 0,
        flags: 0,
        data_ptr: 0,
    };
    let mut query = DrmI915Query {
        num_items: 1,
        flags: 0,
        items_ptr: (&raw mut item) as u64,
    };

    // A zero length asks the kernel for the required buffer size.
    //
    // SAFETY: DRM_IOCTL_I915_QUERY takes a `struct drm_i915_query`, whose
    // `items_ptr` points to a single valid `struct drm_i915_query_item`.
    unsafe { ioctl(file, Updater::<DRM_IOCTL_I915_QUERY, _>::new(&mut query)) }.ok()?;

    let length = usize::try_from(item.length).ok().filter(|len| *len > 0)?;
    let mut buffer = vec![0u8; length];
    item.data_ptr = buffer.as_mut_ptr() as u64;

    // SAFETY: Again, DRM_IOCTL_I915_QUERY takes a `struct drm_i915_query`, whose
    // `items_ptr` points to a single valid `struct drm_i915_query_item`.
    // `data_ptr` now points to a buffer of `length` bytes.
    unsafe { ioctl(file, Updater::<DRM_IOCTL_I915_QUERY, _>::new(&mut query)) }.ok()?;

    (item.length > 0).then_some(buffer)
}

/// Parse a `struct drm_i915_query_memory_regions`.
pub(super) fn parse_vram(buffer: &[u8]) -> Option<IntelGpuMemory> {
    // Without CAP_PERFMON, i915 reports the unallocated size as the probed
    // size, so the used value will be 0.
    sum_device_regions(buffer, REGIONS_HEADER_SIZE, |probed, unallocated| {
        (probed, probed.saturating_sub(unallocated))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collection::gpu::intel::test_utils::{region, response};

    #[test]
    fn discrete() {
        let buffer = response(
            REGIONS_HEADER_SIZE,
            &[region(0, 32 << 30, 16 << 30), region(1, 16 << 30, 12 << 30)],
        );
        let memory = parse_vram(&buffer).unwrap();

        assert_eq!(memory.total, 16 << 30);
        assert_eq!(memory.used, Some(4 << 30));
    }

    #[test]
    fn unprivileged() {
        let buffer = response(
            REGIONS_HEADER_SIZE,
            &[region(0, 32 << 30, 32 << 30), region(1, 16 << 30, 16 << 30)],
        );
        let memory = parse_vram(&buffer).unwrap();

        assert_eq!(memory.total, 16 << 30);
        assert_eq!(memory.used, None);
    }

    #[test]
    fn integrated() {
        let buffer = response(REGIONS_HEADER_SIZE, &[region(0, 32 << 30, 16 << 30)]);

        assert!(parse_vram(&buffer).is_none());
    }
}
