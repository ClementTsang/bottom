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
}

/// Create a new time series with gaps.
fn new_series_with_gaps<T: Default>(time_index: usize) -> ChunkedData<T> {
    let mut series = ChunkedData::default();
    series.skip_n(time_index);
    series
}

impl TimeSeriesData {
    /// Add a new data point.
    pub fn add(
        &mut self, data: &Data, used_widgets: &UsedWidgets, settings: &AppConfigFields,
        filters: &DataFilters,
    ) {
        let time_index = self.time.len();
        self.time.push(data.collection_time);

        if let Some(network) = &data.network {
            self.rx.push(network.rx as f64);
            self.tx.push(network.tx as f64);
        } else {
            self.rx.skip();
            self.tx.skip();
        }

        if let Some(cpu) = &data.cpu {
            match self.cpu.len().cmp(&cpu.len()) {
                Ordering::Less => {
                    let diff = cpu.len() - self.cpu.len();
                    self.cpu.reserve_exact(diff);

                    for _ in 0..diff {
                        self.cpu.push(new_series_with_gaps(time_index));
                    }
                }
                Ordering::Greater => {
                    let diff = self.cpu.len() - cpu.len();
                    let offset = self.cpu.len() - diff;

                    for curr in &mut self.cpu[offset..] {
                        curr.skip();
                    }
                }
                Ordering::Equal => {}
            }

            for (curr, new_data) in self.cpu.iter_mut().zip(cpu.iter()) {
                curr.push(new_data.usage.into());
            }
        } else {
            for c in &mut self.cpu {
                c.skip();
            }
        }

        if let Some(memory) = &data.memory {
            self.ram.push(memory.percentage());
        } else {
            self.ram.skip();
        }

        if let Some(swap) = &data.swap {
            self.swap.push(swap.percentage());
        } else {
            self.swap.skip();
        }

        #[cfg(not(target_os = "windows"))]
        {
            if let Some(cache) = &data.cache {
                self.cache_mem.push(cache.percentage());
            } else {
                self.cache_mem.skip();
            }
        }

        #[cfg(feature = "zfs")]
        {
            if let Some(arc) = &data.arc {
                self.arc_mem.push(arc.percentage());
            } else {
                self.arc_mem.skip();
            }
        }

        #[cfg(target_os = "linux")]
        {
            if let Some(zram) = data.zram.as_ref().and_then(|zram| zram.as_mem_data()) {
                self.zram_mem.push(zram.percentage());
            } else {
                self.zram_mem.skip();
            }

            if let Some(zswap) = data.zswap.as_ref().and_then(|zswap| zswap.as_mem_data()) {
                self.zswap_mem.push(zswap.percentage());
            } else {
                self.zswap_mem.skip();
            }
        }

        #[cfg(feature = "gpu")]
        {
            if let Some(gpu_mem_data) = &data.gpu_memory {
                let mut not_visited = self.gpu_mem.keys().cloned().collect::<HashSet<_>>();

                for (key, new_data) in gpu_mem_data {
                    not_visited.remove(key);
                    let curr = self
                        .gpu_mem
                        .entry(key.clone())
                        .or_insert_with(|| new_series_with_gaps(time_index));
                    curr.push(new_data.percentage());
                }

                for nv in not_visited {
                    if let Some(entry) = self.gpu_mem.get_mut(&nv) {
                        entry.skip();
                    }
                }
            } else {
                for g in self.gpu_mem.values_mut() {
                    g.skip();
                }
            }
        }

        #[cfg(feature = "gpu")]
        {
            if used_widgets.use_gpu_graph {
                if let Some(gpu_usage_data) = &data.gpu_usage {
                    let mut not_visited = self.gpu_usage.keys().cloned().collect::<HashSet<_>>();

                    for (key, usage) in gpu_usage_data {
                        not_visited.remove(key);
                        let curr = self
                            .gpu_usage
                            .entry(key.clone())
                            .or_insert_with(|| new_series_with_gaps(time_index));
                        curr.push(*usage as f64);
                    }

                    for nv in not_visited {
                        if let Some(entry) = self.gpu_usage.get_mut(&nv) {
                            entry.skip();
                        }
                    }
                } else {
                    for g in self.gpu_usage.values_mut() {
                        g.skip();
                    }
                }
            } else {
                for g in self.gpu_usage.values_mut() {
                    g.skip();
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

                        let curr = self
                            .temperature
                            .entry(sensor_data.name.clone())
                            .or_insert_with(|| new_series_with_gaps(time_index));

                        let converted_temperature = settings
                            .temperature_type
                            .convert_temp_unit_float(temperature);

                        curr.push(converted_temperature);
                    }
                }

                for nv in not_visited {
                    if let Some(entry) = self.temperature.get_mut(&nv) {
                        entry.skip();
                    }
                }
            } else {
                for g in self.temperature.values_mut() {
                    g.skip();
                }
            }
        } else {
            for g in self.temperature.values_mut() {
                g.skip();
            }
        }

