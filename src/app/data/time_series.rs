//! Time series data.

#[cfg(feature = "gpu")]
use std::collections::BTreeMap;
use std::{
    cmp::Ordering,
    time::{Duration, Instant},
    vec::Vec,
};

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
use timeless::data::ChunkedData;

#[cfg(feature = "gpu")]
use crate::collection::GpuKey;
use crate::{
    app::{AppConfigFields, DataFilters, filter::Filter, layout_manager::UsedWidgets},
    collection::Data,
    widgets::DiskWidgetData,
};

/// Values corresponding to a time slice.
pub type Values = ChunkedData<f64>;

/// Represents time series data in a chunked, deduped manner.
///
/// Properties:
/// - Time in this manner is represented in a reverse-offset fashion from the
///   current time.
/// - All data is stored in SoA fashion.
/// - Values are stored in a chunked format, which facilitates gaps in data
///   collection if needed.
/// - Additional metadata is stored to make data pruning over time easy.
#[derive(Clone, Debug, Default)]
pub struct TimeSeriesData {
    /// Time values.
    ///
    /// TODO: (points_rework_v1) Either store millisecond-level only or offsets
    /// only.
    pub time: Vec<Instant>,

    /// Network RX data.
    pub rx: Values,

    /// Network TX data.
    pub tx: Values,

    /// CPU data.
    pub cpu: Vec<Values>,

    /// RAM memory data.
    pub ram: Values,

    /// Swap data.
    pub swap: Values,

    #[cfg(not(target_os = "windows"))]
    /// Cache data.
    pub cache_mem: Values,

    #[cfg(feature = "zfs")]
    /// Arc data.
    pub arc_mem: Values,

    #[cfg(target_os = "linux")]
    /// zram data.
    pub zram_mem: Values,

    #[cfg(target_os = "linux")]
    /// zswap data.
    pub zswap_mem: Values,

    #[cfg(feature = "gpu")]
    /// GPU memory data. As it is stored in a BTreeMap, it's inherently
    /// sorted.
    pub gpu_mem: BTreeMap<GpuKey, Values>,

    #[cfg(feature = "gpu")]
    /// GPU utilization data as a percentage. As it is stored in a BTreeMap,
    /// it's inherently sorted.
    pub gpu_usage: BTreeMap<GpuKey, Values>,

    /// Temperature data.
    ///
    /// TODO: Maybe make this use TypedTemperature?
    pub temperature: HashMap<String, ChunkedData<f32>>,

    /// Disk I/O read rate data, keyed by device name.
    pub disk_io_read: HashMap<String, ChunkedData<f64>>,

    /// Disk I/O write rate data, keyed by device name.
    pub disk_io_write: HashMap<String, ChunkedData<f64>>,

    /// Disk used-space percentage (0-100) data, keyed by device name.
    pub disk_used_percent: HashMap<String, ChunkedData<f64>>,
}

