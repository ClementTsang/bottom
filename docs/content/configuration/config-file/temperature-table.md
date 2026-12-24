# Temperature Table Configuration

The temperature table widget is configured under `[temperature]`.

## Default Sort Column

You can customize the default sort column (by default, it sorts by temperature sensor name in ascending order). For example, to sort by temperature:

```toml
[temperature]
default_sort = "Temp"
```

You can also set the sort order by changing `temperature.sort_order` with `"Ascending"` or `"Descending"`. Defaults to
`"Ascending"`:

```toml
[temperature]
sort_order = "Ascending"
```

### Sort Mode

By default, string columns use lexicographic sorting (e.g. `"temp10"` comes before `"temp2"`).
You can enable natural sort ordering to take numbers in the string into account (e.g. now `"temp10"` comes after `"temp2"`):

```toml
[temperature]
sort_mode = "Natural"
```

Can be set to either `"Lexical"` (the default) or `"Natural"`.

## Renaming Entries

You can rename entries in the temperature table by configuring `[temperature.sensor_rename]`. Each key is the
displayed sensor name to match, and each value is the name to show instead. Matching uses the displayed name,
including a suffix such as ` (1)` on duplicate sensor names.

```toml
[temperature.sensor_rename]
"spd5118" = "Memory slot 1"
"spd5118 (1)" = "Memory slot 2"
```

## Filtering Entries

You can filter out what entries to show by configuring `[temperature.sensor_filter]`. In particular you can set a list of things to filter with by setting `list`, and configure how that list is processed with the other options.

For example, here we are ignoring any sensor that has "cpu" or "wifi" in it.

```toml
[temperature.sensor_filter]
# Whether to ignore any matches. Defaults to true.
is_list_ignored = true

# A list of filters to try and match.
list = ["cpu", "wifi"]

# Whether to use regex. Defaults to false.
regex = false

# Whether to be case-sensitive. Defaults to false.
case_sensitive = false

# Whether to require matching the whole word. Defaults to false.
whole_word = false
```
