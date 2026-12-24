use std::{
    borrow::Borrow,
    collections::BTreeMap,
    hash::{Hash, Hasher},
    time::{Duration, Instant},
    vec::Vec,
};

use rustc_hash::FxHashMap;

use super::{ProcessData, TimeSeriesData};
#[cfg(feature = "gpu")]
use crate::collection::GpuKey;
#[cfg(feature = "battery")]
use crate::collection::batteries;
#[cfg(target_os = "linux")]
use crate::collection::memory::{zram::ZramHarvest, zswap::ZswapHarvest};
use crate::{
    app::{AppConfigFields, DataFilters, filter::Filter, layout_manager::UsedWidgets},
    collection::{
        Data,
        cpu::{CpuHarvest, LoadAvgHarvest},
        disks::{DiskHarvest, IoHarvest},
        memory::MemData,
        network::NetworkHarvest,
    },
    utils::data_units::DataUnit,
    widgets::{DiskWidgetData, TempWidgetData},
};

/// Because otherwise you can't do lookups for something like `(String, String)`
/// as a key.
trait PairKey {
    fn pair(&self) -> (&str, &str);
}

impl PairKey for (String, String) {
    fn pair(&self) -> (&str, &str) {
        (&self.0, &self.1)
    }
}

impl PairKey for (&str, &str) {
    fn pair(&self) -> (&str, &str) {
        *self
    }
}

impl<'a> Borrow<dyn PairKey + 'a> for (String, String) {
    fn borrow(&self) -> &(dyn PairKey + 'a) {
        self
    }
}

impl Hash for dyn PairKey + '_ {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.pair().hash(state)
    }
}

impl PartialEq for dyn PairKey + '_ {
    fn eq(&self, other: &Self) -> bool {
        self.pair() == other.pair()
    }
}

impl Eq for dyn PairKey + '_ {}

#[derive(Debug, Clone)]
pub struct TotalNetworkData {
    total_rx: u64,
    total_tx: u64,
}

/// A collection of data. This is where we dump data into.
///
/// TODO: Maybe reduce visibility of internal data, make it only accessible
/// through DataStore?
#[derive(Debug, Clone)]
pub struct InnerData {
    // FIXME: (points_rework_v1) we could be able to remove this with some more
    // refactoring.
    last_update_time: Instant,

    pub(crate) time_series_data: TimeSeriesData,
    pub(crate) network_harvest: NetworkHarvest,
    pub(crate) ram_harvest: Option<MemData>,
    pub(crate) swap_harvest: Option<MemData>,
    #[cfg(not(target_os = "windows"))]
    pub(crate) cache_harvest: Option<MemData>,
    #[cfg(feature = "zfs")]
    pub(crate) arc_harvest: Option<MemData>,
    #[cfg(target_os = "linux")]
    pub(crate) zram_harvest: Option<ZramHarvest>,
    #[cfg(target_os = "linux")]
    pub(crate) zswap_harvest: Option<ZswapHarvest>,
    #[cfg(feature = "gpu")]
    /// GPU data. In sorted order by PCI address.
    pub(crate) gpu_harvest: Vec<(GpuKey, MemData)>,
    #[cfg(feature = "gpu")]
    pub(crate) gpu_utilization: BTreeMap<GpuKey, f32>,
    pub(crate) cpu_harvest: CpuHarvest,
    pub(crate) load_avg_harvest: LoadAvgHarvest,
    pub(crate) process_data: ProcessData,
    /// TODO: (points_rework_v1) Might be a better way to do this without having
    /// to store here?
    prev_io: FxHashMap<(String, String), (u64, u64)>,
    pub(crate) disk_harvest: Vec<DiskWidgetData>,
    pub(crate) temp_data: Vec<TempWidgetData>,
    #[cfg(feature = "battery")]
    pub(crate) battery_harvest: Vec<batteries::BatteryData>,

    /// Used if we are zeroing out the network data.
    starting_total_network: Option<TotalNetworkData>,
}