impl TimeSeriesData {
    /// Add a new data point.
    pub fn add(
        &mut self, data: &Data, used_widgets: &UsedWidgets, settings: &AppConfigFields,
        filters: &DataFilters,
    ) {
        self.time.push(data.collection_time);

        // FIXME: insert_break doesn't advance the series' index, and new series
        // start at 0, so they can be misaligned against time. May need to use
        // `try_push(None)` instead for missing samples.
        if let Some(network) = &data.network {
            self.rx.push(network.rx as f64);
            self.tx.push(network.tx as f64);
        } else {
            self.rx.insert_break();
            self.tx.insert_break();
        }

        if let Some(cpu) = &data.cpu {
            match self.cpu.len().cmp(&cpu.len()) {
                Ordering::Less => {
                    let diff = cpu.len() - self.cpu.len();
                    self.cpu.reserve_exact(diff);

                    for _ in 0..diff {
                        self.cpu.push(Default::default());
                    }
                }
                Ordering::Greater => {
                    let diff = self.cpu.len() - cpu.len();
                    let offset = self.cpu.len() - diff;

                    for curr in &mut self.cpu[offset..] {
                        curr.insert_break();
                    }
                }
                Ordering::Equal => {}
            }

            for (curr, new_data) in self.cpu.iter_mut().zip(cpu.iter()) {
                curr.push(new_data.usage.into());
            }
        } else {
            for c in &mut self.cpu {
                c.insert_break();
            }
        }

        if let Some(memory) = &data.memory {
            self.ram.push(memory.percentage());
        } else {
            self.ram.insert_break();
        }

        if let Some(swap) = &data.swap {
            self.swap.push(swap.percentage());
        } else {
            self.swap.insert_break();
        }

        #[cfg(not(target_os = "windows"))]
        {
            if let Some(cache) = &data.cache {
                self.cache_mem.push(cache.percentage());
            } else {
                self.cache_mem.insert_break();
            }
        }

        #[cfg(feature = "zfs")]
        {
            if let Some(arc) = &data.arc {
                self.arc_mem.push(arc.percentage());
            } else {
                self.arc_mem.insert_break();
            }
        }

        #[cfg(target_os = "linux")]
        {
            if let Some(zram) = data.zram.as_ref().and_then(|zram| zram.as_mem_data()) {
                self.zram_mem.push(zram.percentage());
            } else {
                self.zram_mem.insert_break();
            }

            if let Some(zswap) = data.zswap.as_ref().and_then(|zswap| zswap.as_mem_data()) {
                self.zswap_mem.push(zswap.percentage());
            } else {
                self.zswap_mem.insert_break();
            }
        }

        #[cfg(feature = "gpu")]
        {
            if let Some(gpu_mem_data) = &data.gpu_memory {
                let mut not_visited = self.gpu_mem.keys().cloned().collect::<HashSet<_>>();

                for (key, new_data) in gpu_mem_data {
                    not_visited.remove(key);

                    if !self.gpu_mem.contains_key(key) {
                        self.gpu_mem.insert(key.clone(), ChunkedData::default());
                    }

                    let curr = self
                        .gpu_mem
                        .get_mut(key)
                        .expect("entry must exist as it was created above");
                    curr.push(new_data.percentage());
                }

                for nv in not_visited {
                    if let Some(entry) = self.gpu_mem.get_mut(&nv) {
                        entry.insert_break();
                    }
                }
            } else {
                for g in self.gpu_mem.values_mut() {
                    g.insert_break();
                }
            }
        }

        #[cfg(feature = "gpu")]
        if used_widgets.use_gpu_graph {
            if let Some(gpu_usage_data) = &data.gpu_usage {
                let mut not_visited = self.gpu_usage.keys().cloned().collect::<HashSet<_>>();

                for (key, usage) in gpu_usage_data {
                    not_visited.remove(key);

                    if !self.gpu_usage.contains_key(key) {
                        self.gpu_usage.insert(key.clone(), ChunkedData::default());
                    }

                    let curr = self
                        .gpu_usage
                        .get_mut(key)
                        .expect("entry must exist as it was created above");
                    curr.push(*usage as f64);
                }

                for nv in not_visited {
                    if let Some(entry) = self.gpu_usage.get_mut(&nv) {
                        entry.insert_break();
                    }
                }
            } else {
                for g in self.gpu_usage.values_mut() {
                    g.insert_break();
                }
            }
        }

        if used_widgets.use_temp_graph {
            if let Some(temperature_sensors) = &data.temperature_sensors {
                let mut not_visited = self
                    .temperature
                    .keys()
                    .map(String::to_owned)
                    .collect::<HashSet<_>>();

                for sensor_data in temperature_sensors {
                    if !Filter::optional_should_keep(&filters.temp_graph_filter, &sensor_data.name)
                    {
                        continue;
                    }

                    if let Some(temperature) = sensor_data.temperature {
                        not_visited.remove(&sensor_data.name);

                        if !self.temperature.contains_key(&sensor_data.name) {
                            self.temperature
                                .insert(sensor_data.name.clone(), ChunkedData::default());
                        }

                        let curr = self
                            .temperature
                            .get_mut(&sensor_data.name)
                            .expect("entry must exist as it was created above");

                        let converted_temperature = settings
                            .temperature_type
                            .convert_temp_unit_float(temperature);
                        curr.push(converted_temperature);
                    }
                }

                for nv in not_visited {
                    if let Some(entry) = self.temperature.get_mut(&nv) {
                        entry.insert_break();
                    }
                }
            } else {
                for g in self.temperature.values_mut() {
                    g.insert_break();
                }
            }
        }
    }

