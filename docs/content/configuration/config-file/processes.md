# Processes Configuration

## Settings

If you want to change some of the default behaviour of the processes widget, you can configure some things in the config file.

| Field                   | Type    | Functionality                                                                                             |
| ----------------------- | ------- | --------------------------------------------------------------------------------------------------------- |
| `get_threads`           | Boolean | Gather process thread information. Linux only.                                                            |
| `highlight_containers`  | Boolean | Highlight names and commands for processes in containers, defaults to false. Linux only.                  |
| `hide_k_threads`        | Boolean | Hide kernel threads from being shown. Linux only.                                                         |
| `tree_collapse`         | Boolean | Collapse the process tree by default when tree mode is set.                                               |
| `process_command`       | Boolean | Shows the full command name instead of the process name by default.                                       |
| `disable_advanced_kill` | Boolean | Disable the advanced kill dialog and just show the basic one with no options. Linux, macOS, FreeBSD only. |
| `default_memory_value`  | Boolean | Defaults to showing process memory usage by value.                                                        |
| `default_grouped`       | Boolean | Groups processes with the same name by default. No effect if `--tree` is set.                             |
| `regex`                 | Boolean | Enables regex by default while searching.                                                                 |
| `case_sensitive`        | Boolean | Enables case sensitivity by default when searching.                                                       |
| `whole_word`            | Boolean | Enables whole-word matching by default while searching.                                                   |
| `default_tree`          | Boolean | Makes the process widget use tree mode by default.                                                        |
| `current_usage`         | Boolean | Calculates process CPU usage as a percentage of current usage rather than total usage.                    |
| `unnormalized_cpu`      | Boolean | Show process CPU% usage without averaging over the number of CPU cores.                                   |
| `sort_mode`             | String  | The default sort mode for string columns. One of `"Lexical"` or `"Natural"`. Defaults to `"Lexical"`.     |

## Columns

For more info on what columns are available, see the [widget page](../../usage/widgets/processes.md).

You can configure which columns are shown by the process widget by setting the `columns` setting:

```toml
[processes]
# Pick which columns you want to use in any order.
columns = ["cpu%", "mem%", "mem", "virt", "swap", "pid", "name", "command", "read", "write", "tread", "twrite", "state", "user", "uid", "gid", "group", "time", "priority", "gmem", "gmem%", "gpu%", "count", "container", "totalmem", "totalvirt", "pss", "private"]
```

By default, the following columns are used:

```toml
[processes]
columns = ["PID", "Name", "CPU%", "Mem%", "Virt", "R/s", "W/s", "T.Read", "T.Write", "User", "State", "GMem%", "GPU%", "Priority"]
```

The values are case-insensitive.

!!! Info

    Note that there are also some columns that only work on certain platforms:

    - `nice`, `gid`, and `group` only work on Unix platforms
    - `threads` only works on Linux and macOS at the moment
    - `container`, `pss`, and `private` only work on Linux.

    Additionally, some columns may not work if certain features are disabled during compilation
    (e.g. the GPU columns will not work if the `gpu` feature is disabled).

## Default Sort Column

By default, the process widget starts sorted by CPU usage in descending order. You can change the column it sorts by at startup:

```toml
[processes]
default_sort = "mem"
```

Any of the column names accepted by `columns` work here (e.g. `"cpu%"`, `"mem"`, `"pid"`, `"name"`, `"read"`, `"threads"`). If the
column you pick is not actually shown by the widget, the built-in default is used instead.

The same setting is also exposed as a CLI flag, which takes precedence over the config file:

```
btm --process_default_sort mem
```

You can also set the default order by changing `processes.sort_order` with `"Ascending"` or `"Descending"`. If not set, then by default, it will use a sort order that is reasonable (e.g. descending for CPU/memory usage, ascending for process names).

```toml
[processes]
sort_order = "Ascending"
```

### Sort Mode

By default, string columns use lexicographic sorting (e.g. `"proc10"` comes before `"proc2"`).
You can enable natural sort ordering to take numbers in the string into account (e.g. now `"proc10"` comes after `"proc2"`):

```toml
[processes]
sort_mode = "Natural"
```

Can be set to either `"Lexical"` (the default) or `"Natural"`.
