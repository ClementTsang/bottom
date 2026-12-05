//! `xe` driver specific logic.
//!
//! See the kernel uAPI header and memory region query implementation:
//! - <https://github.com/torvalds/linux/blob/v7.4-rc5/include/uapi/drm/xe_drm.h>
//! - <https://github.com/torvalds/linux/blob/v7.4-rc5/drivers/gpu/drm/xe/xe_query.c>

use std::fs::File;

use rustix::ioctl::{Opcode, Updater, ioctl, opcode};

use super::{
    DRM_COMMAND_BASE, DRM_IOCTL_BASE, IntelGpuMemory, IntelGpuProc, NUM_ENGINE_CLASSES,
    sum_device_regions,
};

/// xe fdinfo engine class names. A name's index in this array is the index
/// used for that engine class in [`IntelGpuProc`]'s `busy`, `total_cycles`, and
/// `capacity` arrays.
///
/// rcs = render, bcs = copy, vcs = video decode, vecs = video enhance, ccs =
/// compute.
const ENGINES: [&str; NUM_ENGINE_CLASSES] = ["rcs", "bcs", "vcs", "vecs", "ccs"];

/// `struct drm_xe_device_query`.
#[repr(C)]
#[derive(Default)]
struct DrmXeDeviceQuery {
    extensions: u64,
    query: u32,
    size: u32,
    data: u64,
    reserved: [u64; 2],
}

const DRM_IOCTL_XE_DEVICE_QUERY: Opcode =
    opcode::read_write::<DrmXeDeviceQuery>(DRM_IOCTL_BASE, DRM_COMMAND_BASE);
const DRM_XE_DEVICE_QUERY_MEM_REGIONS: u32 = 1;
const REGIONS_HEADER_SIZE: usize = 8;

pub(super) fn accumulate_fdinfo(usage: &mut IntelGpuProc, (keyword, value): (&str, u64)) {
    match keyword {
        // Memory key is in KiB.
        "drm-total-vram0" => usage.mem_local += value << 10,
        _ => usage.add_engine_stat(&ENGINES, keyword, value),
    }
}

/// Ratio of busy cycles to elapsed cycles over the interval.
pub(super) fn compute_util(prev: &IntelGpuProc, cur: &IntelGpuProc) -> u32 {
    let prev_total: u64 = prev.total_cycles.iter().sum();
    let cycles_delta = cur
        .busy
        .iter()
        .sum::<u64>()
        .saturating_sub(prev.busy.iter().sum());
    let total_delta = cur
        .total_cycles
        .iter()
        .sum::<u64>()
        .saturating_sub(prev_total);

    if prev_total == 0 || total_delta == 0 {
        0
    } else {
        cycles_delta
            .saturating_mul(100)
            .checked_div(total_delta)
            .unwrap_or(0)
            .try_into()
            .unwrap_or(0)
    }
}

/// Busy counters are in cycles, so the elapsed time is the GPU's elapsed
/// cycles for that engine class.
pub(super) fn engine_elapsed(prev: &IntelGpuProc, cur: &IntelGpuProc, class: usize) -> f64 {
    if prev.total_cycles[class] == 0 {
        0.0
    } else {
        cur.total_cycles[class].saturating_sub(prev.total_cycles[class]) as f64
    }
}

pub(super) fn query_mem_regions(file: &File) -> Option<Vec<u8>> {
    let mut query = DrmXeDeviceQuery {
        query: DRM_XE_DEVICE_QUERY_MEM_REGIONS,
        ..Default::default()
    };

    // A zero size asks the kernel for the required buffer size.
    //
    // SAFETY: DRM_IOCTL_XE_DEVICE_QUERY takes a `struct drm_xe_device_query`.
    unsafe {
        ioctl(
            file,
            Updater::<DRM_IOCTL_XE_DEVICE_QUERY, _>::new(&mut query),
        )
    }
    .ok()?;

    let size = usize::try_from(query.size).ok().filter(|size| *size > 0)?;
    let mut buffer = vec![0u8; size];
    query.data = buffer.as_mut_ptr() as u64;

    // SAFETY: DRM_IOCTL_XE_DEVICE_QUERY takes a `struct drm_xe_device_query`.
    // `data` now points to a buffer of `size` bytes.
    unsafe {
        ioctl(
            file,
            Updater::<DRM_IOCTL_XE_DEVICE_QUERY, _>::new(&mut query),
        )
    }
    .ok()?;

    Some(buffer)
}

/// Parse a `struct drm_xe_query_mem_regions`.
pub(super) fn parse_vram(buffer: &[u8]) -> Option<IntelGpuMemory> {
    sum_device_regions(buffer, REGIONS_HEADER_SIZE, |total, used| (total, used))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collection::gpu::intel::test_utils::{region, response};

    #[test]
    fn discrete() {
        let buffer = response(
            REGIONS_HEADER_SIZE,
            &[
                region(0, 32 << 30, 1 << 30),
                region(1, 8 << 30, 2 << 30),
                region(1, 8 << 30, 1 << 30),
            ],
        );
        let memory = parse_vram(&buffer).unwrap();

        assert_eq!(memory.total, 16 << 30);
        assert_eq!(memory.used, Some(3 << 30));
    }

    #[test]
    fn unprivileged() {
        let buffer = response(
            REGIONS_HEADER_SIZE,
            &[region(0, 32 << 30, 0), region(1, 8 << 30, 0)],
        );
        let memory = parse_vram(&buffer).unwrap();

        assert_eq!(memory.total, 8 << 30);
        assert_eq!(memory.used, None);
    }

    #[test]
    fn integrated() {
        let buffer = response(REGIONS_HEADER_SIZE, &[region(0, 32 << 30, 1 << 30)]);

        assert!(parse_vram(&buffer).is_none());
    }

    #[test]
    fn truncated_response() {
        let mut buffer = response(REGIONS_HEADER_SIZE, &[region(1, 8 << 30, 2 << 30)]);
        buffer.truncate(REGIONS_HEADER_SIZE + 12);

        assert!(parse_vram(&buffer).is_none());
    }
}