    /// Update disk I/O time series using already-calculated rates from
    /// [`DiskWidgetData`]. Devices not present in `disks` get a break inserted
    /// so the legend keeps them around for the window's remaining lifetime.
    pub fn update_disk_io(
        &mut self, disks: &[DiskWidgetData], filter: &Option<Filter>, show_unmounted: bool,
    ) {
        let sample_index = self.time.len().saturating_sub(1);
        update_keyed_disk_series(
            &mut self.disk_io_read,
            disks,
            filter,
            sample_index,
            Some(show_unmounted),
            |disk| disk.io_read_rate_bytes.map(|v| v as f64),
        );
        update_keyed_disk_series(
            &mut self.disk_io_write,
            disks,
            filter,
            sample_index,
            Some(show_unmounted),
            |disk| disk.io_write_rate_bytes.map(|v| v as f64),
        );
    }

    /// Update disk space time series using already-computed data from
    /// [`DiskWidgetData`]. Devices not present in `disks` get a break inserted.
    pub fn update_disk_space(&mut self, disks: &[DiskWidgetData], filter: &Option<Filter>) {
        let sample_index = self.time.len().saturating_sub(1);
        update_keyed_disk_series(
            &mut self.disk_used_percent,
            disks,
            filter,
            sample_index,
            None,
            |disk| match (disk.used_bytes, disk.summed_total_bytes) {
                (Some(used), Some(total)) if total > 0 => Some(used as f64 / total as f64 * 100.0),
                _ => None,
            },
        );
    }

    /// Prune any data older than the given duration.
    pub fn prune(&mut self, max_age: Duration) {
        if self.time.is_empty() {
            return;
        }

        let now = Instant::now();
        let end = {
            let partition_point = self
                .time
                .partition_point(|then| now.duration_since(*then) > max_age);

            // Partition point returns the first index that does not match the
            // predicate, so minus one.
            if partition_point > 0 {
                partition_point - 1
            } else {
                // If the partition point was 0, then it means all values are
                // too new to be pruned.
                // crate::info!("Skipping prune.");
                return;
            }
        };

        // crate::info!("Pruning up to index {end}.");

        // Note that end here is _inclusive_.
        self.time.drain(0..=end);
        self.time.shrink_to_fit();

        let _ = self.rx.prune_and_shrink_to_fit(end);
        let _ = self.tx.prune_and_shrink_to_fit(end);

        for cpu in &mut self.cpu {
            let _ = cpu.prune_and_shrink_to_fit(end);
        }

        let _ = self.ram.prune_and_shrink_to_fit(end);
        let _ = self.swap.prune_and_shrink_to_fit(end);

        #[cfg(not(target_os = "windows"))]
        let _ = self.cache_mem.prune_and_shrink_to_fit(end);

        #[cfg(feature = "zfs")]
        let _ = self.arc_mem.prune_and_shrink_to_fit(end);

        #[cfg(target_os = "linux")]
        let _ = self.zram_mem.prune_and_shrink_to_fit(end);

        #[cfg(target_os = "linux")]
        let _ = self.zswap_mem.prune_and_shrink_to_fit(end);

        #[cfg(feature = "gpu")]
        {
            self.gpu_mem.retain(|_, gpu_mem| {
                let _ = gpu_mem.prune(end);

                // Remove the entry if it is empty. We can always add it again
                // later.
                if gpu_mem.no_elements() {
                    false
                } else {
                    gpu_mem.shrink_to_fit();
                    true
                }
            });

            self.gpu_usage.retain(|_, gpu_usage| {
                let _ = gpu_usage.prune(end);

                if gpu_usage.no_elements() {
                    false
                } else {
                    gpu_usage.shrink_to_fit();
                    true
                }
            });
        }

        prune_keyed_series(&mut self.temperature, end);
        prune_keyed_series(&mut self.disk_io_read, end);
        prune_keyed_series(&mut self.disk_io_write, end);
        prune_keyed_series(&mut self.disk_used_percent, end);
    }
}