impl Default for InnerData {
    fn default() -> Self {
        InnerData {
            last_update_time: Instant::now(),
            time_series_data: TimeSeriesData::default(),
            network_harvest: NetworkHarvest::default(),
            ram_harvest: None,
            #[cfg(not(target_os = "windows"))]
            cache_harvest: None,
            swap_harvest: None,
            cpu_harvest: CpuHarvest::default(),
            load_avg_harvest: LoadAvgHarvest::default(),
            process_data: Default::default(),
            prev_io: FxHashMap::default(),
            disk_harvest: Vec::default(),
            temp_data: Vec::default(),
            #[cfg(feature = "battery")]
            battery_harvest: Vec::default(),
            #[cfg(feature = "zfs")]
            arc_harvest: None,
            #[cfg(target_os = "linux")]
            zram_harvest: None,
            #[cfg(target_os = "linux")]
            zswap_harvest: None,
            #[cfg(feature = "gpu")]
            gpu_harvest: Vec::default(),
            #[cfg(feature = "gpu")]
            gpu_utilization: BTreeMap::default(),
            starting_total_network: None,
        }
    }
}

impl InnerData {
    #[allow(
        clippy::boxed_local,
        reason = "This avoids warnings on certain platforms (e.g. 32-bit)."
    )]
    fn eat_data(
        &mut self, mut data: Box<Data>, settings: &AppConfigFields, used_widgets: &UsedWidgets,
        filters: &DataFilters,
    ) {
        let harvested_time = data.collection_time;

        // We must adjust all the network values to their selected type
        // (defaults to bits).
        if matches!(settings.network_unit_type, DataUnit::Byte)
            && let Some(network) = &mut data.network
        {
            network.rx /= 8;
            network.tx /= 8;
        }

        if !settings.use_basic_mode {
            self.time_series_data
                .add(&data, used_widgets, settings, filters);
        }

        if let Some(mut network) = data.network {
            if settings.network_start_zeroed {
                let TotalNetworkData {
                    total_rx: starting_total_rx,
                    total_tx: starting_total_tx,
                } = self.starting_total_network.get_or_insert(TotalNetworkData {
                    total_rx: network.total_rx,
                    total_tx: network.total_tx,
                });

                network.total_rx = network.total_rx.saturating_sub(*starting_total_rx);
                network.total_tx = network.total_tx.saturating_sub(*starting_total_tx);
            }
            self.network_harvest = network;
        }

        self.ram_harvest = data.memory;
        self.swap_harvest = data.swap;

        #[cfg(not(target_os = "windows"))]
        {
            self.cache_harvest = data.cache;
        }

        #[cfg(feature = "zfs")]
        {
            self.arc_harvest = data.arc;
        }

        #[cfg(target_os = "linux")]
        {
            self.zram_harvest = data.zram;
            self.zswap_harvest = data.zswap;
        }

        #[cfg(feature = "gpu")]
        if let Some(gpu) = data.gpu_memory {
            self.gpu_harvest = gpu;
            self.gpu_harvest.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        }

        #[cfg(feature = "gpu")]
        {
            // No need to sort, since it's a BTreeMap.
            self.gpu_utilization = data.gpu_usage.unwrap_or_default();
        }

        if let Some(cpu) = data.cpu {
            self.cpu_harvest = cpu;
        }

        if let Some(load_avg) = data.load_avg {
            self.load_avg_harvest = load_avg;
        }

        self.temp_data = data
            .temperature_sensors
            .map(|sensors| {
                sensors
                    .into_iter()
                    .filter(|temp| Filter::optional_should_keep(&filters.temp_filter, &temp.name))
                    .map(|temp| TempWidgetData {
                        sensor: renamed_sensor_name(temp.name, filters.temp_sensor_rename.as_ref()),
                        temperature: temp
                            .temperature
                            .map(|c| settings.temperature_type.convert_temp_unit(c)),
                    })
                    .collect()
            })
            .unwrap_or_default();

        if let Some(disks) = data.disks
            && let Some(io) = data.io
        {
            self.eat_disks(disks, io, harvested_time, settings.disk_use_binary_prefix);

            if used_widgets.use_disk_io_graph {
                // N.B. if you ever relocate this, make sure to take this time index into account!
                // This is explicitly pulled out of the function to make sure you don't forget it
                // if you refactor :-)
                let time_index = self.time_series_data.time.len().checked_sub(1).expect(
                    "currently this runs after add, which pushes the new timestamp already",
                );

                self.time_series_data.update_disk_io(
                    &self.disk_harvest,
                    &filters.disk_io_graph_filter,
                    settings.disk_io_graph_show_unmounted,
                    time_index,
                );
            }
        }

        if let Some(list_of_processes) = data.list_of_processes {
            self.process_data.ingest(list_of_processes);
        }

        #[cfg(feature = "battery")]
        {
            if let Some(list_of_batteries) = data.list_of_batteries {
                self.battery_harvest = list_of_batteries;
            }
        }

        // And we're done eating. Update time and push the new entry!
        self.last_update_time = harvested_time;
    }

    fn eat_disks(
        &mut self, disks: Vec<DiskHarvest>, io: IoHarvest, harvested_time: Instant,
        use_binary_prefix: bool,
    ) {
        let time_since_last_harvest = harvested_time
            .duration_since(self.last_update_time)
            .as_secs_f64();

        self.disk_harvest.clear();

        for disk in disks {
            let Some(checked_name) = ({
                #[cfg(target_os = "windows")]
                {
                    match &disk.volume_name {
                        Some(volume_name) => Some(volume_name.as_str()),
                        None => disk.name.split('/').next_back(),
                    }
                }
                #[cfg(not(target_os = "windows"))]
                {
                    #[cfg(any(feature = "zfs", target_os = "freebsd"))]
                    {
                        if !disk.name.starts_with('/') {
                            Some(disk.name.as_str()) // use the whole name
                        } else {
                            #[cfg(target_os = "freebsd")]
                            {
                                Some(disk.mount_point.as_str()) // use mount_point for sysinfo
                            }
                            #[cfg(not(target_os = "freebsd"))]
                            {
                                disk.name.split('/').next_back() // use device name
                            }
                        }
                    }
                    #[cfg(not(any(feature = "zfs", target_os = "freebsd")))]
                    {
                        disk.name.split('/').next_back()
                    }
                }
            }) else {
                continue;
            };

            let io_device = {
                #[cfg(target_os = "macos")]
                {
                    use std::sync::OnceLock;

                    use regex::Regex;

                    // Must trim one level further for macOS!
                    static DISK_REGEX: OnceLock<Regex> = OnceLock::new();

                    // FIXME: Can remove this later once https://github.com/rust-lang/rust-clippy/pull/17681 lands in stable?
                    #[allow(
                        clippy::regex_creation_in_loops,
                        reason = "this is fine since it's done via a static OnceLock. In the future though, separate it out."
                    )]
                    if let Some(new_name) = DISK_REGEX
                        .get_or_init(|| Regex::new(r"disk\d+").expect("valid regex"))
                        .find(checked_name)
                    {
                        io.get(new_name.as_str())
                    } else {
                        None
                    }
                }
                #[cfg(not(target_os = "macos"))]
                {
                    io.get(checked_name)
                }
            };

            let (mut io_read_rate_bytes, mut io_write_rate_bytes) = (None, None);
            if let Some(Some(io_device)) = io_device {
                if let Some(prev_io) = self
                    .prev_io
                    .get_mut(&(disk.mount_point.as_str(), checked_name) as &dyn PairKey)
                {
                    io_read_rate_bytes = Some(
                        ((io_device.read_bytes.saturating_sub(prev_io.0)) as f64
                            / time_since_last_harvest)
                            .round() as u64,
                    );

                    io_write_rate_bytes = Some(
                        ((io_device.write_bytes.saturating_sub(prev_io.1)) as f64
                            / time_since_last_harvest)
                            .round() as u64,
                    );

                    *prev_io = (io_device.read_bytes, io_device.write_bytes);
                } else {
                    // Skip on first run.
                    io_read_rate_bytes = Some(0);
                    io_write_rate_bytes = Some(0);

                    // TODO: We probably want to also add some cleanup after a
                    // while if unused.
                    self.prev_io.insert(
                        (disk.mount_point.clone(), checked_name.to_string()),
                        (io_device.read_bytes, io_device.write_bytes),
                    );
                }
            }

            let summed_total_bytes = match (disk.used_space, disk.free_space) {
                (Some(used), Some(free)) => Some(used + free),
                _ => None,
            };

            self.disk_harvest.push(DiskWidgetData {
                use_binary_prefix,
                name: disk.name,
                mount_point: disk.mount_point,
                free_bytes: disk.free_space,
                used_bytes: disk.used_space,
                total_bytes: disk.total_space,
                summed_total_bytes,
                io_read_rate_bytes,
                io_write_rate_bytes,
            });
        }
    }
}