        if data.disks.is_none() || data.io.is_none() {
            for series in self.disk_io_read.values_mut() {
                series.skip();
            }
            for series in self.disk_io_write.values_mut() {
                series.skip();
            }
        }
    }

    /// Update disk I/O time series using already-calculated rates from
    /// [`DiskWidgetData`]. Devices not present in `disks` get a break inserted
    /// so the legend keeps them around for the window's remaining lifetime.
    pub fn update_disk_io(
        &mut self, disks: &[DiskWidgetData], filter: &Option<Filter>, show_unmounted: bool,
        time_index: usize,
    ) {
        #[cfg(not(target_os = "linux"))]
        let _ = show_unmounted;

        let mut not_visited: HashSet<String> = self.disk_io_read.keys().cloned().collect();

        for disk in disks {
            #[cfg(target_os = "linux")]
            if !show_unmounted && disk.mount_point.is_empty() {
                continue;
            }

            if !Filter::optional_should_keep(filter, &disk.name) {
                continue;
            }

            not_visited.remove(&disk.name);

            let read_entry = self
                .disk_io_read
                .entry(disk.name.clone())
                .or_insert_with(|| new_series_with_gaps(time_index));
            match disk.io_read_rate_bytes {
                Some(v) => read_entry.push(v as f64),
                None => read_entry.skip(),
            }

            let write_entry = self
                .disk_io_write
                .entry(disk.name.clone())
                .or_insert_with(|| new_series_with_gaps(time_index));
            match disk.io_write_rate_bytes {
                Some(v) => write_entry.push(v as f64),
                None => write_entry.skip(),
            }
        }

        for name in not_visited {
            if let Some(entry) = self.disk_io_read.get_mut(&name) {
                entry.skip();
            }
            if let Some(entry) = self.disk_io_write.get_mut(&name) {
                entry.skip();
            }
        }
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

        self.temperature.retain(|_, data| {
            let _ = data.prune(end);

            // Remove the entry if it is empty. We can always add it again
            // later.
            if data.no_elements() {
                false
            } else {
                data.shrink_to_fit();
                true
            }
        });

        self.disk_io_read.retain(|_, data| {
            let _ = data.prune(end);

            if data.no_elements() {
                false
            } else {
                data.shrink_to_fit();
                true
            }
        });

        self.disk_io_write.retain(|_, data| {
            let _ = data.prune(end);

            if data.no_elements() {
                false
            } else {
                data.shrink_to_fit();
                true
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_network_samples_advance_the_series() {
        let mut time_series = TimeSeriesData::default();
        let used_widgets = UsedWidgets::default();
        let settings = AppConfigFields::default();
        let filters = DataFilters::default();

        time_series.add(&Data::default(), &used_widgets, &settings, &filters);
        time_series.add(&Data::default(), &used_widgets, &settings, &filters);

        assert_eq!(time_series.rx.length(), time_series.time.len());
        assert_eq!(time_series.tx.length(), time_series.time.len());
    }

    #[test]
    fn late_series_starts_at_its_time_index() {
        let mut series = new_series_with_gaps(3);
        series.push(4.0);

        let indexed_values = series
            .iter_with_index()
            .map(|(index, value)| (index, *value))
            .collect::<Vec<_>>();
        assert_eq!(indexed_values, [(3, 4.0)]);
        assert_eq!(series.length(), 4);
    }
}
