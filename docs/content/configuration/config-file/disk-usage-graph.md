# Disk Usage Graph Configuration

The disk usage graph widget is configured under `[disk_space_graph]`.

## Legend Labels

By default, legend entries use disk names (for example, `sda` or `nvme0n1`). To use mount points instead:

```toml
[disk_space_graph]
legend = "mount"
```

Valid values are `"disk"` (the default) and `"mount"`. If a mount point is unavailable, the disk name is used. Devices without usage data, such as included unmounted devices, are labeled `N/A`.

## Legend Position

Set `legend_position` to `none`, `top-left`, `top`, `top-right`, `left`, `right`, `bottom-left`, `bottom`, or `bottom-right`. The default is `top-right`.

```toml
[disk_space_graph]
legend_position = "bottom-left"
```

## Filtering Entries

Use `[disk_space_graph.name_filter]` to include or exclude devices by name. The filter options are the same as for the [disk I/O graph](disk-io-graph.md#filtering-entries). For example, to hide `/dev/sda`:

```toml
[disk_space_graph.name_filter]
is_list_ignored = true
list = ["/dev/sda"]
regex = false
case_sensitive = false
whole_word = false
```

## Styling

Set `colours` under `[styles.disk_space_graph]` to choose line colours. Colours are assigned in order and cycle when there are more disks than colours.

```toml
[styles.disk_space_graph]
colours = ["light magenta", "light yellow", "light cyan"]
```