/// Push one value (or a break if `value` returns [`None`]) per disk into `map`,
/// keyed by device name, then insert a break for any previously-seen device not
/// in `disks`.
fn update_keyed_disk_series(
    map: &mut HashMap<String, ChunkedData<f64>>, disks: &[DiskWidgetData], filter: &Option<Filter>,
    sample_index: usize, show_unmounted: Option<bool>,
    mut value: impl FnMut(&DiskWidgetData) -> Option<f64>,
) {
    let mut not_visited: HashSet<String> = map.keys().cloned().collect();

    #[cfg(not(target_os = "linux"))]
    let _ = show_unmounted;

    for disk in disks {
        #[cfg(target_os = "linux")]
        if show_unmounted == Some(false) && disk.mount_point.is_empty() {
            continue;
        }

        if !Filter::optional_should_keep(filter, &disk.name) {
            continue;
        }

        not_visited.remove(&disk.name);

        let entry = map.entry(disk.name.clone()).or_default();
        while entry.length() < sample_index {
            entry.try_push(None);
        }
        entry.try_push(value(disk));
    }

    for name in not_visited {
        if let Some(entry) = map.get_mut(&name) {
            while entry.length() <= sample_index {
                entry.try_push(None);
            }
        }
    }
}

/// Prune a keyed map of series up to `end`, removing any entry left empty.
/// We can always add removed entries again later.
fn prune_keyed_series<F>(map: &mut HashMap<String, ChunkedData<F>>, end: usize) {
    map.retain(|_, data| {
        let _ = data.prune(end);

        if data.no_elements() {
            false
        } else {
            data.shrink_to_fit();
            true
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disk_data(used_bytes: Option<u64>) -> DiskWidgetData {
        DiskWidgetData {
            use_binary_prefix: false,
            name: "disk".to_string(),
            mount_point: "/mnt/data".to_string(),
            free_bytes: None,
            used_bytes,
            total_bytes: Some(100),
            summed_total_bytes: Some(100),
            io_read_rate_bytes: None,
            io_write_rate_bytes: None,
        }
    }

    #[test]
    fn disk_space_series_stays_aligned_across_missing_samples() {
        let mut data = TimeSeriesData::default();
        let filter = None;

        for _ in 0..3 {
            data.time.push(Instant::now());
        }
        data.update_disk_space(&[disk_data(Some(25))], &filter);

        data.time.push(Instant::now());
        data.update_disk_space(&[disk_data(None)], &filter);

        data.time.push(Instant::now());
        data.update_disk_space(&[disk_data(Some(50))], &filter);

        data.time.push(Instant::now());
        data.update_disk_space(&[], &filter);

        data.time.push(Instant::now());
        data.update_disk_space(&[disk_data(Some(75))], &filter);

        let series = &data.disk_used_percent["disk"];
        let indexed_values: Vec<_> = series
            .iter_with_index()
            .map(|(index, value)| (index, *value))
            .collect();

        assert_eq!(indexed_values, vec![(2, 25.0), (4, 50.0), (6, 75.0)]);
        assert_eq!(series.length(), data.time.len());
    }
}
