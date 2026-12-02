use super::ManagerWindow;
use crate::config::{
    EnvEntry, GameConfig, ManagedCategory, ManagedEnvVar, ManagedFeatures, compute_managed_envvars,
    is_key_overridden_in_entries,
};
use adw::prelude::*;
use libadwaita as adw;
use std::cell::RefCell;
use std::rc::Rc;

type WarningUpdaterList = Rc<RefCell<Vec<Rc<dyn Fn()>>>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReadonlyEnvKind {
    Managed { from_game_override: bool },
    GlobalCustom,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ReadonlyEnvRow {
    key: String,
    value: String,
    source: String,
    kind: ReadonlyEnvKind,
}

struct ReadonlyRowWidgets {
    row: ReadonlyEnvRow,
    key_box: gtk4::Box,
    key_label: gtk4::Label,
    val_box: gtk4::Box,
    val_label: gtk4::Label,
    popover_label: gtk4::Label,
}

fn parse_key_entry_text(raw: &str) -> (String, bool) {
    let trimmed_start = raw.trim_start();
    if let Some(rest) = trimmed_start.strip_prefix('#') {
        (rest.trim_start_matches('#').trim_start().to_string(), false)
    } else {
        (raw.to_string(), true)
    }
}

fn format_key_for_entry(key: &str, enabled: bool) -> String {
    if enabled {
        key.to_string()
    } else {
        let clean = key.trim_start().trim_start_matches('#').trim_start();
        format!("#{}", clean)
    }
}

fn build_ordered_readonly_rows(
    is_global: bool,
    managed_vars: &[ManagedEnvVar],
    global_custom_entries: &[EnvEntry],
) -> Vec<ReadonlyEnvRow> {
    let mut rows = Vec::new();

    let push_managed = |rows: &mut Vec<ReadonlyEnvRow>, from_game: bool, category: ManagedCategory| {
        for m in managed_vars
            .iter()
            .filter(|m| m.from_game_override == from_game && m.category == category)
        {
            rows.push(ReadonlyEnvRow {
                key: m.key.clone(),
                value: m.value.clone(),
                source: m.source.clone(),
                kind: ReadonlyEnvKind::Managed {
                    from_game_override: m.from_game_override,
                },
            });
        }
    };

    // 1. Global: wrappers -> managed configs -> global envvar table (when viewing a game)
    push_managed(&mut rows, false, ManagedCategory::Wrapper);
    push_managed(&mut rows, false, ManagedCategory::ManagedConfig);

    if !is_global {
        for entry in global_custom_entries
            .iter()
            .filter(|e| e.enabled && !e.key.trim().is_empty() && e.is_custom_entry())
        {
            rows.push(ReadonlyEnvRow {
                key: entry.key.trim().to_string(),
                value: entry.value.clone(),
                source: "Global environment variables".to_string(),
                kind: ReadonlyEnvKind::GlobalCustom,
            });
        }

        // 2. Game override: wrappers -> managed configs (followed by game's editable table)
        push_managed(&mut rows, true, ManagedCategory::Wrapper);
        push_managed(&mut rows, true, ManagedCategory::ManagedConfig);
    }

    rows
}

fn is_readonly_row_overridden(
    row: &ReadonlyEnvRow,
    current_custom_entries: &[EnvEntry],
    global_custom_entries: &[EnvEntry],
    managed_vars: &[ManagedEnvVar],
) -> bool {
    match row.kind {
        ReadonlyEnvKind::Managed { from_game_override } => {
            if is_key_overridden_in_entries(current_custom_entries, &row.key) {
                return true;
            }
            !from_game_override && is_key_overridden_in_entries(global_custom_entries, &row.key)
        }
        ReadonlyEnvKind::GlobalCustom => {
            is_key_overridden_in_entries(current_custom_entries, &row.key)
                || managed_vars
                    .iter()
                    .any(|m| m.from_game_override && m.key.trim() == row.key.trim())
        }
    }
}

fn readonly_row_for_custom_key<'a>(
    clean_key: &str,
    enabled: bool,
    readonly_rows: &'a [ReadonlyEnvRow],
) -> Option<&'a ReadonlyEnvRow> {
    if !enabled || clean_key.is_empty() {
        return None;
    }
    readonly_rows.iter().rfind(|r| r.key == clean_key)
}