/// If we freeze data collection updates, we want to return a "frozen" copy
/// of the data at the time, while still updating things in the background.
#[derive(Default)]
pub enum FrozenState {
    #[default]
    NotFrozen,
    Frozen(Box<InnerData>),
}

/// What data to share to other parts of the application.
pub struct DataStore {
    frozen_state: FrozenState,
    inner: InnerData,
    used_widgets: UsedWidgets,
    filters: DataFilters,
}

fn renamed_sensor_name(name: String, renames: Option<&BTreeMap<String, String>>) -> String {
    renames
        .and_then(|renames| renames.get(&name))
        .cloned()
        .unwrap_or(name)
}

impl DataStore {
    /// Create a new [`DataStore`]
    pub fn new(used_widgets: UsedWidgets) -> Self {
        Self {
            frozen_state: FrozenState::default(),
            inner: InnerData::default(),
            used_widgets,
            filters: DataFilters::default(),
        }
    }

    /// Toggle whether the [`DataState`] is frozen or not.
    pub fn toggle_frozen(&mut self) {
        match &self.frozen_state {
            FrozenState::NotFrozen => {
                self.frozen_state = FrozenState::Frozen(Box::new(self.inner.clone()));
            }
            FrozenState::Frozen(_) => self.frozen_state = FrozenState::NotFrozen,
        }
    }

