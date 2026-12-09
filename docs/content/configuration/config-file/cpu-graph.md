# CPU Configuration

If you want to change some of the default behaviour of the CPU graph widget, you can configure things under the `[cpu]` section.

## Default CPU graph selection

You can configure which CPU graph is shown by default on startup by setting `cpu.default`. Defaults to `"all"`, which
shows all entries.

```toml
[cpu]
# One of "all" (default), "average"/"avg"
default = "average"
```

## Show decimal

You can configure whether CPU usage values are shown with a decimal place by setting `cpu.show_decimal`. Defaults
to `false`.

```toml
[cpu]
show_decimal = true
```

## Hide average CPU entry

You can hide the average CPU entry entirely by setting `cpu.hide_avg_cpu`. Defaults to `false`.

```toml
[cpu]
hide_avg_cpu = true
```

## Legend position

You can set where the CPU chart legend is placed with `cpu.legend_position`. Valid values are `"left"`, `"right"`, or `"none"`. Defaults to `"right"`.

If set to `"none"`, note that at the moment you
cannot control which entry is shown.

```toml
[cpu]
legend_position = "none"
```

### Place legend on the left

You can place the CPU chart legend on the left by doing:

```toml
[cpu]
legend_position = "left"
```

For backwards compatibility, setting `cpu.left_legend` to
`true` also works (defaults to `false`):

```toml
[cpu]
left_legend = true
```

If both `left_legend = true` and `legend_position` are set, `left_legend` will take precedence as if `legend_position` was set to `"left"`.

## Average CPU row

In basic mode, you can give the average CPU entry a dedicated row by setting `cpu.basic_average_cpu_row`. Defaults to `false`.

```toml
[cpu]
basic_average_cpu_row = true
```