fn compute_current_env_context(mgr: &ManagerWindow, idx: usize) -> (Vec<ManagedEnvVar>, Vec<EnvEntry>) {
    let (is_global, current_entries, global_entries) = {
        let configs = mgr.configs.borrow();
        let is_global = configs.get(idx).is_some_and(|c| c.id == "global");
        let cur = configs.get(idx).map(|c| c.entries.clone()).unwrap_or_default();
        let glob = if !is_global {
            configs
                .iter()
                .find(|c| c.id == "global")
                .map(|c| c.entries.clone())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        (is_global, cur, glob)
    };

    let active_mf = mgr
        .current_managed
        .borrow()
        .clone()
        .unwrap_or_else(|| ManagedFeatures::extract(&current_entries, is_global));

    if is_global {
        (compute_managed_envvars(&active_mf, None), Vec::new())
    } else {
        let global_mf = ManagedFeatures::extract(&global_entries, true);
        let global_custom: Vec<EnvEntry> = global_entries.into_iter().filter(|e| e.is_custom_entry()).collect();
        (compute_managed_envvars(&global_mf, Some(&active_mf)), global_custom)
    }
}

fn wrap_val_entry_with_delete(val_entry: &gtk4::Entry, delete_btn: &gtk4::Button) -> gtk4::Overlay {
    let overlay = gtk4::Overlay::builder()
        .hexpand(true)
        .valign(gtk4::Align::Center)
        .build();
    overlay.set_child(Some(val_entry));
    overlay.add_overlay(delete_btn);
    overlay
}

fn build_delete_button() -> gtk4::Button {
    gtk4::Button::builder()
        .icon_name("user-trash-symbolic")
        .tooltip_text("Delete override")
        .css_classes(["flat", "circular", "env-val-delete"])
        .halign(gtk4::Align::End)
        .valign(gtk4::Align::Center)
        .margin_end(5)
        .can_target(false)
        .focusable(false)
        .build()
}

fn apply_disabled_style(key_entry: &gtk4::Entry, val_entry: &gtk4::Entry, enabled: bool) {
    let attrs = gtk4::pango::AttrList::new();
    if enabled {
        key_entry.remove_css_class("disabled-entry");
        val_entry.remove_css_class("disabled-entry");
    } else {
        attrs.insert(gtk4::pango::AttrInt::new_strikethrough(true));
        key_entry.add_css_class("disabled-entry");
        val_entry.add_css_class("disabled-entry");
    }
    key_entry.set_attributes(&attrs);
    val_entry.set_attributes(&attrs);
}

fn update_row_modified_style(
    key_entry: &gtk4::Entry,
    val_entry: &gtk4::Entry,
    disk_configs: &Rc<RefCell<Vec<GameConfig>>>,
    config_idx: usize,
) {
    let (cur_k, cur_enabled) = parse_key_entry_text(&key_entry.text());
    let cur_v = val_entry.text().to_string();
    let in_disk = disk_configs
        .borrow()
        .get(config_idx)
        .map(|d| {
            d.entries
                .iter()
                .any(|e| e.is_custom_entry() && e.key == cur_k && e.value == cur_v && e.enabled == cur_enabled)
        })
        .unwrap_or(false);
    if in_disk {
        key_entry.remove_css_class("modified-entry");
        val_entry.remove_css_class("modified-entry");
    } else {
        key_entry.add_css_class("modified-entry");
        val_entry.add_css_class("modified-entry");
    }
}

fn wire_key_warning(entry: &gtk4::Entry, readonly_data_state: Rc<RefCell<Vec<ReadonlyEnvRow>>>) -> Rc<dyn Fn()> {
    let popover = gtk4::Popover::builder()
        .autohide(false)
        .can_target(false)
        .focusable(false)
        .position(gtk4::PositionType::Top)
        .css_classes(["warning-popover"])
        .build();
    popover.set_parent(entry);

    let label = gtk4::Label::builder()
        .label("")
        .css_classes(["warning-popover-label"])
        .build();
    popover.set_child(Some(&label));

    let update_warning: Rc<dyn Fn()> = {
        let entry = entry.clone();
        let popover = popover.clone();
        let label = label.clone();
        let readonly_data_state = readonly_data_state.clone();
        Rc::new(move || {
            let raw = entry.text().to_string();
            let (parsed_key, enabled) = parse_key_entry_text(&raw);
            let clean = parsed_key.trim();

            let warning_msg =
                if let Some(row) = readonly_row_for_custom_key(clean, enabled, &readonly_data_state.borrow()) {
                    match row.kind {
                        ReadonlyEnvKind::Managed { .. } => Some(format!("Overrides managed config: {}", row.source)),
                        ReadonlyEnvKind::GlobalCustom => Some(format!("Overrides {}", row.source)),
                    }
                } else if !clean.is_empty() && clean.starts_with("NEUTRON_") {
                    Some("Reserved Neutron configuration key; use the options above.".to_string())
                } else {
                    None
                };

            if let Some(msg) = warning_msg {
                label.set_text(&msg);
                entry.set_icon_from_icon_name(gtk4::EntryIconPosition::Secondary, Some("dialog-warning-symbolic"));
                entry.set_icon_activatable(gtk4::EntryIconPosition::Secondary, false);
                entry.set_icon_sensitive(gtk4::EntryIconPosition::Secondary, true);
                entry.set_icon_tooltip_text(gtk4::EntryIconPosition::Secondary, None);
                entry.add_css_class("env-override-warning");
            } else {
                if popover.is_visible() {
                    popover.popdown();
                }
                entry.set_icon_from_icon_name(gtk4::EntryIconPosition::Secondary, None);
                entry.set_icon_tooltip_text(gtk4::EntryIconPosition::Secondary, None);
                entry.remove_css_class("env-override-warning");
            }
        })
    };

    let motion = gtk4::EventControllerMotion::new();
    let check_hover: Rc<dyn Fn(f64, f64)> = {
        let entry = entry.clone();
        let popover = popover.clone();
        Rc::new(move |x, y| {
            if entry.icon_name(gtk4::EntryIconPosition::Secondary).is_some() {
                let rect = entry.icon_area(gtk4::EntryIconPosition::Secondary);
                let rx = rect.x();
                let ry = rect.y();
                let rw = rect.width();
                let rh = rect.height();
                if rw > 0 && rh > 0 {
                    let hit = (x as i32) >= rx - 4
                        && (x as i32) <= rx + rw + 4
                        && (y as i32) >= (ry - 6).max(0)
                        && (y as i32) <= ry + rh + 6;
                    if hit {
                        if !popover.is_visible() {
                            popover.set_pointing_to(Some(&rect));
                            popover.popup();
                        }
                        return;
                    }
                }
            }
            if popover.is_visible() {
                popover.popdown();
            }
        })
    };

    {
        let check_hover = check_hover.clone();
        motion.connect_enter(move |_, x, y| {
            check_hover(x, y);
        });
    }
    {
        let check_hover = check_hover;
        motion.connect_motion(move |_, x, y| {
            check_hover(x, y);
        });
    }
    {
        let popover = popover.clone();
        motion.connect_leave(move |_| {
            if popover.is_visible() {
                popover.popdown();
            }
        });
    }
    {
        let popover = popover;
        entry.connect_unmap(move |_| {
            if popover.is_visible() {
                popover.popdown();
            }
        });
    }

    entry.add_controller(motion);

    {
        let uw = update_warning.clone();
        entry.connect_changed(move |_| {
            uw();
        });
    }

    update_warning();
    update_warning
}

fn wire_ellipsized_tooltip(label: &gtk4::Label, full_text: String) {
    label.set_has_tooltip(true);
    label.connect_query_tooltip(move |lbl, _x, _y, _keyboard_mode, tooltip| {
        if lbl.layout().is_ellipsized() {
            tooltip.set_text(Some(&full_text));
            true
        } else {
            false
        }
    });
}

fn build_readonly_row_widgets(row: ReadonlyEnvRow) -> ReadonlyRowWidgets {
    let key_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(6)
        .hexpand(true)
        .valign(gtk4::Align::Center)
        .build();

    let key_label = gtk4::Label::builder()
        .halign(gtk4::Align::Start)
        .valign(gtk4::Align::Center)
        .hexpand(true)
        .selectable(true)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .use_markup(true)
        .css_classes(["monospace"])
        .build();
    wire_ellipsized_tooltip(&key_label, row.key.clone());

    let info_icon = gtk4::Image::builder()
        .icon_name("help-about-symbolic")
        .pixel_size(14)
        .valign(gtk4::Align::Center)
        .halign(gtk4::Align::End)
        .margin_end(4)
        .css_classes(["managed-info-icon"])
        .build();

    let popover = gtk4::Popover::builder()
        .autohide(false)
        .can_target(false)
        .focusable(false)
        .position(gtk4::PositionType::Top)
        .css_classes(["warning-popover"])
        .build();
    popover.set_parent(&info_icon);

    let popover_label = gtk4::Label::builder()
        .label(format!("Injected by {}", row.source))
        .css_classes(["warning-popover-label"])
        .build();
    popover.set_child(Some(&popover_label));

    key_box.append(&key_label);
    key_box.append(&info_icon);

    let val_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .hexpand(true)
        .valign(gtk4::Align::Center)
        .build();

    let val_label = gtk4::Label::builder()
        .halign(gtk4::Align::Start)
        .valign(gtk4::Align::Center)
        .hexpand(true)
        .selectable(true)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .use_markup(true)
        .css_classes(["monospace"])
        .build();
    wire_ellipsized_tooltip(&val_label, row.value.clone());
    val_box.append(&val_label);

    let key_motion = gtk4::EventControllerMotion::new();
    let val_motion = gtk4::EventControllerMotion::new();
    let icon_motion = gtk4::EventControllerMotion::new();

    let is_key_hovered = Rc::new(RefCell::new(false));
    let is_val_hovered = Rc::new(RefCell::new(false));
    let is_icon_hovered = Rc::new(RefCell::new(false));

    let update_hover = {
        let info_icon = info_icon.clone();
        let is_key_hovered = is_key_hovered.clone();
        let is_val_hovered = is_val_hovered.clone();
        let is_icon_hovered = is_icon_hovered.clone();
        move || {
            let show = *is_key_hovered.borrow() || *is_val_hovered.borrow() || *is_icon_hovered.borrow();
            if show {
                info_icon.add_css_class("show-info");
            } else {
                info_icon.remove_css_class("show-info");
            }
        }
    };

    {
        let is_key_hovered = is_key_hovered.clone();
        let update_hover = update_hover.clone();
        key_motion.connect_enter(move |_, _, _| {
            *is_key_hovered.borrow_mut() = true;
            update_hover();
        });
    }
    {
        let is_key_hovered = is_key_hovered;
        let update_hover = update_hover.clone();
        key_motion.connect_leave(move |_| {
            *is_key_hovered.borrow_mut() = false;
            update_hover();
        });
    }

    {
        let is_val_hovered = is_val_hovered.clone();
        let update_hover = update_hover.clone();
        val_motion.connect_enter(move |_, _, _| {
            *is_val_hovered.borrow_mut() = true;
            update_hover();
        });
    }
    {
        let is_val_hovered = is_val_hovered;
        let update_hover = update_hover.clone();
        val_motion.connect_leave(move |_| {
            *is_val_hovered.borrow_mut() = false;
            update_hover();
        });
    }

    {
        let is_icon_hovered = is_icon_hovered.clone();
        let update_hover = update_hover.clone();
        let popover = popover.clone();
        icon_motion.connect_enter(move |_, _, _| {
            *is_icon_hovered.borrow_mut() = true;
            update_hover();
            if !popover.is_visible() {
                popover.popup();
            }
        });
    }
    {
        let is_icon_hovered = is_icon_hovered;
        let update_hover = update_hover;
        let popover = popover.clone();
        icon_motion.connect_leave(move |_| {
            *is_icon_hovered.borrow_mut() = false;
            update_hover();
            if popover.is_visible() {
                popover.popdown();
            }
        });
    }
    {
        let popover = popover;
        info_icon.connect_unmap(move |_| {
            if popover.is_visible() {
                popover.popdown();
            }
        });
    }

    key_box.add_controller(key_motion);
    val_box.add_controller(val_motion);
    info_icon.add_controller(icon_motion);

    ReadonlyRowWidgets {
        row,
        key_box,
        key_label,
        val_box,
        val_label,
        popover_label,
    }
}

fn apply_readonly_row_overridden_style(widget: &ReadonlyRowWidgets, overridden: bool) {
    let escaped_key = gtk4::glib::markup_escape_text(&widget.row.key);
    let escaped_val = gtk4::glib::markup_escape_text(&widget.row.value);
    if overridden {
        widget.key_label.set_markup(&format!("<s>{}</s>", escaped_key));
        widget.val_label.set_markup(&format!("<s>{}</s>", escaped_val));
        widget.key_label.add_css_class("dim-label");
        widget.val_label.add_css_class("dim-label");
        widget.key_label.add_css_class("strikethrough");
        widget.val_label.add_css_class("strikethrough");
        widget
            .popover_label
            .set_text(&format!("Injected by {} (overridden)", widget.row.source));
    } else {
        widget.key_label.set_markup(&escaped_key);
        widget.val_label.set_markup(&escaped_val);
        widget.key_label.remove_css_class("dim-label");
        widget.val_label.remove_css_class("dim-label");
        widget.key_label.remove_css_class("strikethrough");
        widget.val_label.remove_css_class("strikethrough");
        widget
            .popover_label
            .set_text(&format!("Injected by {}", widget.row.source));
    }
}

pub fn build_env_group(mgr: &ManagerWindow, idx: usize) -> adw::PreferencesGroup {
    let env_group = adw::PreferencesGroup::builder().title("Environment variables").build();

    let card = build_custom_table(mgr, idx);
    env_group.add(&card);

    env_group
}

fn build_custom_table(mgr: &ManagerWindow, idx: usize) -> gtk4::Box {
    let is_global = mgr.configs.borrow()[idx].id == "global";

    let (initial_managed, initial_global_custom) = compute_current_env_context(mgr, idx);
    let initial_readonly = build_ordered_readonly_rows(is_global, &initial_managed, &initial_global_custom);

    let managed_vars_state: Rc<RefCell<Vec<ManagedEnvVar>>> = Rc::new(RefCell::new(initial_managed));
    let readonly_data_state: Rc<RefCell<Vec<ReadonlyEnvRow>>> = Rc::new(RefCell::new(initial_readonly));
    let readonly_rows: Rc<RefCell<Vec<ReadonlyRowWidgets>>> = Rc::new(RefCell::new(Vec::new()));
    let custom_row_widgets: Rc<RefCell<Vec<(gtk4::Widget, gtk4::Widget)>>> = Rc::new(RefCell::new(Vec::new()));
    let custom_warning_updaters: WarningUpdaterList = Rc::new(RefCell::new(Vec::new()));

    let card = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .css_classes(["card", "env-card"])
        .build();

    let grid = gtk4::Grid::builder()
        .column_homogeneous(true)
        .column_spacing(12)
        .row_spacing(8)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(14)
        .margin_end(14)
        .build();

    let key_hdr = gtk4::Label::builder()
        .label("VARIABLE")
        .halign(gtk4::Align::Start)
        .hexpand(true)
        .css_classes(["heading", "dim-label", "table-header"])
        .build();
    let val_hdr = gtk4::Label::builder()
        .label("VALUE")
        .halign(gtk4::Align::Start)
        .hexpand(true)
        .css_classes(["heading", "dim-label", "table-header"])
        .build();

    attach_env_grid_row(&grid, &key_hdr, &val_hdr, 0);

    let h_sep = gtk4::Separator::new(gtk4::Orientation::Horizontal);
    grid.attach(&h_sep, 0, 1, 5, 1);

    // 1. Initial ordered read-only rows (global wrappers/managed/table, then game wrappers/managed)
    {
        let r_data = readonly_data_state.borrow();
        let mut r_rows = readonly_rows.borrow_mut();
        for (i, row_data) in r_data.iter().enumerate() {
            let row_w = build_readonly_row_widgets(row_data.clone());
            attach_env_grid_row(&grid, &row_w.key_box, &row_w.val_box, (2 + i) as i32);
            r_rows.push(row_w);
        }
    }

    // 2. Editable custom rows for the current config (always last in its scope)
    let custom_indices: Vec<usize> = {
        let c = mgr.configs.borrow();
        c[idx]
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.is_custom_entry())
            .map(|(i, _)| i)
            .collect()
    };

    let mut row_num = 2 + readonly_rows.borrow().len() as i32;
    let configs = mgr.configs.clone();

    for real_idx in custom_indices {
        let (key_val, value_val, enabled_val) = {
            let c = configs.borrow();
            let e = &c[idx].entries[real_idx];
            (e.key.clone(), e.value.clone(), e.enabled)
        };

        let display_key = format_key_for_entry(&key_val, enabled_val);
        let key_entry = gtk4::Entry::builder()
            .text(&display_key)
            .placeholder_text("KEY")
            .width_chars(1)
            .hexpand(true)
            .css_classes(["monospace", "env-key-entry"])
            .valign(gtk4::Align::Center)
            .build();

        let update_warning = wire_key_warning(&key_entry, readonly_data_state.clone());
        custom_warning_updaters.borrow_mut().push(update_warning);

        let val_entry = gtk4::Entry::builder()
            .text(&value_val)
            .placeholder_text("VALUE")
            .width_chars(1)
            .hexpand(true)
            .css_classes(["monospace", "env-val-entry"])
            .valign(gtk4::Align::Center)
            .build();

        let delete_btn = build_delete_button();
        let val_overlay = wrap_val_entry_with_delete(&val_entry, &delete_btn);

        apply_disabled_style(&key_entry, &val_entry, enabled_val);
        update_row_modified_style(&key_entry, &val_entry, &mgr.disk_configs, idx);

        // Connect in-place edits
        {
            let configs = configs.clone();
            let ke = key_entry.clone();
            let ve = val_entry.clone();
            let mgr = mgr.clone();
            key_entry.connect_changed(move |_| {
                let (clean_k, enabled) = parse_key_entry_text(&ke.text());
                {
                    let mut c = configs.borrow_mut();
                    if let Some(entry) = c[idx].entries.get_mut(real_idx) {
                        entry.key = clean_k;
                        entry.enabled = enabled;
                    }
                }
                apply_disabled_style(&ke, &ve, enabled);
                update_row_modified_style(&ke, &ve, &mgr.disk_configs, idx);
                mgr.update_dirty_state();
            });
        }

        {
            let configs = configs.clone();
            let ke = key_entry.clone();
            let ve = val_entry.clone();
            let mgr = mgr.clone();
            val_entry.connect_changed(move |_| {
                {
                    let mut c = configs.borrow_mut();
                    if let Some(entry) = c[idx].entries.get_mut(real_idx) {
                        entry.value = ve.text().to_string();
                    }
                }
                update_row_modified_style(&ke, &ve, &mgr.disk_configs, idx);
                mgr.update_dirty_state();
            });
        }

        wire_row_controls_visibility(&key_entry, &val_overlay, &val_entry, &delete_btn);

        {
            let configs = configs.clone();
            let mgr = mgr.clone();
            delete_btn.connect_clicked(move |_| {
                configs.borrow_mut()[idx].entries.remove(real_idx);
                mgr.render_editor(idx);
                mgr.update_dirty_state();
            });
        }

        attach_env_grid_row(&grid, &key_entry, &val_overlay, row_num);
        custom_row_widgets
            .borrow_mut()
            .push((key_entry.upcast(), val_overlay.upcast()));
        row_num += 1;
    }

    attach_empty_row(
        &grid,
        row_num,
        idx,
        configs,
        mgr.clone(),
        readonly_data_state.clone(),
        readonly_rows.clone(),
        custom_row_widgets.clone(),
        custom_warning_updaters.clone(),
    );

    card.append(&grid);

    // Wire live read-only envvar ordering + override strikethrough + warning sync
    let refresh_managed: Rc<dyn Fn()> = {
        let mgr = mgr.clone();
        let grid = grid.clone();
        let managed_vars_state = managed_vars_state.clone();
        let readonly_data_state = readonly_data_state.clone();
        let readonly_rows = readonly_rows.clone();
        let custom_row_widgets = custom_row_widgets.clone();
        let custom_warning_updaters = custom_warning_updaters.clone();
        Rc::new(move || {
            let (new_managed, global_custom_entries) = compute_current_env_context(&mgr, idx);
            let new_readonly = build_ordered_readonly_rows(is_global, &new_managed, &global_custom_entries);

            let readonly_changed = new_readonly != *readonly_data_state.borrow();
            if readonly_changed {
                let old_len = readonly_rows.borrow().len();
                let new_len = new_readonly.len();

                {
                    let mut r_rows = readonly_rows.borrow_mut();
                    for rw in r_rows.drain(..) {
                        grid.remove(&rw.key_box);
                        grid.remove(&rw.val_box);
                    }
                }

                if new_len != old_len {
                    let c_widgets = custom_row_widgets.borrow();
                    for (w0, w1) in c_widgets.iter() {
                        grid.remove(w0);
                        grid.remove(w1);
                    }
                }

                {
                    let mut r_rows = readonly_rows.borrow_mut();
                    for (i, row_data) in new_readonly.iter().enumerate() {
                        let rw = build_readonly_row_widgets(row_data.clone());
                        attach_env_grid_row(&grid, &rw.key_box, &rw.val_box, (2 + i) as i32);
                        r_rows.push(rw);
                    }
                }

                if new_len != old_len {
                    let c_widgets = custom_row_widgets.borrow();
                    for (i, (w0, w1)) in c_widgets.iter().enumerate() {
                        let r = (2 + new_len + i) as i32;
                        attach_env_grid_row(&grid, w0, w1, r);
                    }
                }

                *readonly_data_state.borrow_mut() = new_readonly;
            }

            *managed_vars_state.borrow_mut() = new_managed;

            let current_custom_entries = {
                let configs = mgr.configs.borrow();
                configs
                    .get(idx)
                    .map(|c| {
                        c.entries
                            .iter()
                            .filter(|e| e.is_custom_entry())
                            .cloned()
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default()
            };

            {
                let m_vars = managed_vars_state.borrow();
                let r_rows = readonly_rows.borrow();
                for rw in r_rows.iter() {
                    let overridden =
                        is_readonly_row_overridden(&rw.row, &current_custom_entries, &global_custom_entries, &m_vars);
                    apply_readonly_row_overridden_style(rw, overridden);
                }
            }

            for updater in custom_warning_updaters.borrow().iter() {
                updater();
            }
        })
    };

    refresh_managed();
    *mgr.env_managed_refresh.borrow_mut() = Some(refresh_managed);

    card
}

fn wire_row_controls_visibility(
    key_entry: &gtk4::Entry,
    val_overlay: &gtk4::Overlay,
    val_entry: &gtk4::Entry,
    delete_btn: &gtk4::Button,
) {
    let key_focus = gtk4::EventControllerFocus::new();
    let val_focus = gtk4::EventControllerFocus::new();
    let key_motion = gtk4::EventControllerMotion::new();
    let val_motion = gtk4::EventControllerMotion::new();

    key_entry.add_controller(key_focus.clone());
    val_overlay.add_controller(val_focus.clone());
    key_entry.add_controller(key_motion.clone());
    val_overlay.add_controller(val_motion.clone());

    let is_key_focused = Rc::new(RefCell::new(
        key_focus.contains_focus() || key_entry.focus_child().is_some() || key_entry.has_focus(),
    ));
    let is_val_focused = Rc::new(RefCell::new(
        val_focus.contains_focus() || val_entry.focus_child().is_some() || val_entry.has_focus(),
    ));
    let is_key_hovered = Rc::new(RefCell::new(key_motion.contains_pointer()));
    let is_val_hovered = Rc::new(RefCell::new(val_motion.contains_pointer()));

    let update_controls = {
        let val_entry = val_entry.clone();
        let delete_btn = delete_btn.clone();
        let is_key_focused = is_key_focused.clone();
        let is_val_focused = is_val_focused.clone();
        let is_key_hovered = is_key_hovered.clone();
        let is_val_hovered = is_val_hovered.clone();

        move || {
            let should_show = *is_key_focused.borrow()
                || *is_val_focused.borrow()
                || *is_key_hovered.borrow()
                || *is_val_hovered.borrow();

            if should_show {
                val_entry.add_css_class("show-trash");
                delete_btn.add_css_class("show-trash");
                delete_btn.set_can_target(true);
                delete_btn.set_focusable(true);
            } else {
                val_entry.remove_css_class("show-trash");
                delete_btn.remove_css_class("show-trash");
                delete_btn.set_can_target(false);
                delete_btn.set_focusable(false);
            }
        }
    };

    {
        let is_key_focused = is_key_focused.clone();
        let update = update_controls.clone();
        key_focus.connect_enter(move |_| {
            *is_key_focused.borrow_mut() = true;
            update();
        });
    }
    {
        let is_key_focused = is_key_focused;
        let update = update_controls.clone();
        key_focus.connect_leave(move |_| {
            *is_key_focused.borrow_mut() = false;
            update();
        });
    }

    {
        let is_val_focused = is_val_focused.clone();
        let update = update_controls.clone();
        val_focus.connect_enter(move |_| {
            *is_val_focused.borrow_mut() = true;
            update();
        });
    }
    {
        let is_val_focused = is_val_focused;
        let update = update_controls.clone();
        val_focus.connect_leave(move |_| {
            *is_val_focused.borrow_mut() = false;
            update();
        });
    }

    {
        let is_key_hovered = is_key_hovered.clone();
        let update = update_controls.clone();
        key_motion.connect_enter(move |_, _, _| {
            *is_key_hovered.borrow_mut() = true;
            update();
        });
    }
    {
        let is_key_hovered = is_key_hovered;
        let update = update_controls.clone();
        key_motion.connect_leave(move |_| {
            *is_key_hovered.borrow_mut() = false;
            update();
        });
    }

    {
        let is_val_hovered = is_val_hovered.clone();
        let update = update_controls.clone();
        val_motion.connect_enter(move |_, _, _| {
            *is_val_hovered.borrow_mut() = true;
            update();
        });
    }
    {
        let is_val_hovered = is_val_hovered;
        let update = update_controls.clone();
        val_motion.connect_leave(move |_| {
            *is_val_hovered.borrow_mut() = false;
            update();
        });
    }

    update_controls();
}

fn attach_env_grid_row(
    grid: &gtk4::Grid,
    key_widget: &impl IsA<gtk4::Widget>,
    val_widget: &impl IsA<gtk4::Widget>,
    row: i32,
) {
    // Homogeneous 5-column grid: 3/5 width for keys, 2/5 width for values.
    grid.attach(key_widget, 0, row, 3, 1);
    grid.attach(val_widget, 3, row, 2, 1);
}

#[allow(clippy::too_many_arguments)]
fn attach_empty_row(
    grid: &gtk4::Grid,
    row_num: i32,
    config_idx: usize,
    configs: Rc<RefCell<Vec<GameConfig>>>,
    mgr: ManagerWindow,
    readonly_data_state: Rc<RefCell<Vec<ReadonlyEnvRow>>>,
    readonly_rows: Rc<RefCell<Vec<ReadonlyRowWidgets>>>,
    custom_row_widgets: Rc<RefCell<Vec<(gtk4::Widget, gtk4::Widget)>>>,
    custom_warning_updaters: WarningUpdaterList,
) {
    let empty_key = gtk4::Entry::builder()
        .placeholder_text("NEW_VARIABLE")
        .width_chars(1)
        .hexpand(true)
        .css_classes(["monospace", "env-key-entry"])
        .valign(gtk4::Align::Center)
        .build();

    let update_empty_warning = wire_key_warning(&empty_key, readonly_data_state.clone());
    custom_warning_updaters.borrow_mut().push(update_empty_warning.clone());

    let empty_val = gtk4::Entry::builder()
        .placeholder_text("VALUE")
        .width_chars(1)
        .hexpand(true)
        .css_classes(["monospace", "env-val-entry"])
        .valign(gtk4::Align::Center)
        .build();

    let empty_delete_btn = build_delete_button();
    let empty_val_overlay = wrap_val_entry_with_delete(&empty_val, &empty_delete_btn);

    attach_env_grid_row(&grid, &empty_key, &empty_val_overlay, row_num);
    custom_row_widgets
        .borrow_mut()
        .push((empty_key.clone().upcast(), empty_val_overlay.clone().upcast()));

    let committed = Rc::new(RefCell::new(false));
    let grid_clone = grid.clone();

    let on_input: Rc<dyn Fn()> = {
        let configs = configs.clone();
        let mgr = mgr.clone();
        let empty_key = empty_key.clone();
        let empty_val = empty_val.clone();
        let empty_val_overlay = empty_val_overlay.clone();
        let empty_delete_btn = empty_delete_btn.clone();
        let committed = committed.clone();
        let grid = grid_clone;
        let update_empty_warning = update_empty_warning.clone();
        let readonly_data_state = readonly_data_state.clone();
        let readonly_rows = readonly_rows.clone();
        let custom_row_widgets = custom_row_widgets.clone();
        let custom_warning_updaters = custom_warning_updaters.clone();

        Rc::new(move || {
            if *committed.borrow() {
                return;
            }

            let raw_k = empty_key.text().to_string();
            let v = empty_val.text().to_string();

            if !raw_k.is_empty() || !v.is_empty() {
                *committed.borrow_mut() = true;

                let (clean_k, enabled) = parse_key_entry_text(&raw_k);
                let new_real_idx = configs.borrow()[config_idx].entries.len();
                configs.borrow_mut()[config_idx].entries.push(EnvEntry {
                    key: clean_k,
                    value: v,
                    enabled,
                    is_custom: true,
                    comment_above: None,
                });

                apply_disabled_style(&empty_key, &empty_val, enabled);
                update_row_modified_style(&empty_key, &empty_val, &mgr.disk_configs, config_idx);
                update_empty_warning();

                wire_row_controls_visibility(&empty_key, &empty_val_overlay, &empty_val, &empty_delete_btn);

                {
                    let configs = configs.clone();
                    let mgr = mgr.clone();
                    empty_delete_btn.connect_clicked(move |_| {
                        configs.borrow_mut()[config_idx].entries.remove(new_real_idx);
                        mgr.render_editor(config_idx);
                        mgr.update_dirty_state();
                    });
                }

                {
                    let configs = configs.clone();
                    let ke = empty_key.clone();
                    let ve = empty_val.clone();
                    let mgr = mgr.clone();
                    empty_key.connect_changed(move |_| {
                        let (clean_k, enabled) = parse_key_entry_text(&ke.text());
                        {
                            let mut c = configs.borrow_mut();
                            if let Some(entry) = c[config_idx].entries.get_mut(new_real_idx) {
                                entry.key = clean_k;
                                entry.enabled = enabled;
                            }
                        }
                        apply_disabled_style(&ke, &ve, enabled);
                        update_row_modified_style(&ke, &ve, &mgr.disk_configs, config_idx);
                        mgr.update_dirty_state();
                    });
                }
                {
                    let configs = configs.clone();
                    let ke = empty_key.clone();
                    let ve = empty_val.clone();
                    let mgr = mgr.clone();
                    empty_val.connect_changed(move |_| {
                        {
                            let mut c = configs.borrow_mut();
                            if let Some(entry) = c[config_idx].entries.get_mut(new_real_idx) {
                                entry.value = ve.text().to_string();
                            }
                        }
                        update_row_modified_style(&ke, &ve, &mgr.disk_configs, config_idx);
                        mgr.update_dirty_state();
                    });
                }

                mgr.update_dirty_state();
                let next_row = (2 + readonly_rows.borrow().len() + custom_row_widgets.borrow().len()) as i32;
                attach_empty_row(
                    &grid,
                    next_row,
                    config_idx,
                    configs.clone(),
                    mgr.clone(),
                    readonly_data_state.clone(),
                    readonly_rows.clone(),
                    custom_row_widgets.clone(),
                    custom_warning_updaters.clone(),
                );
            }
        })
    };

    {
        let on_input = on_input.clone();
        empty_key.connect_changed(move |_| on_input());
    }
    {
        let on_input = on_input;
        empty_val.connect_changed(move |_| on_input());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_custom(key: &str, value: &str, enabled: bool) -> EnvEntry {
        EnvEntry {
            key: key.to_string(),
            value: value.to_string(),
            enabled,
            is_custom: true,
            comment_above: None,
        }
    }

    #[test]
    fn test_parse_key_entry_text() {
        assert_eq!(parse_key_entry_text("DXVK_HUD"), ("DXVK_HUD".to_string(), true));
        assert_eq!(parse_key_entry_text("#DXVK_HUD"), ("DXVK_HUD".to_string(), false));
        assert_eq!(parse_key_entry_text("# DXVK_HUD"), ("DXVK_HUD".to_string(), false));
        assert_eq!(parse_key_entry_text("  #DXVK_HUD"), ("DXVK_HUD".to_string(), false));
        assert_eq!(parse_key_entry_text("##DXVK_HUD"), ("DXVK_HUD".to_string(), false));
        assert_eq!(parse_key_entry_text("#"), ("".to_string(), false));
        assert_eq!(parse_key_entry_text(""), ("".to_string(), true));
    }

    #[test]
    fn test_format_key_for_entry() {
        assert_eq!(format_key_for_entry("DXVK_HUD", true), "DXVK_HUD");
        assert_eq!(format_key_for_entry("DXVK_HUD", false), "#DXVK_HUD");
        assert_eq!(format_key_for_entry("#DXVK_HUD", false), "#DXVK_HUD");
        assert_eq!(format_key_for_entry("", false), "#");
    }

    #[test]
    fn test_build_ordered_readonly_rows_and_overrides() {
        let managed_vars = vec![
            ManagedEnvVar {
                key: "MANGOHUD_CONFIG".to_string(),
                value: "fps".to_string(),
                source: "MangoHud (Global)".to_string(),
                category: ManagedCategory::Wrapper,
                from_game_override: false,
            },
            ManagedEnvVar {
                key: "MESA_SHADER_CACHE_MAX_SIZE".to_string(),
                value: "10240M".to_string(),
                source: "Shader cache size (Global)".to_string(),
                category: ManagedCategory::ManagedConfig,
                from_game_override: false,
            },
            ManagedEnvVar {
                key: "ENABLE_GAMESCOPE_WSI".to_string(),
                value: "1".to_string(),
                source: "GameScope (Game override)".to_string(),
                category: ManagedCategory::Wrapper,
                from_game_override: true,
            },
            ManagedEnvVar {
                key: "PROTON_DLSS_UPGRADE".to_string(),
                value: "1".to_string(),
                source: "DLSS overrides (Game override)".to_string(),
                category: ManagedCategory::ManagedConfig,
                from_game_override: true,
            },
        ];
        let global_custom = vec![
            mk_custom("DXVK_HDR", "1", true),
            mk_custom("DISABLED_VAR", "0", false),
            mk_custom("ENABLE_GAMESCOPE_WSI", "0", true),
        ];

        // Game view ordering:
        // 1. Global (wrappers -> managed -> envvar table)
        // 2. Game override (wrappers -> managed -> [game editable table])
        let game_rows = build_ordered_readonly_rows(false, &managed_vars, &global_custom);
        let keys: Vec<&str> = game_rows.iter().map(|r| r.key.as_str()).collect();
        assert_eq!(
            keys,
            vec![
                "MANGOHUD_CONFIG",
                "MESA_SHADER_CACHE_MAX_SIZE",
                "DXVK_HDR",
                "ENABLE_GAMESCOPE_WSI",
                "ENABLE_GAMESCOPE_WSI",
                "PROTON_DLSS_UPGRADE",
            ]
        );

        // Global view ordering: wrappers -> managed configs (no game rows or duplicate global custom rows)
        let global_rows = build_ordered_readonly_rows(true, &managed_vars[..2], &global_custom);
        let g_keys: Vec<&str> = global_rows.iter().map(|r| r.key.as_str()).collect();
        assert_eq!(g_keys, vec!["MANGOHUD_CONFIG", "MESA_SHADER_CACHE_MAX_SIZE"]);

        // Override detection across layers
        let game_custom = vec![
            mk_custom("DXVK_HDR", "0", true),
            mk_custom("PROTON_DLSS_UPGRADE", "0", true),
        ];
        assert!(!is_readonly_row_overridden(
            &game_rows[0],
            &game_custom,
            &global_custom,
            &managed_vars
        )); // MANGOHUD_CONFIG (Global wrapper)
        assert!(is_readonly_row_overridden(
            &game_rows[2],
            &game_custom,
            &global_custom,
            &managed_vars
        )); // DXVK_HDR (Global custom) overridden by game custom
        assert!(is_readonly_row_overridden(
            &game_rows[3],
            &game_custom,
            &global_custom,
            &managed_vars
        )); // ENABLE_GAMESCOPE_WSI (Global custom) overridden by game wrapper
        assert!(!is_readonly_row_overridden(
            &game_rows[4],
            &game_custom,
            &global_custom,
            &managed_vars
        )); // ENABLE_GAMESCOPE_WSI (Game wrapper) NOT overridden by global custom
        assert!(is_readonly_row_overridden(
            &game_rows[5],
            &game_custom,
            &global_custom,
            &managed_vars
        )); // PROTON_DLSS_UPGRADE (Game managed) overridden by game custom

        // Warning detection matches both global custom envvars (e.g. DXVK_HDR / POTATO) and managed configs.
        assert_eq!(
            readonly_row_for_custom_key("DXVK_HDR", true, &game_rows),
            Some(&game_rows[2])
        );
        assert_eq!(
            readonly_row_for_custom_key("PROTON_DLSS_UPGRADE", true, &game_rows),
            Some(&game_rows[5])
        );
        assert_eq!(readonly_row_for_custom_key("DXVK_HDR", false, &game_rows), None);
        assert_eq!(readonly_row_for_custom_key("UNRELATED", true, &game_rows), None);
    }
}