    /// Return whether the [`DataState`] is frozen or not.
    pub fn is_frozen(&self) -> bool {
        matches!(self.frozen_state, FrozenState::Frozen(_))
    }

    /// Return a reference to the currently available data. Note that if the
    /// data is in a frozen state, it will return the snapshot of data from
    /// when it was frozen.
    pub fn get_data(&self) -> &InnerData {
        match &self.frozen_state {
            FrozenState::NotFrozen => &self.inner,
            FrozenState::Frozen(collected_data) => collected_data,
        }
    }

    pub fn set_filters(&mut self, filters: DataFilters) {
        self.filters = filters;
    }

    /// Eat data.
    pub fn eat_data(&mut self, data: Box<Data>, settings: &AppConfigFields) {
        self.inner
            .eat_data(data, settings, &self.used_widgets, &self.filters);
    }

    /// Clean data.
    pub fn clean_data(&mut self, max_duration: Duration) {
        self.inner.time_series_data.prune(max_duration);
    }

    /// Reset data state.
    pub fn reset(&mut self) {
        self.frozen_state = FrozenState::NotFrozen;
        self.inner = InnerData::default();
    }
}

#[cfg(test)]
mod tests {
    use super::renamed_sensor_name;
    use std::collections::BTreeMap;

    #[test]
    fn renames_matching_sensor_and_keeps_other_names() {
        let renames = BTreeMap::from([
            ("spd5118".to_owned(), "Memory slot 1".to_owned()),
            ("spd5118 (1)".to_owned(), "Memory slot 2".to_owned()),
        ]);

        assert_eq!(
            renamed_sensor_name("spd5118".to_owned(), Some(&renames)),
            "Memory slot 1"
        );
        assert_eq!(
            renamed_sensor_name("spd5118 (1)".to_owned(), Some(&renames)),
            "Memory slot 2"
        );
        assert_eq!(renamed_sensor_name("cpu".to_owned(), Some(&renames)), "cpu");
        assert_eq!(renamed_sensor_name("cpu".to_owned(), None), "cpu");
    }
}
