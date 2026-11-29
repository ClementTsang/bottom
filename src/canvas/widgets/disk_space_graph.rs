use ratatui::{
    Frame,
    layout::{Constraint, Rect},
};
use timeless::data::ChunkedData;

use crate::{
    app::App,
    canvas::{
        Painter,
        components::time_series::{GraphData, LegendConstraints},
        drawing_utils::should_hide_x_label,
    },
    components::time_series::GraphDrawCtx,
};

impl Painter {
    pub fn draw_disk_space_graph(
        &self, f: &mut Frame<'_>, app_state: &mut App, draw_loc: Rect, widget_id: u64,
    ) {
        if let Some(widget_state) = app_state
            .states
            .disk_space_graph_state
            .get_mut_widget_state(widget_id)
        {
            let shared_data = app_state.data_store.get_data();
            let points = &shared_data.time_series_data.disk_used_percent;
            let times = &shared_data.time_series_data.time;

            let mount_map = super::disk_mount_map(&shared_data.disk_harvest);

            let border_style = self.get_border_style(widget_id, app_state.current_widget.widget_id);
            let graph_state = widget_state.graph.state_mut();
            let hide_x_labels = should_hide_x_label(
                app_state.app_config_fields.hide_time,
                app_state.app_config_fields.autohide_time,
                graph_state.autohide_timer_mut(),
                draw_loc,
            );
            let current_display_time = graph_state.current_display_time();

            let legend_type = &widget_state.legend;

            // Removed devices still visible in the window show "N/A".
            let mut entries: Vec<_> = points
                .iter()
                .filter(|(name, values)| {
                    mount_map.contains_key(name.as_str())
                        || super::has_data_in_window(values, times, current_display_time)
                })
                .collect();
            entries.sort_unstable_by_key(|(name, _)| *name);

            let legend_constraints = LegendConstraints {
                width: Constraint::Ratio(9, 10),
                height: Constraint::Ratio(1, 2),
            };

            let colours = &self.styles.disk_space_graph_colour_styles;

            let graph_data: Vec<GraphData<'_, f64>> = entries
                .iter()
                .enumerate()
                .map(|(idx, (name, values))| {
                    let display_name =
                        legend_type.display_name(name, mount_map.get(name.as_str()).copied());

                    let is_active = mount_map.contains_key(name.as_str());
                    let current_pct = times
                        .len()
                        .checked_sub(1)
                        .and_then(|index| latest_value_at_index(values, index));
                    let label = match (is_active, current_pct) {
                        (true, Some(pct)) => format!("{display_name}: {pct:.1}%").into(),
                        _ => format!("{display_name}: N/A").into(),
                    };

                    GraphData::default()
                        .name(label)
                        .style(super::cycle_style(colours, idx))
                        .time(times)
                        .values(values)
                })
                .collect();

            let marker = self.get_marker(app_state.app_config_fields.use_dot);

            widget_state.graph.draw(
                f,
                draw_loc,
                GraphDrawCtx {
                    title: " Disk Space ".into(),
                    border_style,
                    title_style: self.styles.widget_title_style,
                    graph_style: self.styles.graph_style,
                    general_widget_style: self.styles.general_widget_style,
                    border_type: self.styles.border_type,
                    marker,
                    hide_x_labels,
                    is_selected: app_state.current_widget.widget_id == widget_id,
                    is_expanded: app_state.is_expanded,
                    legend_position: app_state.app_config_fields.disk_space_legend_position,
                    legend_constraints: Some(legend_constraints),
                },
                graph_data,
            );
        }

        if app_state.should_get_widget_bounds()
            && let Some(widget) = app_state.widget_map.get_mut(&widget_id)
        {
            widget.top_left_corner = Some((draw_loc.x, draw_loc.y));
            widget.bottom_right_corner =
                Some((draw_loc.x + draw_loc.width, draw_loc.y + draw_loc.height));
        }
    }
}

fn latest_value_at_index(values: &ChunkedData<f64>, index: usize) -> Option<f64> {
    values
        .iter_with_index()
        .next_back()
        .filter(|(value_index, _)| *value_index == index)
        .map(|(_, value)| *value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_current_sample_does_not_reuse_old_value() {
        let mut values = ChunkedData::default();
        values.try_push(Some(45.0));

        assert_eq!(latest_value_at_index(&values, 0), Some(45.0));

        values.try_push(None);
        assert_eq!(latest_value_at_index(&values, 1), None);
    }
}
