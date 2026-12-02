use super::ManagerWindow;
use crate::config::{
    CustomWrapper, FeatureState, ManagedFeatures, WrapperToken, is_reserved_wrapper_name, sanitize_wrapper_name,
};
use adw::prelude::*;
use libadwaita as adw;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

pub fn build_managed_groups(mgr: &ManagerWindow, idx: usize) -> Vec<adw::PreferencesGroup> {
    let is_global = mgr.configs.borrow()[idx].id == "global";
    let managed = mgr
        .current_managed
        .borrow()
        .clone()
        .unwrap_or_else(|| ManagedFeatures::extract(&mgr.configs.borrow()[idx].entries, is_global));
    let disk_managed = ManagedFeatures::extract(&mgr.disk_configs.borrow()[idx].entries, is_global);

    // Global managed features reference for games inheriting global settings
    let global_managed = if !is_global {
        let configs = mgr.configs.borrow();
        configs
            .iter()
            .find(|c| c.id == "global")
            .map(|c| ManagedFeatures::extract(&c.entries, true))
    } else {
        None
    };

    let mut groups = Vec::new();

    // 0. Launcher timeout (global only)
    if is_global {
        let timeout_group = adw::PreferencesGroup::builder().build();
        let timeout_row = build_timeout_row(mgr, &managed, &disk_managed);
        timeout_group.add(&timeout_row);
        groups.push(timeout_group);
    }

    // 1. Proton version
    let proton_group = adw::PreferencesGroup::builder().build();
    let proton_row = build_proton_row(mgr, &managed, &disk_managed, global_managed.as_ref(), is_global);
    proton_group.add(&proton_row);
    groups.push(proton_group);

    // 2. Wrappers: built-in & custom wrappers
    let wrappers_group = build_wrappers_group(mgr, &disk_managed, global_managed.as_ref(), is_global);
    groups.push(wrappers_group);

    // 3. Managed configurations: headroom, shader cache size, and DLSS overrides
    let managed_configs_group = adw::PreferencesGroup::builder().title("Managed configs").build();
    let vram_row = build_vram_row(mgr, &managed, &disk_managed, global_managed.as_ref(), is_global);
    managed_configs_group.add(&vram_row);

    let shader_row = build_shader_cache_row(mgr, &managed, &disk_managed, global_managed.as_ref(), is_global);
    managed_configs_group.add(&shader_row);

    if crate::config::supports_dlss() {
        let dlss_row = build_dlss_row(mgr, &managed, &disk_managed, global_managed.as_ref(), is_global);
        managed_configs_group.add(&dlss_row);
    }

    groups.push(managed_configs_group);

    groups
}

fn resolve_displayed_proton_version<'a>(
    managed: &'a ManagedFeatures,
    global_managed: Option<&'a ManagedFeatures>,
    is_global: bool,
) -> &'a str {
    let is_overridden = !is_global && managed.proton_version.is_some();
    if is_global || is_overridden {
        managed
            .proton_version
            .as_deref()
            .or_else(|| global_managed.and_then(|gm| gm.proton_version.as_deref()))
            .unwrap_or("proton-cachyos-slr")
    } else {
        global_managed
            .and_then(|gm| gm.proton_version.as_deref())
            .unwrap_or("proton-cachyos-slr")
    }
}

fn build_proton_dropdown_items(
    available_versions: &[String],
    managed: &ManagedFeatures,
    global_managed: Option<&ManagedFeatures>,
    is_global: bool,
) -> (Vec<String>, u32) {
    if is_global {
        let current_ver = resolve_displayed_proton_version(managed, global_managed, true);
        let idx = available_versions.iter().position(|v| v == current_ver).unwrap_or(0);
        return (available_versions.to_vec(), idx as u32);
    }

    let global_ver = global_managed
        .and_then(|gm| gm.proton_version.as_deref())
        .unwrap_or("proton-cachyos-slr");
    let mut items = Vec::with_capacity(1 + available_versions.len());
    items.push(format!("Global ({})", global_ver));
    items.extend(available_versions.iter().cloned());

    let selected = match managed.proton_version.as_deref() {
        Some(ver) => available_versions
            .iter()
            .position(|v| v == ver)
            .map(|i| i + 1)
            .unwrap_or(0),
        None => 0,
    };
    (items, selected as u32)
}

fn build_proton_row(
    mgr: &ManagerWindow,
    managed: &ManagedFeatures,
    disk_managed: &ManagedFeatures,
    global_managed: Option<&ManagedFeatures>,
    is_global: bool,
) -> adw::ActionRow {
    let mut available_versions = crate::config::discover_proton_versions();
    if let Some(ref current_pv) = managed.proton_version {
        if !available_versions.contains(current_pv) {
            available_versions.push(current_pv.clone());
        }
    }
    if let Some(ref gm) = global_managed {
        if let Some(ref g_pv) = gm.proton_version {
            if !available_versions.contains(g_pv) {
                available_versions.push(g_pv.clone());
            }
        }
    }

    let (dropdown_items, selected_ver_idx) =
        build_proton_dropdown_items(&available_versions, managed, global_managed, is_global);
    let string_list = gtk4::StringList::new(&dropdown_items.iter().map(|s| s.as_str()).collect::<Vec<_>>());

    let row = adw::ActionRow::builder()
        .title("Proton version")
        .subtitle("Applies when running as Steam compatibility tool")
        .build();

    if managed.proton_version != disk_managed.proton_version {
        row.add_css_class("modified-row");
    }

    let dropdown = gtk4::DropDown::builder()
        .model(&string_list)
        .selected(selected_ver_idx)
        .valign(gtk4::Align::Center)
        .build();

    row.add_suffix(&dropdown);

    {
        let mgr_combo = mgr.clone();
        let versions = available_versions;
        let row_clone = row.clone();
        let disk_pv = disk_managed.proton_version.clone();
        dropdown.connect_selected_notify(move |combo| {
            let sel = combo.selected() as usize;
            let new_pv = if is_global {
                versions.get(sel).cloned()
            } else if sel == 0 {
                None
            } else {
                versions.get(sel - 1).cloned()
            };
            if let Some(mf) = mgr_combo.current_managed.borrow_mut().as_mut() {
                mf.proton_version = new_pv;
            }
            let cur_pv = mgr_combo
                .current_managed
                .borrow()
                .as_ref()
                .and_then(|mf| mf.proton_version.clone());
            if cur_pv != disk_pv {
                row_clone.add_css_class("modified-row");
            } else {
                row_clone.remove_css_class("modified-row");
            }
            mgr_combo.update_dirty_state();
        });
    }

    row
}

fn non_activatable_row() -> adw::PreferencesRow {
    adw::PreferencesRow::builder()
        .activatable(false)
        .selectable(false)
        .focusable(false)
        .build()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BuiltinWrapper {
    GameMode,
    MangoHud,
    GameScope,
    DisableSmt,
}

impl BuiltinWrapper {
    const ALL: [BuiltinWrapper; 4] = [
        BuiltinWrapper::GameMode,
        BuiltinWrapper::MangoHud,
        BuiltinWrapper::GameScope,
        BuiltinWrapper::DisableSmt,
    ];

    fn title(self) -> &'static str {
        match self {
            BuiltinWrapper::GameMode => "GameMode",
            BuiltinWrapper::MangoHud => "MangoHud",
            BuiltinWrapper::GameScope => "GameScope",
            BuiltinWrapper::DisableSmt => "Disable SMT",
        }
    }

    fn get_state(self, mf: &ManagedFeatures) -> &FeatureState {
        match self {
            BuiltinWrapper::GameMode => &mf.gamemode,
            BuiltinWrapper::MangoHud => &mf.mangohud,
            BuiltinWrapper::GameScope => &mf.gamescope,
            BuiltinWrapper::DisableSmt => &mf.disable_smt,
        }
    }

    fn set_state(self, mf: &mut ManagedFeatures, state: FeatureState) {
        match self {
            BuiltinWrapper::GameMode => mf.gamemode = state,
            BuiltinWrapper::MangoHud => mf.mangohud = state,
            BuiltinWrapper::GameScope => mf.gamescope = state,
            BuiltinWrapper::DisableSmt => mf.disable_smt = state,
        }
    }

    fn to_token(self) -> WrapperToken {
        match self {
            BuiltinWrapper::GameMode => WrapperToken::GameMode,
            BuiltinWrapper::MangoHud => WrapperToken::MangoHud,
            BuiltinWrapper::GameScope => WrapperToken::GameScope,
            BuiltinWrapper::DisableSmt => WrapperToken::DisableSmt,
        }
    }

    fn from_token(token: &WrapperToken) -> Option<Self> {
        match token {
            WrapperToken::GameMode => Some(BuiltinWrapper::GameMode),
            WrapperToken::MangoHud => Some(BuiltinWrapper::MangoHud),
            WrapperToken::GameScope => Some(BuiltinWrapper::GameScope),
            WrapperToken::DisableSmt => Some(BuiltinWrapper::DisableSmt),
            WrapperToken::Custom(_) => None,
        }
    }

    fn availability(self) -> (bool, Option<String>, &'static str) {
        match self {
            BuiltinWrapper::GameMode => {
                let avail = crate::config::is_command_available("gamemoderun");
                (avail, (!avail).then(|| "(not installed)".to_string()), "not installed")
            }
            BuiltinWrapper::MangoHud => {
                let avail = crate::config::is_command_available("mangohud");
                (avail, (!avail).then(|| "(not installed)".to_string()), "not installed")
            }
            BuiltinWrapper::GameScope => {
                let avail = crate::config::is_command_available("gamescope");
                (avail, (!avail).then(|| "(not installed)".to_string()), "not installed")
            }
            BuiltinWrapper::DisableSmt => {
                let has_taskset = crate::config::is_command_available("taskset");
                let has_smt = crate::config::is_smt_supported_and_active();
                let avail = has_taskset && has_smt;
                let sub = if !has_taskset {
                    "(not installed)".to_string()
                } else if has_smt {
                    let phys_count = crate::config::get_physical_cpu_count();
                    format!(
                        "Run game exclusively on physical CPU cores ({} cores, {} threads)",
                        phys_count, phys_count
                    )
                } else {
                    "SMT is not active on system".to_string()
                };
                let unavail_reason = if !has_taskset {
                    "not installed"
                } else {
                    "SMT not active"
                };
                (avail, Some(sub), unavail_reason)
            }
        }
    }

    fn extra_meta(self) -> Option<(&'static str, String, Option<String>)> {
        match self {
            BuiltinWrapper::GameMode => Some(("Arguments", String::new(), None)),
            BuiltinWrapper::MangoHud => Some(("Config", String::new(), None)),
            BuiltinWrapper::GameScope => {
                let defaults = crate::config::compute_default_gamescope_args();
                Some(("Arguments", defaults.clone(), Some(defaults)))
            }
            BuiltinWrapper::DisableSmt => None,
        }
    }

    fn command_note(self, extra_args: &str) -> String {
        let trimmed = extra_args.trim();
        match self {
            BuiltinWrapper::GameMode => {
                if trimmed.contains("%command%") {
                    trimmed.to_string()
                } else if !trimmed.is_empty() {
                    format!("gamemoderun {} %command%", trimmed)
                } else {
                    "gamemoderun %command%".to_string()
                }
            }
            BuiltinWrapper::MangoHud => {
                if trimmed.is_empty() {
                    "mangohud %command%".to_string()
                } else if trimmed.contains(' ') {
                    format!("MANGOHUD_CONFIG=\"{}\" mangohud %command%", trimmed)
                } else {
                    format!("MANGOHUD_CONFIG={} mangohud %command%", trimmed)
                }
            }
            BuiltinWrapper::GameScope => {
                if trimmed.contains("%command%") {
                    trimmed.to_string()
                } else {
                    let args = if trimmed.is_empty() {
                        crate::config::compute_default_gamescope_args()
                    } else {
                        trimmed.to_string()
                    };
                    format!("gamescope {} -- %command%", args)
                }
            }
            BuiltinWrapper::DisableSmt => {
                let cores = crate::config::get_physical_cpu_cores_arg();
                if cores.is_empty() {
                    "taskset %command%".to_string()
                } else {
                    format!("taskset -c {} %command%", cores)
                }
            }
        }
    }

    fn subtitle_note(self, extra_args: &str) -> String {
        let (is_avail, avail_sub, unavail_reason) = self.availability();
        let cmd = self.command_note(extra_args);
        if is_avail {
            cmd
        } else if matches!(self, BuiltinWrapper::DisableSmt) && unavail_reason != "not installed" {
            avail_sub.unwrap_or(cmd)
        } else {
            format!("{} (not installed)", cmd)
        }
    }
}

fn remaining_builtin_wrappers(
    managed: &ManagedFeatures,
    global_managed: Option<&ManagedFeatures>,
    is_global: bool,
) -> Vec<BuiltinWrapper> {
    BuiltinWrapper::ALL
        .iter()
        .copied()
        .filter(|w| {
            let in_global = !is_global && global_managed.is_some_and(|gm| w.get_state(gm).is_enabled());
            let game_active = w.get_state(managed).is_enabled();
            !in_global && !game_active
        })
        .collect()
}

fn build_remove_wrapper_button() -> gtk4::Button {
    gtk4::Button::builder()
        .icon_name("user-trash-symbolic")
        .tooltip_text("Remove wrapper")
        .css_classes(["flat", "circular"])
        .valign(gtk4::Align::Center)
        .build()
}

fn build_disabled_drag_handle() -> gtk4::Image {
    gtk4::Image::builder()
        .icon_name("list-drag-handle-symbolic")
        .css_classes(["drag-handle"])
        .valign(gtk4::Align::Center)
        .sensitive(false)
        .build()
}

fn build_drag_handle_and_wire_dnd(
    row: &gtk4::Widget,
    token: WrapperToken,
    mgr: ManagerWindow,
    global_managed: Option<ManagedFeatures>,
    is_global: bool,
    on_rebuild: RebuildWrappersFn,
) -> gtk4::Image {
    let handle = gtk4::Image::builder()
        .icon_name("list-drag-handle-symbolic")
        .css_classes(["drag-handle"])
        .valign(gtk4::Align::Center)
        .tooltip_text("Drag to reorder")
        .build();
    handle.set_cursor_from_name(Some("grab"));

    let drag_src = gtk4::DragSource::builder().actions(gtk4::gdk::DragAction::MOVE).build();
    {
        let token_str = token.as_str();
        drag_src.connect_prepare(move |_, _, _| Some(gtk4::gdk::ContentProvider::for_value(&token_str.to_value())));
    }
    {
        let row_ref = row.clone();
        drag_src.connect_drag_begin(move |src, _| {
            let paintable = gtk4::WidgetPaintable::new(Some(&row_ref));
            src.set_icon(Some(&paintable), 0, 0);
        });
    }
    handle.add_controller(drag_src);

    let drop_target = gtk4::DropTarget::new(String::static_type(), gtk4::gdk::DragAction::MOVE);
    {
        let row_ref = row.clone();
        drop_target.connect_enter(move |_, _, _| {
            row_ref.add_css_class("drag-hover");
            gtk4::gdk::DragAction::MOVE
        });
    }
    {
        let row_ref = row.clone();
        drop_target.connect_leave(move |_| {
            row_ref.remove_css_class("drag-hover");
        });
    }
    {
        let row_ref = row.clone();
        let target_tok = token;
        drop_target.connect_drop(move |_, value, _, _| {
            row_ref.remove_css_class("drag-hover");
            let Ok(src_str) = value.get::<String>() else {
                return false;
            };
            let Some(src_tok) = WrapperToken::parse(&src_str) else {
                return false;
            };
            if src_tok == target_tok {
                return false;
            }
            if let Some(mf) = mgr.current_managed.borrow_mut().as_mut() {
                if is_global {
                    mf.move_wrapper(&src_tok, &target_tok);
                } else {
                    let mut desired = crate::config::resolve_effective_wrapper_order(global_managed.as_ref(), Some(mf));
                    if let (Some(from_idx), Some(to_idx)) = (
                        desired.iter().position(|t| t == &src_tok),
                        desired.iter().position(|t| t == &target_tok),
                    ) {
                        let item = desired.remove(from_idx);
                        desired.insert(to_idx, item);
                        mf.apply_reordered_game_wrappers(global_managed.as_ref(), &desired);
                    }
                }
            }
            on_rebuild();
            mgr.update_dirty_state();
            true
        });
    }
    row.add_controller(drop_target);

    handle
}

fn build_config_gear_button(
    extra_title: &str,
    extra_placeholder: &str,
    inject_defaults: Option<&str>,
    initial_text: &str,
    sensitive: bool,
    has_reset_global: bool,
) -> (gtk4::Button, gtk4::Entry, Option<gtk4::Button>) {
    let vbox = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(6)
        .margin_top(10)
        .margin_bottom(10)
        .margin_start(10)
        .margin_end(10)
        .width_request(320)
        .build();

    let header_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(6)
        .build();

    let title_label = gtk4::Label::builder()
        .label(extra_title)
        .halign(gtk4::Align::Start)
        .hexpand(true)
        .css_classes(["dim-label"])
        .build();

    header_box.append(&title_label);

    let entry = gtk4::Entry::builder()
        .text(initial_text)
        .placeholder_text(extra_placeholder)
        .hexpand(true)
        .css_classes(["monospace"])
        .build();

    let reset_btn = if has_reset_global {
        let btn = gtk4::Button::builder()
            .label("Reset to global")
            .tooltip_text("Restore inherited global configuration")
            .valign(gtk4::Align::Center)
            .halign(gtk4::Align::End)
            .css_classes(["flat", "caption"])
            .build();
        header_box.append(&btn);
        Some(btn)
    } else {
        None
    };

    if let Some(def_args) = inject_defaults {
        let def_str = def_args.to_string();
        let entry_clone = entry.clone();
        let btn = gtk4::Button::builder()
            .label("Insert defaults")
            .tooltip_text("Insert default configuration into input")
            .valign(gtk4::Align::Center)
            .halign(gtk4::Align::End)
            .css_classes(["flat", "caption"])
            .build();

        btn.connect_clicked(move |_| {
            entry_clone.set_text(&def_str);
            entry_clone.grab_focus();
        });

        header_box.append(&btn);
    }

    vbox.append(&header_box);
    vbox.append(&entry);

    let popover = gtk4::Popover::builder().child(&vbox).build();

    let gear_btn = gtk4::Button::builder()
        .icon_name("emblem-system-symbolic")
        .tooltip_text("Configure wrapper")
        .css_classes(["flat", "circular"])
        .valign(gtk4::Align::Center)
        .sensitive(sensitive)
        .build();

    popover.set_parent(&gear_btn);
    {
        let pop = popover.clone();
        let e = entry.clone();
        gear_btn.connect_clicked(move |_| {
            pop.popup();
            e.grab_focus();
        });
    }
    {
        let pop = popover.clone();
        entry.connect_activate(move |_| {
            pop.popdown();
        });
    }
    {
        let pop = popover;
        gear_btn.connect_destroy(move |_| {
            pop.unparent();
        });
    }

    (gear_btn, entry, reset_btn)
}

#[allow(clippy::too_many_arguments)]
fn build_removable_builtin_wrapper_row(
    wrapper: BuiltinWrapper,
    initial_state: &FeatureState,
    disk_state: &FeatureState,
    position_modified: bool,
    mgr: ManagerWindow,
    global_managed: Option<ManagedFeatures>,
    is_global: bool,
    on_rebuild: RebuildWrappersFn,
) -> gtk4::Widget {
    let (is_available, _, _) = wrapper.availability();
    let row = adw::ActionRow::builder()
        .title(wrapper.title())
        .subtitle(wrapper.subtitle_note(initial_state.extra_args()))
        .use_markup(false)
        .build();

    if initial_state != disk_state || position_modified {
        row.add_css_class("modified-row");
    }

    let drag_handle = build_drag_handle_and_wire_dnd(
        row.upcast_ref(),
        wrapper.to_token(),
        mgr.clone(),
        global_managed,
        is_global,
        on_rebuild.clone(),
    );
    row.add_prefix(&drag_handle);

    if let Some((extra_title, extra_placeholder, inject_defaults)) = wrapper.extra_meta() {
        let (gear_btn, entry, _) = build_config_gear_button(
            extra_title,
            &extra_placeholder,
            inject_defaults.as_deref(),
            initial_state.extra_args(),
            is_available,
            false,
        );
        row.add_suffix(&gear_btn);

        let row_clone = row.clone();
        let disk_state = disk_state.clone();
        let mgr_entry = mgr.clone();
        entry.connect_changed(move |e| {
            let text = e.text().to_string();
            row_clone.set_subtitle(&wrapper.subtitle_note(&text));
            let new_state = FeatureState::Enabled(text);
            if new_state != disk_state || position_modified {
                row_clone.add_css_class("modified-row");
            } else {
                row_clone.remove_css_class("modified-row");
            }
            if let Some(mf) = mgr_entry.current_managed.borrow_mut().as_mut() {
                wrapper.set_state(mf, new_state);
            }
            mgr_entry.update_dirty_state();
        });
    }

    let remove_btn = build_remove_wrapper_button();
    {
        let mgr = mgr;
        let on_rebuild = on_rebuild;
        let removed_state = if is_global {
            FeatureState::Disabled
        } else {
            FeatureState::Inherit
        };
        remove_btn.connect_clicked(move |_| {
            if let Some(mf) = mgr.current_managed.borrow_mut().as_mut() {
                wrapper.set_state(mf, removed_state.clone());
                let tok = wrapper.to_token();
                mf.wrapper_order.retain(|t| t != &tok);
                mf.added_wrappers.retain(|t| t != &tok);
                mf.repositioned_wrappers.retain(|t| t != &tok);
            }
            on_rebuild();
            mgr.update_dirty_state();
        });
    }
    row.add_suffix(&remove_btn);

    row.upcast()
}

#[allow(clippy::too_many_arguments)]
fn build_inherited_builtin_wrapper_row(
    wrapper: BuiltinWrapper,
    initial_state: &FeatureState,
    disk_state: &FeatureState,
    global_state: &FeatureState,
    position_modified: bool,
    mgr: ManagerWindow,
    global_managed: Option<ManagedFeatures>,
    on_rebuild: RebuildWrappersFn,
) -> gtk4::Widget {
    let (is_available, _, _) = wrapper.availability();
    let is_active = !matches!(initial_state, FeatureState::Disabled);
    let is_overridden = initial_state.is_enabled();

    let effective_args = match initial_state {
        FeatureState::Enabled(args) => args.as_str(),
        _ => global_state.extra_args(),
    };
    let effective_subtitle = wrapper.subtitle_note(effective_args);

    let row = adw::ActionRow::builder()
        .title(wrapper.title())
        .subtitle(effective_subtitle)
        .use_markup(false)
        .build();
    if initial_state != disk_state || position_modified {
        row.add_css_class("modified-row");
    }
    if !is_active {
        row.add_css_class("disabled-wrapper-row");
    }

    if is_active {
        let drag_handle = build_drag_handle_and_wire_dnd(
            row.upcast_ref(),
            wrapper.to_token(),
            mgr.clone(),
            global_managed,
            false,
            on_rebuild.clone(),
        );
        row.add_prefix(&drag_handle);
    } else {
        row.add_prefix(&build_disabled_drag_handle());
    }

    if let Some((extra_title, extra_placeholder, inject_defaults)) = wrapper.extra_meta() {
        let (gear_btn, entry, reset_opt) = build_config_gear_button(
            extra_title,
            &extra_placeholder,
            inject_defaults.as_deref(),
            effective_args,
            is_available && is_active,
            true,
        );
        row.add_suffix(&gear_btn);

        let suppress_change = Rc::new(Cell::new(false));
        if let Some(ref reset_btn) = reset_opt {
            reset_btn.set_sensitive(is_overridden);
            let reset_btn_c = reset_btn.clone();
            let entry_c = entry.clone();
            let row_c = row.clone();
            let disk_state_c = disk_state.clone();
            let mgr_c = mgr.clone();
            let global_args = global_state.extra_args().to_string();
            let suppress_c = suppress_change.clone();
            reset_btn.connect_clicked(move |_| {
                suppress_c.set(true);
                entry_c.set_text(&global_args);
                suppress_c.set(false);
                row_c.set_subtitle(&wrapper.subtitle_note(&global_args));
                reset_btn_c.set_sensitive(false);
                if FeatureState::Inherit != disk_state_c || position_modified {
                    row_c.add_css_class("modified-row");
                } else {
                    row_c.remove_css_class("modified-row");
                }
                if let Some(mf) = mgr_c.current_managed.borrow_mut().as_mut() {
                    wrapper.set_state(mf, FeatureState::Inherit);
                }
                mgr_c.update_dirty_state();
            });
        }

        let row_clone = row.clone();
        let disk_state = disk_state.clone();
        let mgr_entry = mgr.clone();
        let reset_for_change = reset_opt;
        entry.connect_changed(move |e| {
            if suppress_change.get() {
                return;
            }
            let text = e.text().to_string();
            row_clone.set_subtitle(&wrapper.subtitle_note(&text));
            let new_state = FeatureState::Enabled(text);
            if let Some(ref rb) = reset_for_change {
                rb.set_sensitive(true);
            }
            if new_state != disk_state || position_modified {
                row_clone.add_css_class("modified-row");
            } else {
                row_clone.remove_css_class("modified-row");
            }
            if let Some(mf) = mgr_entry.current_managed.borrow_mut().as_mut() {
                wrapper.set_state(mf, new_state);
            }
            mgr_entry.update_dirty_state();
        });
    }

    let check_tooltip = if !is_available {
        "Wrapper is not available on this system"
    } else if is_active {
        "Disable inherited wrapper"
    } else {
        "Enable inherited wrapper"
    };

    let check = gtk4::CheckButton::builder()
        .active(is_active)
        .halign(gtk4::Align::Center)
        .valign(gtk4::Align::Center)
        .sensitive(is_available)
        .build();

    let check_box = gtk4::Box::builder()
        .valign(gtk4::Align::Center)
        .halign(gtk4::Align::Center)
        .width_request(34)
        .tooltip_text(check_tooltip)
        .build();
    check_box.append(&check);
    row.add_suffix(&check_box);

    check.connect_toggled(move |btn| {
        if !is_available {
            return;
        }
        let enabling = btn.is_active();
        if let Some(mf) = mgr.current_managed.borrow_mut().as_mut() {
            let tok = wrapper.to_token();
            if enabling {
                wrapper.set_state(mf, FeatureState::Inherit);
            } else {
                wrapper.set_state(mf, FeatureState::Disabled);
                mf.wrapper_order.retain(|t| t != &tok);
                mf.repositioned_wrappers.retain(|t| t != &tok);
                mf.added_wrappers.retain(|t| t != &tok);
            }
        }
        on_rebuild();
        mgr.update_dirty_state();
    });

    row.upcast()
}

#[allow(clippy::too_many_arguments)]
fn build_inherited_custom_wrapper_row(
    global_cw: &CustomWrapper,
    game_override: Option<&CustomWrapper>,
    is_disabled: bool,
    disk_override_template: Option<&str>,
    disk_disabled: bool,
    position_modified: bool,
    mgr: ManagerWindow,
    global_managed: Option<ManagedFeatures>,
    on_rebuild: RebuildWrappersFn,
) -> gtk4::Widget {
    let is_active = !is_disabled;
    let is_overridden = game_override.is_some();
    let effective_template = game_override
        .map(|cw| cw.template.as_str())
        .unwrap_or(global_cw.template.as_str());
    let cur_override_template = game_override.map(|cw| cw.template.as_str());

    let row = adw::ActionRow::builder()
        .title(&global_cw.name)
        .subtitle(effective_template)
        .use_markup(false)
        .build();

    if is_active {
        let drag_handle = build_drag_handle_and_wire_dnd(
            row.upcast_ref(),
            WrapperToken::Custom(global_cw.name.clone()),
            mgr.clone(),
            global_managed,
            false,
            on_rebuild.clone(),
        );
        row.add_prefix(&drag_handle);
    } else {
        row.add_prefix(&build_disabled_drag_handle());
    }

    if is_disabled != disk_disabled || cur_override_template != disk_override_template || position_modified {
        row.add_css_class("modified-row");
    }
    if !is_active {
        row.add_css_class("disabled-wrapper-row");
    }

    let (gear_btn, entry, reset_opt) = build_config_gear_button(
        "Command",
        "e.g. foobar %command%",
        None,
        effective_template,
        is_active,
        true,
    );
    row.add_suffix(&gear_btn);

    let suppress_change = Rc::new(Cell::new(false));
    if let Some(ref reset_btn) = reset_opt {
        reset_btn.set_sensitive(is_overridden);
        let reset_btn_c = reset_btn.clone();
        let entry_c = entry.clone();
        let row_c = row.clone();
        let wrapper_name = global_cw.name.clone();
        let global_tpl = global_cw.template.clone();
        let disk_ovr = disk_override_template.map(str::to_string);
        let mgr_c = mgr.clone();
        let suppress_c = suppress_change.clone();
        reset_btn.connect_clicked(move |_| {
            suppress_c.set(true);
            entry_c.set_text(&global_tpl);
            suppress_c.set(false);
            row_c.set_subtitle(&global_tpl);
            reset_btn_c.set_sensitive(false);
            if is_disabled != disk_disabled || disk_ovr.is_some() || position_modified {
                row_c.add_css_class("modified-row");
            } else {
                row_c.remove_css_class("modified-row");
            }
            if let Some(mf) = mgr_c.current_managed.borrow_mut().as_mut() {
                mf.custom_wrappers
                    .retain(|w| !w.name.eq_ignore_ascii_case(&wrapper_name));
            }
            mgr_c.update_dirty_state();
        });
    }

    {
        let row_clone = row.clone();
        let wrapper_name = global_cw.name.clone();
        let disk_ovr = disk_override_template.map(str::to_string);
        let mgr_entry = mgr.clone();
        let reset_for_change = reset_opt;
        entry.connect_changed(move |e| {
            if suppress_change.get() {
                return;
            }
            let text = e.text().to_string();
            row_clone.set_subtitle(&text);
            if let Some(ref rb) = reset_for_change {
                rb.set_sensitive(true);
            }
            if let Some(mf) = mgr_entry.current_managed.borrow_mut().as_mut() {
                mf.set_inherited_custom_wrapper_override(&wrapper_name, &text);
            }
            if is_disabled != disk_disabled || disk_ovr.as_deref() != Some(text.as_str()) || position_modified {
                row_clone.add_css_class("modified-row");
            } else {
                row_clone.remove_css_class("modified-row");
            }
            mgr_entry.update_dirty_state();
        });
    }

    let check_tooltip = if is_active {
        "Disable inherited wrapper"
    } else {
        "Enable inherited wrapper"
    };

    let check = gtk4::CheckButton::builder()
        .active(is_active)
        .halign(gtk4::Align::Center)
        .valign(gtk4::Align::Center)
        .build();

    let check_box = gtk4::Box::builder()
        .valign(gtk4::Align::Center)
        .halign(gtk4::Align::Center)
        .width_request(34)
        .tooltip_text(check_tooltip)
        .build();
    check_box.append(&check);
    row.add_suffix(&check_box);

    let wrapper_name = global_cw.name.clone();
    check.connect_toggled(move |btn| {
        let now_disabled = !btn.is_active();
        if let Some(mf) = mgr.current_managed.borrow_mut().as_mut() {
            mf.disabled_custom_wrappers
                .retain(|w| !w.eq_ignore_ascii_case(&wrapper_name));
            if now_disabled {
                mf.disabled_custom_wrappers.push(wrapper_name.clone());
                mf.custom_wrappers
                    .retain(|w| !w.name.eq_ignore_ascii_case(&wrapper_name));
                let tok = WrapperToken::Custom(wrapper_name.clone());
                mf.wrapper_order.retain(|t| t != &tok);
                mf.repositioned_wrappers.retain(|t| t != &tok);
                mf.added_wrappers.retain(|t| t != &tok);
            }
        }
        on_rebuild();
        mgr.update_dirty_state();
    });

    row.upcast()
}

fn build_custom_wrapper_row(
    cw: &CustomWrapper,
    disk_wrappers: &[CustomWrapper],
    position_modified: bool,
    mgr: ManagerWindow,
    global_managed: Option<ManagedFeatures>,
    is_global: bool,
    on_rebuild: RebuildWrappersFn,
) -> gtk4::Widget {
    let row = adw::ActionRow::builder()
        .title(&cw.name)
        .subtitle(&cw.template)
        .use_markup(false)
        .build();

    let disk_match = disk_wrappers
        .iter()
        .find(|d| d.name.eq_ignore_ascii_case(&cw.name))
        .map(|d| d.template.as_str())
        == Some(cw.template.as_str());
    if !disk_match || position_modified {
        row.add_css_class("modified-row");
    }

    let drag_handle = build_drag_handle_and_wire_dnd(
        row.upcast_ref(),
        WrapperToken::Custom(cw.name.clone()),
        mgr.clone(),
        global_managed,
        is_global,
        on_rebuild.clone(),
    );
    row.add_prefix(&drag_handle);

    let (gear_btn, entry, _) =
        build_config_gear_button("Command", "e.g. foobar %command%", None, &cw.template, true, false);
    row.add_suffix(&gear_btn);

    {
        let row_clone = row.clone();
        let wrapper_name = cw.name.clone();
        let disk_wrappers = disk_wrappers.to_vec();
        let mgr_entry = mgr.clone();
        entry.connect_changed(move |e| {
            let text = e.text().to_string();
            row_clone.set_subtitle(&text);
            if let Some(mf) = mgr_entry.current_managed.borrow_mut().as_mut() {
                if let Some(slot) = mf
                    .custom_wrappers
                    .iter_mut()
                    .find(|w| w.name.eq_ignore_ascii_case(&wrapper_name))
                {
                    slot.template = text.clone();
                }
            }
            let matches_disk = disk_wrappers
                .iter()
                .find(|d| d.name.eq_ignore_ascii_case(&wrapper_name))
                .map(|d| d.template.as_str())
                == Some(text.as_str());
            if matches_disk && !position_modified {
                row_clone.remove_css_class("modified-row");
            } else {
                row_clone.add_css_class("modified-row");
            }
            mgr_entry.update_dirty_state();
        });
    }

    let remove_btn = build_remove_wrapper_button();
    {
        let wrapper_name = cw.name.clone();
        let mgr = mgr;
        let on_rebuild = on_rebuild;
        remove_btn.connect_clicked(move |_| {
            if let Some(mf) = mgr.current_managed.borrow_mut().as_mut() {
                mf.remove_custom_wrapper(&wrapper_name);
            }
            on_rebuild();
            mgr.update_dirty_state();
        });
    }
    row.add_suffix(&remove_btn);

    row.upcast()
}

fn open_add_custom_wrapper_dialog(
    mgr: ManagerWindow,
    global_managed: Option<ManagedFeatures>,
    is_global: bool,
    on_rebuild: RebuildWrappersFn,
) {
    let dialog = adw::Dialog::builder()
        .title("Add custom wrapper")
        .content_width(400)
        .follows_content_size(true)
        .can_close(true)
        .build();

    let content = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(12)
        .margin_top(16)
        .margin_bottom(16)
        .margin_start(18)
        .margin_end(18)
        .build();

    let heading = gtk4::Label::builder()
        .label("Add custom wrapper")
        .css_classes(["title-3"])
        .halign(gtk4::Align::Start)
        .build();
    content.append(&heading);

    let name_label = gtk4::Label::builder()
        .label("Name")
        .css_classes(["heading"])
        .halign(gtk4::Align::Start)
        .build();
    let name_entry = gtk4::Entry::builder()
        .placeholder_text("e.g. foobar")
        .hexpand(true)
        .build();
    let error_label = gtk4::Label::builder()
        .css_classes(["caption", "error"])
        .halign(gtk4::Align::Start)
        .wrap(true)
        .visible(false)
        .build();

    let cmd_label = gtk4::Label::builder()
        .label("Command")
        .css_classes(["heading"])
        .halign(gtk4::Align::Start)
        .margin_top(4)
        .build();
    let cmd_entry = gtk4::Entry::builder()
        .placeholder_text("e.g. foobar %command%")
        .tooltip_text("Steam launch-style wrapper (%command% is replaced by the game command)")
        .css_classes(["monospace"])
        .hexpand(true)
        .build();

    let actions_row = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(8)
        .halign(gtk4::Align::End)
        .margin_top(8)
        .build();
    let cancel_btn = gtk4::Button::builder().label("Cancel").build();
    let add_btn = gtk4::Button::builder()
        .label("Add")
        .css_classes(["suggested-action"])
        .sensitive(false)
        .build();
    actions_row.append(&cancel_btn);
    actions_row.append(&add_btn);

    content.append(&name_label);
    content.append(&name_entry);
    content.append(&error_label);
    content.append(&cmd_label);
    content.append(&cmd_entry);
    content.append(&actions_row);
    dialog.set_child(Some(&content));
    dialog.set_default_widget(Some(&add_btn));
    dialog.set_focus(Some(&name_entry));

    let validate = {
        let mgr = mgr.clone();
        let global_managed = global_managed;
        let name_entry = name_entry.clone();
        let cmd_entry = cmd_entry.clone();
        let error_label = error_label;
        let add_btn = add_btn.clone();
        move || {
            let raw_name = name_entry.text().to_string();
            let norm = sanitize_wrapper_name(&raw_name);
            let cmd_non_empty = !cmd_entry.text().trim().is_empty();

            let err: Option<String> = if raw_name.trim().is_empty() {
                None
            } else if norm.is_empty() {
                Some("Name must contain letters or digits".to_string())
            } else if is_reserved_wrapper_name(&norm) {
                Some(format!("'{}' is a built-in wrapper name", norm))
            } else if mgr
                .current_managed
                .borrow()
                .as_ref()
                .is_some_and(|mf| mf.custom_wrappers.iter().any(|w| w.name.eq_ignore_ascii_case(&norm)))
            {
                Some(format!("Wrapper '{}' is already in this list", norm))
            } else if !is_global
                && global_managed.as_ref().is_some_and(|gm| {
                    gm.custom_wrappers
                        .iter()
                        .any(|w| w.name.eq_ignore_ascii_case(&norm) && !w.template.trim().is_empty())
                })
            {
                Some(format!(
                    "'{}' is inherited from global — customize it in the list",
                    norm
                ))
            } else {
                None
            };

            if let Some(msg) = &err {
                error_label.set_label(msg);
                error_label.set_visible(true);
            } else {
                error_label.set_visible(false);
            }

            add_btn.set_sensitive(err.is_none() && !norm.is_empty() && cmd_non_empty);
        }
    };

    {
        let validate = validate.clone();
        name_entry.connect_changed(move |_| validate());
    }
    {
        let validate = validate;
        cmd_entry.connect_changed(move |_| validate());
    }

    {
        let dialog = dialog.clone();
        cancel_btn.connect_clicked(move |_| {
            dialog.close();
        });
    }

    {
        let dialog = dialog.clone();
        let mgr_add = mgr.clone();
        let name_entry_c = name_entry.clone();
        let cmd_entry_c = cmd_entry.clone();
        add_btn.connect_clicked(move |_| {
            let norm = sanitize_wrapper_name(&name_entry_c.text());
            let cmd = cmd_entry_c.text().trim().to_string();
            if norm.is_empty() || cmd.is_empty() {
                return;
            }
            if let Some(mf) = mgr_add.current_managed.borrow_mut().as_mut() {
                mf.add_custom_wrapper(&norm, &cmd);
                mf.disabled_custom_wrappers.retain(|d| !d.eq_ignore_ascii_case(&norm));
            }
            on_rebuild();
            mgr_add.update_dirty_state();
            dialog.close();
        });
    }

    {
        let add_btn = add_btn.clone();
        let cmd_entry = cmd_entry.clone();
        name_entry.connect_activate(move |_| {
            if add_btn.is_sensitive() {
                add_btn.emit_clicked();
            } else {
                cmd_entry.grab_focus();
            }
        });
    }
    cmd_entry.connect_activate(move |_| {
        if add_btn.is_sensitive() {
            add_btn.emit_clicked();
        }
    });

    dialog.present(Some(&mgr.window));
}

fn build_add_wrapper_row(
    remaining: &[BuiltinWrapper],
    mgr: ManagerWindow,
    global_managed: Option<ManagedFeatures>,
    is_global: bool,
    on_rebuild: RebuildWrappersFn,
) -> gtk4::Widget {
    let row = non_activatable_row();

    let popover_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(2)
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(6)
        .margin_end(6)
        .build();

    let popover = gtk4::Popover::builder().child(&popover_box).build();

    for &wrapper in remaining {
        let (is_avail, _, unavail_reason) = wrapper.availability();
        let label_text = if is_avail {
            wrapper.title().to_string()
        } else {
            format!("{} ({})", wrapper.title(), unavail_reason)
        };
        let item_label = gtk4::Label::builder()
            .label(&label_text)
            .halign(gtk4::Align::Start)
            .build();
        let btn = gtk4::Button::builder()
            .child(&item_label)
            .css_classes(["flat"])
            .sensitive(is_avail)
            .build();

        let pop = popover.clone();
        let mgr = mgr.clone();
        let on_rebuild = on_rebuild.clone();
        btn.connect_clicked(move |_| {
            pop.popdown();
            if let Some(mf) = mgr.current_managed.borrow_mut().as_mut() {
                wrapper.set_state(mf, FeatureState::Enabled(String::new()));
                let tok = wrapper.to_token();
                if is_global {
                    if !mf.wrapper_order.is_empty() && !mf.wrapper_order.contains(&tok) {
                        mf.wrapper_order.push(tok);
                    }
                } else {
                    if !mf.added_wrappers.contains(&tok) {
                        mf.added_wrappers.push(tok.clone());
                    }
                    if !mf.wrapper_order.contains(&tok) {
                        mf.wrapper_order.push(tok);
                    }
                }
            }
            on_rebuild();
            mgr.update_dirty_state();
        });
        popover_box.append(&btn);
    }

    if !remaining.is_empty() {
        popover_box.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));
    }

    let custom_label = gtk4::Label::builder()
        .label("Custom wrapper")
        .halign(gtk4::Align::Start)
        .build();
    let custom_btn = gtk4::Button::builder()
        .child(&custom_label)
        .css_classes(["flat"])
        .build();
    {
        let pop = popover.clone();
        let mgr = mgr;
        let global_managed = global_managed;
        let on_rebuild = on_rebuild;
        custom_btn.connect_clicked(move |_| {
            pop.popdown();
            open_add_custom_wrapper_dialog(mgr.clone(), global_managed.clone(), is_global, on_rebuild.clone());
        });
    }
    popover_box.append(&custom_btn);

    let btn_content = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(6)
        .halign(gtk4::Align::Center)
        .valign(gtk4::Align::Center)
        .build();
    btn_content.append(&gtk4::Image::from_icon_name("list-add-symbolic"));
    btn_content.append(&gtk4::Label::new(Some("Add wrapper")));

    let add_btn = gtk4::Button::builder()
        .child(&btn_content)
        .css_classes(["flat"])
        .hexpand(true)
        .tooltip_text("Add wrapper")
        .build();
    popover.set_parent(&add_btn);
    {
        let popover = popover.clone();
        add_btn.connect_clicked(move |_| {
            popover.popup();
        });
    }
    {
        let popover = popover;
        add_btn.connect_destroy(move |_| {
            popover.unparent();
        });
    }

    row.set_child(Some(&add_btn));
    row.upcast()
}

type RebuildWrappersFn = Rc<dyn Fn()>;

fn compute_game_wrapper_display_order(
    global_managed: Option<&ManagedFeatures>,
    game_managed: &ManagedFeatures,
) -> Vec<WrapperToken> {
    let mut display = crate::config::resolve_effective_wrapper_order(global_managed, Some(game_managed));
    let Some(gm) = global_managed else {
        return display;
    };
    let global_enabled: Vec<WrapperToken> = gm
        .normalized_wrapper_order()
        .into_iter()
        .filter(|tok| {
            if let Some(w) = BuiltinWrapper::from_token(tok) {
                w.get_state(gm).is_enabled()
            } else if let WrapperToken::Custom(name) = tok {
                gm.custom_wrappers
                    .iter()
                    .any(|c| c.name.eq_ignore_ascii_case(name) && !c.template.trim().is_empty())
            } else {
                false
            }
        })
        .collect();

    let mut fallback_idx = 0usize;
    for (idx, tok) in global_enabled.iter().enumerate() {
        if display.contains(tok) {
            continue;
        }
        let insert_pos = global_enabled[..idx]
            .iter()
            .rev()
            .find_map(|prev| display.iter().position(|t| t == prev).map(|p| p + 1))
            .or_else(|| {
                global_enabled[idx + 1..]
                    .iter()
                    .find_map(|next| display.iter().position(|t| t == next))
            })
            .unwrap_or_else(|| {
                let p = fallback_idx.min(display.len());
                fallback_idx += 1;
                p
            });
        display.insert(insert_pos, tok.clone());
    }
    display
}

fn build_wrappers_group(
    mgr: &ManagerWindow,
    disk_managed: &ManagedFeatures,
    global_managed: Option<&ManagedFeatures>,
    is_global: bool,
) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title("Wrappers").build();
    let rendered_rows: Rc<RefCell<Vec<gtk4::Widget>>> = Rc::new(RefCell::new(Vec::new()));

    let disk_managed = disk_managed.clone();
    let global_managed = global_managed.cloned();

    let rebuild_cell: Rc<RefCell<Option<RebuildWrappersFn>>> = Rc::new(RefCell::new(None));
    let rebuild: RebuildWrappersFn = {
        let group = group.clone();
        let rendered_rows = rendered_rows.clone();
        let mgr = mgr.clone();
        let disk_managed = disk_managed.clone();
        let global_managed = global_managed.clone();
        let rebuild_cell = rebuild_cell.clone();
        Rc::new(move || {
            for w in rendered_rows.borrow_mut().drain(..) {
                group.remove(&w);
            }

            let Some(managed) = mgr.current_managed.borrow().clone() else {
                return;
            };
            let Some(on_rebuild) = rebuild_cell.borrow().as_ref().cloned() else {
                return;
            };

            let mut new_widgets: Vec<gtk4::Widget> = Vec::new();

            if is_global {
                let cur_order = managed.normalized_wrapper_order();
                let disk_order = disk_managed.normalized_wrapper_order();
                for (pos, tok) in cur_order.iter().enumerate() {
                    let pos_modified = disk_order.iter().position(|t| t == tok) != Some(pos);
                    if let Some(wrapper) = BuiltinWrapper::from_token(tok) {
                        let state = wrapper.get_state(&managed);
                        if state.is_enabled() {
                            let w = build_removable_builtin_wrapper_row(
                                wrapper,
                                state,
                                wrapper.get_state(&disk_managed),
                                pos_modified,
                                mgr.clone(),
                                None,
                                true,
                                on_rebuild.clone(),
                            );
                            group.add(&w);
                            new_widgets.push(w);
                        }
                    } else if let WrapperToken::Custom(name) = tok {
                        if let Some(cw) = managed
                            .custom_wrappers
                            .iter()
                            .find(|c| c.name.eq_ignore_ascii_case(name))
                        {
                            let w = build_custom_wrapper_row(
                                cw,
                                &disk_managed.custom_wrappers,
                                pos_modified,
                                mgr.clone(),
                                None,
                                true,
                                on_rebuild.clone(),
                            );
                            group.add(&w);
                            new_widgets.push(w);
                        }
                    }
                }
            } else {
                let cur_active =
                    crate::config::resolve_effective_wrapper_order(global_managed.as_ref(), Some(&managed));
                let disk_active =
                    crate::config::resolve_effective_wrapper_order(global_managed.as_ref(), Some(&disk_managed));
                for tok in compute_game_wrapper_display_order(global_managed.as_ref(), &managed) {
                    let pos_modified = (managed.repositioned_wrappers.contains(&tok)
                        != disk_managed.repositioned_wrappers.contains(&tok))
                        || (managed.repositioned_wrappers.contains(&tok)
                            && cur_active.iter().position(|t| t == &tok) != disk_active.iter().position(|t| t == &tok));
                    if let Some(wrapper) = BuiltinWrapper::from_token(&tok) {
                        let global_state = global_managed.as_ref().map(|gm| wrapper.get_state(gm));
                        if let Some(gs) = global_state.filter(|s| s.is_enabled()) {
                            let w = build_inherited_builtin_wrapper_row(
                                wrapper,
                                wrapper.get_state(&managed),
                                wrapper.get_state(&disk_managed),
                                gs,
                                pos_modified,
                                mgr.clone(),
                                global_managed.clone(),
                                on_rebuild.clone(),
                            );
                            group.add(&w);
                            new_widgets.push(w);
                        } else {
                            let state = wrapper.get_state(&managed);
                            if state.is_enabled() {
                                let w = build_removable_builtin_wrapper_row(
                                    wrapper,
                                    state,
                                    wrapper.get_state(&disk_managed),
                                    pos_modified,
                                    mgr.clone(),
                                    global_managed.clone(),
                                    false,
                                    on_rebuild.clone(),
                                );
                                group.add(&w);
                                new_widgets.push(w);
                            }
                        }
                    } else if let WrapperToken::Custom(name) = &tok {
                        let global_cw = global_managed.as_ref().and_then(|gm| {
                            gm.custom_wrappers
                                .iter()
                                .find(|c| c.name.eq_ignore_ascii_case(name) && !c.template.trim().is_empty())
                        });
                        if let Some(gcw) = global_cw {
                            let game_override = managed
                                .custom_wrappers
                                .iter()
                                .find(|c| c.name.eq_ignore_ascii_case(name));
                            let disk_override = disk_managed
                                .custom_wrappers
                                .iter()
                                .find(|c| c.name.eq_ignore_ascii_case(name))
                                .map(|c| c.template.as_str());
                            let is_disabled = managed.is_token_disabled(&tok);
                            let disk_disabled = disk_managed.is_token_disabled(&tok);
                            let w = build_inherited_custom_wrapper_row(
                                gcw,
                                game_override,
                                is_disabled,
                                disk_override,
                                disk_disabled,
                                pos_modified,
                                mgr.clone(),
                                global_managed.clone(),
                                on_rebuild.clone(),
                            );
                            group.add(&w);
                            new_widgets.push(w);
                        } else if let Some(cw) = managed
                            .custom_wrappers
                            .iter()
                            .find(|c| c.name.eq_ignore_ascii_case(name))
                        {
                            let w = build_custom_wrapper_row(
                                cw,
                                &disk_managed.custom_wrappers,
                                pos_modified,
                                mgr.clone(),
                                global_managed.clone(),
                                false,
                                on_rebuild.clone(),
                            );
                            group.add(&w);
                            new_widgets.push(w);
                        }
                    }
                }
            }

            let remaining = remaining_builtin_wrappers(&managed, global_managed.as_ref(), is_global);
            let add_row = build_add_wrapper_row(&remaining, mgr.clone(), global_managed.clone(), is_global, on_rebuild);
            group.add(&add_row);
            new_widgets.push(add_row);

            *rendered_rows.borrow_mut() = new_widgets;
        })
    };

    *rebuild_cell.borrow_mut() = Some(rebuild.clone());
    rebuild();
    group
}

fn resolve_mib_global_value(
    global_managed: Option<&ManagedFeatures>,
    get_state: fn(&ManagedFeatures) -> &FeatureState,
    default_global_mb: &str,
) -> String {
    global_managed
        .map(|gm| match get_state(gm) {
            FeatureState::Enabled(mb) => mb.clone(),
            FeatureState::Disabled => "0".to_string(),
            FeatureState::Inherit => default_global_mb.to_string(),
        })
        .unwrap_or_else(|| default_global_mb.to_string())
}

fn mib_state_from_str(raw: &str) -> FeatureState {
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() || digits == "0" {
        FeatureState::Disabled
    } else {
        FeatureState::Enabled(digits)
    }
}

fn build_mib_override_row(
    title: &str,
    default_global_mb: &str,
    mgr: &ManagerWindow,
    managed: &ManagedFeatures,
    disk_managed: &ManagedFeatures,
    global_managed: Option<&ManagedFeatures>,
    is_global: bool,
    get_state: fn(&ManagedFeatures) -> &FeatureState,
    set_state: fn(&mut ManagedFeatures, FeatureState),
) -> adw::ActionRow {
    let cur_state = get_state(managed);
    let disk_state = get_state(disk_managed).clone();
    let is_overridden = is_global || !matches!(cur_state, FeatureState::Inherit);

    let global_mb = resolve_mib_global_value(global_managed, get_state, default_global_mb);

    let initial_mb = if is_overridden {
        match cur_state {
            FeatureState::Enabled(mb) => mb.clone(),
            FeatureState::Disabled => "0".to_string(),
            FeatureState::Inherit => global_mb.clone(),
        }
    } else {
        global_mb.clone()
    };

    let row = adw::ActionRow::builder().title(title).build();
    if cur_state != &disk_state {
        row.add_css_class("modified-row");
    }

    let is_editable = is_global || is_overridden;

    let suffix_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(6)
        .valign(gtk4::Align::Center)
        .halign(gtk4::Align::End)
        .build();

    let overlay = gtk4::Overlay::builder()
        .valign(gtk4::Align::Center)
        .halign(gtk4::Align::End)
        .build();

    let entry = gtk4::Entry::builder()
        .text(&initial_mb)
        .placeholder_text("0")
        .tooltip_text("Use 0 to disable")
        .input_purpose(gtk4::InputPurpose::Digits)
        .valign(gtk4::Align::Center)
        .halign(gtk4::Align::End)
        .width_chars(6)
        .max_width_chars(8)
        .editable(is_editable)
        .sensitive(is_editable)
        .css_classes(["monospace", "vram-entry"])
        .build();

    gtk4::prelude::EditableExt::set_alignment(&entry, 1.0);

    let unit_label = gtk4::Label::builder()
        .label("MiB")
        .can_target(false)
        .valign(gtk4::Align::Center)
        .halign(gtk4::Align::End)
        .margin_end(8)
        .css_classes(["dim-label"])
        .sensitive(is_editable)
        .build();

    overlay.set_child(Some(&entry));
    overlay.add_overlay(&unit_label);

    suffix_box.append(&overlay);

    if !is_global {
        let check = gtk4::CheckButton::builder()
            .active(!is_overridden)
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::Center)
            .tooltip_text("Use global configuration (uncheck to override)")
            .build();

        let check_box = gtk4::Box::builder()
            .valign(gtk4::Align::Center)
            .halign(gtk4::Align::Center)
            .width_request(34)
            .build();
        check_box.append(&check);

        let row_clone = row.clone();
        let entry_clone = entry.clone();
        let unit_label_clone = unit_label.clone();
        let mgr_check = mgr.clone();
        let g_mb = global_mb;
        let def_mb = default_global_mb.to_string();
        let disk_state_clone = disk_state.clone();

        check.connect_toggled(move |btn| {
            let is_editable = !btn.is_active();
            entry_clone.set_editable(false);
            if is_editable {
                entry_clone.set_text(&def_mb);
                entry_clone.set_editable(true);
                entry_clone.set_sensitive(true);
                unit_label_clone.set_sensitive(true);
                let state = mib_state_from_str(&def_mb);
                if let Some(mf) = mgr_check.current_managed.borrow_mut().as_mut() {
                    set_state(mf, state);
                }
            } else {
                entry_clone.set_sensitive(false);
                unit_label_clone.set_sensitive(false);
                entry_clone.set_text(&g_mb);
                if let Some(mf) = mgr_check.current_managed.borrow_mut().as_mut() {
                    set_state(mf, FeatureState::Inherit);
                }
            }

            let new_state = mgr_check
                .current_managed
                .borrow()
                .as_ref()
                .map(|mf| get_state(mf).clone())
                .unwrap_or(FeatureState::Inherit);
            if new_state != disk_state_clone {
                row_clone.add_css_class("modified-row");
            } else {
                row_clone.remove_css_class("modified-row");
            }
            mgr_check.update_dirty_state();
        });

        suffix_box.append(&check_box);
    }

    row.add_suffix(&suffix_box);

    {
        let row_clone = row.clone();
        let mgr_entry = mgr.clone();
        entry.connect_changed(move |e| {
            if !e.is_editable() {
                return;
            }
            let raw = e.text().to_string();
            let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
            if digits != raw {
                e.set_text(&digits);
                return;
            }
            let state = mib_state_from_str(&digits);
            if let Some(mf) = mgr_entry.current_managed.borrow_mut().as_mut() {
                set_state(mf, state.clone());
            }
            if state != disk_state {
                row_clone.add_css_class("modified-row");
            } else {
                row_clone.remove_css_class("modified-row");
            }
            mgr_entry.update_dirty_state();
        });
    }

    row
}

fn build_vram_row(
    mgr: &ManagerWindow,
    managed: &ManagedFeatures,
    disk_managed: &ManagedFeatures,
    global_managed: Option<&ManagedFeatures>,
    is_global: bool,
) -> adw::ActionRow {
    build_mib_override_row(
        "Reserve VRAM headroom",
        "0",
        mgr,
        managed,
        disk_managed,
        global_managed,
        is_global,
        |mf| &mf.reserve_vram,
        |mf, s| mf.reserve_vram = s,
    )
}

fn build_shader_cache_row(
    mgr: &ManagerWindow,
    managed: &ManagedFeatures,
    disk_managed: &ManagedFeatures,
    global_managed: Option<&ManagedFeatures>,
    is_global: bool,
) -> adw::ActionRow {
    build_mib_override_row(
        "Shader cache size",
        "10240",
        mgr,
        managed,
        disk_managed,
        global_managed,
        is_global,
        |mf| &mf.shader_cache_size,
        |mf, s| mf.shader_cache_size = s,
    )
}

fn build_timeout_row(mgr: &ManagerWindow, managed: &ManagedFeatures, disk_managed: &ManagedFeatures) -> adw::ActionRow {
    let initial_val = managed.launcher_timeout.as_deref().unwrap_or("2").to_string();
    let disk_val = disk_managed.launcher_timeout.as_deref().unwrap_or("2").to_string();

    let row = adw::ActionRow::builder().title("Launcher timeout").build();

    if managed.launcher_timeout != disk_managed.launcher_timeout {
        row.add_css_class("modified-row");
    }

    let overlay = gtk4::Overlay::builder()
        .valign(gtk4::Align::Center)
        .halign(gtk4::Align::End)
        .build();

    let entry = gtk4::Entry::builder()
        .text(&initial_val)
        .placeholder_text("2")
        .tooltip_text("Use 0 to disable")
        .input_purpose(gtk4::InputPurpose::Digits)
        .valign(gtk4::Align::Center)
        .halign(gtk4::Align::End)
        .width_chars(5)
        .max_width_chars(6)
        .editable(true)
        .sensitive(true)
        .css_classes(["monospace", "timeout-entry"])
        .build();

    gtk4::prelude::EditableExt::set_alignment(&entry, 1.0);

    let unit_label = gtk4::Label::builder()
        .label("s")
        .can_target(false)
        .valign(gtk4::Align::Center)
        .halign(gtk4::Align::End)
        .margin_end(8)
        .css_classes(["dim-label"])
        .build();

    overlay.set_child(Some(&entry));
    overlay.add_overlay(&unit_label);

    row.add_suffix(&overlay);

    let row_clone = row.clone();
    let mgr_entry = mgr.clone();
    entry.connect_changed(move |e| {
        if !e.is_editable() {
            return;
        }
        let raw = e.text().to_string();
        let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
        let clean = if digits.is_empty() {
            if raw.is_empty() { "0".to_string() } else { raw.clone() }
        } else {
            digits
        };

        if clean != disk_val {
            row_clone.add_css_class("modified-row");
        } else {
            row_clone.remove_css_class("modified-row");
        }

        if let Some(mf) = mgr_entry.current_managed.borrow_mut().as_mut() {
            mf.launcher_timeout = Some(clean);
        }
        mgr_entry.update_dirty_state();
    });

    row
}

fn create_dlss_bool_dropdown(
    is_global: bool,
    selected: Option<bool>,
    global_val: bool,
) -> (gtk4::DropDown, Rc<Vec<Option<bool>>>) {
    let (labels, values): (Vec<String>, Vec<Option<bool>>) = if is_global {
        vec!["Off".to_string(), "On".to_string()]
            .into_iter()
            .zip([None, Some(true)])
            .unzip()
    } else {
        let global_label = format!("Global ({})", if global_val { "On" } else { "Off" });
        vec![global_label, "Off".to_string(), "On".to_string()]
            .into_iter()
            .zip([None, Some(false), Some(true)])
            .unzip()
    };

    let sel_idx = if is_global {
        usize::from(selected == Some(true))
    } else {
        match selected {
            None => 0,
            Some(false) => 1,
            Some(true) => 2,
        }
    };

    let strs: Vec<&str> = labels.iter().map(|s| s.as_str()).collect();
    let string_list = gtk4::StringList::new(&strs);
    let dropdown = gtk4::DropDown::builder()
        .model(&string_list)
        .selected(sel_idx as u32)
        .valign(gtk4::Align::Center)
        .build();

    (dropdown, Rc::new(values))
}

fn create_preset_dropdown(
    presets: &'static [crate::config::DlssPresetOption],
    selected_key: Option<&str>,
    global_opt: Option<&str>,
) -> (gtk4::DropDown, Rc<Vec<Option<String>>>) {
    let mut keys: Vec<Option<String>> = Vec::new();
    let mut strings: Vec<String> = Vec::new();

    if let Some(g_key) = global_opt {
        let g_title = presets
            .iter()
            .find(|p| p.key == g_key)
            .map(|p| p.title)
            .unwrap_or(if g_key.is_empty() { "Default" } else { g_key });
        keys.push(None);
        strings.push(format!("Global ({})|||Inherit global configuration", g_title));
    }

    for p in presets {
        keys.push(Some(p.key.to_string()));
        strings.push(format!("{}|||{}", p.title, p.note));
    }

    let selected_idx = match selected_key {
        None => 0,
        Some(sk) => {
            if let Some(pos) = keys.iter().position(|k| k.as_deref() == Some(sk)) {
                pos
            } else {
                keys.push(Some(sk.to_string()));
                strings.push(format!("{}|||Custom value", sk));
                keys.len() - 1
            }
        }
    };

    let str_slices: Vec<&str> = strings.iter().map(|s| s.as_str()).collect();
    let string_list = gtk4::StringList::new(&str_slices);

    let dropdown = gtk4::DropDown::builder()
        .model(&string_list)
        .selected(selected_idx as u32)
        .valign(gtk4::Align::Center)
        .build();

    let button_factory = gtk4::SignalListItemFactory::new();
    button_factory.connect_setup(|_, list_item| {
        let title = gtk4::Label::builder()
            .halign(gtk4::Align::Start)
            .valign(gtk4::Align::Center)
            .build();
        list_item.set_child(Some(&title));
    });

    button_factory.connect_bind(|_, list_item| {
        if let Some(obj) = list_item.item().and_then(|i| i.downcast::<gtk4::StringObject>().ok()) {
            let text = obj.string();
            if let Some(label) = list_item.child().and_then(|c| c.downcast::<gtk4::Label>().ok()) {
                let title = text.split_once("|||").map(|(t, _)| t).unwrap_or(&text);
                label.set_text(title);
            }
        }
    });

    let list_factory = gtk4::SignalListItemFactory::new();
    list_factory.connect_setup(|_, list_item| {
        let vbox = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(2)
            .margin_top(4)
            .margin_bottom(4)
            .margin_start(4)
            .margin_end(4)
            .build();
        let title = gtk4::Label::builder().halign(gtk4::Align::Start).build();
        let note = gtk4::Label::builder()
            .halign(gtk4::Align::Start)
            .css_classes(["dim-label", "dlss-note"])
            .build();
        vbox.append(&title);
        vbox.append(&note);
        list_item.set_child(Some(&vbox));
    });

    list_factory.connect_bind(|_, list_item| {
        if let Some(obj) = list_item.item().and_then(|i| i.downcast::<gtk4::StringObject>().ok()) {
            let text = obj.string();
            if let Some(vbox) = list_item.child().and_then(|c| c.downcast::<gtk4::Box>().ok()) {
                if let Some(title_lbl) = vbox.first_child().and_then(|c| c.downcast::<gtk4::Label>().ok()) {
                    if let Some(note_lbl) = title_lbl.next_sibling().and_then(|c| c.downcast::<gtk4::Label>().ok()) {
                        if let Some((t, n)) = text.split_once("|||") {
                            title_lbl.set_text(t);
                            if n.is_empty() {
                                note_lbl.set_visible(false);
                            } else {
                                note_lbl.set_visible(true);
                                note_lbl.set_text(n);
                            }
                        } else {
                            title_lbl.set_text(&text);
                            note_lbl.set_visible(false);
                        }
                    }
                }
            }
        }
    });

    dropdown.set_factory(Some(&button_factory));
    dropdown.set_list_factory(Some(&list_factory));

    (dropdown, Rc::new(keys))
}

fn build_dlss_row(
    mgr: &ManagerWindow,
    managed: &ManagedFeatures,
    disk_managed: &ManagedFeatures,
    global_managed: Option<&ManagedFeatures>,
    is_global: bool,
) -> adw::ExpanderRow {
    use crate::config::DlssUpgradeMode;

    let disk_dlss = disk_managed.dlss.clone();

    let default_dlss = crate::config::DlssSettings::default();
    let global_dlss = global_managed.and_then(|gm| gm.dlss.as_ref()).unwrap_or(&default_dlss);
    let initial_dlss = managed.dlss.as_ref().unwrap_or(&default_dlss);

    let expander = adw::ExpanderRow::builder().title("DLSS overrides").build();

    // 1. DLSS Upgrade (mutually exclusive: Off / NGX Updater / Proton DLSS Upgrade)
    let upgrade_row = adw::ActionRow::builder().title("DLSS upgrade").build();
    let init_upgrade_key = if is_global {
        Some(initial_dlss.upgrade.unwrap_or(DlssUpgradeMode::Off).as_key())
    } else {
        initial_dlss.upgrade.map(|m| m.as_key())
    };
    let (upgrade_dd, upgrade_keys) = create_preset_dropdown(
        crate::config::DLSS_UPGRADE_OPTIONS,
        init_upgrade_key,
        (!is_global).then(|| global_dlss.upgrade.unwrap_or(DlssUpgradeMode::Off).as_key()),
    );
    upgrade_row.add_suffix(&upgrade_dd);
    expander.add_row(&upgrade_row);

    // 2. Streamline Upgrade
    let streamline_row = adw::ActionRow::builder()
        .title("Streamline upgrade")
        .subtitle("Upgrade sl.*.dll SDK (GE-Proton 11-12+; opt-in middleware)")
        .build();
    let (streamline_dd, streamline_vals) = create_dlss_bool_dropdown(
        is_global,
        initial_dlss.streamline_upgrade,
        global_dlss.streamline_upgrade == Some(true),
    );
    streamline_row.add_suffix(&streamline_dd);
    expander.add_row(&streamline_row);

    // 3. DLSS Indicator
    let indicator_row = adw::ActionRow::builder().title("DLSS indicator").build();
    let (indicator_dd, indicator_vals) =
        create_dlss_bool_dropdown(is_global, initial_dlss.indicator, global_dlss.indicator == Some(true));
    indicator_row.add_suffix(&indicator_dd);
    expander.add_row(&indicator_row);

    // 4. Super resolution model
    let sr_row = adw::ActionRow::builder().title("Super resolution model").build();
    let (sr_dropdown, sr_keys) = create_preset_dropdown(
        crate::config::DLSS_SR_PRESETS,
        initial_dlss.super_resolution.as_deref(),
        (!is_global).then(|| global_dlss.super_resolution.as_deref().unwrap_or("")),
    );
    sr_row.add_suffix(&sr_dropdown);
    expander.add_row(&sr_row);

    // 5. Ray reconstruction model
    let rr_row = adw::ActionRow::builder().title("Ray reconstruction model").build();
    let (rr_dropdown, rr_keys) = create_preset_dropdown(
        crate::config::DLSS_RR_PRESETS,
        initial_dlss.ray_reconstruction.as_deref(),
        (!is_global).then(|| global_dlss.ray_reconstruction.as_deref().unwrap_or("")),
    );
    rr_row.add_suffix(&rr_dropdown);
    expander.add_row(&rr_row);

    // 6. Frame generation model (only if GPU supports it)
    let has_fg = crate::config::supports_dlss_frame_generation();
    let (fg_row_opt, fg_dropdown_opt, fg_keys_opt) = if has_fg {
        let fg_row = adw::ActionRow::builder().title("Frame generation model").build();
        let (fg_dropdown, fg_keys) = create_preset_dropdown(
            crate::config::DLSS_FG_PRESETS,
            initial_dlss.frame_generation.as_deref(),
            (!is_global).then(|| global_dlss.frame_generation.as_deref().unwrap_or("")),
        );
        fg_row.add_suffix(&fg_dropdown);
        expander.add_row(&fg_row);
        (Some(fg_row), Some(fg_dropdown), Some(fg_keys))
    } else {
        (None, None, None)
    };

    // 7. Multi-Frame Generation (RTX 50+ / Blackwell)
    let has_mfg = crate::config::supports_dlss_multi_frame_generation();
    let (mfg_row_opt, mfg_dropdown_opt, mfg_keys_opt) = if has_mfg {
        let mfg_row = adw::ActionRow::builder().title("Multi-Frame Generation").build();
        let (mfg_dropdown, mfg_keys) = create_preset_dropdown(
            crate::config::DLSS_MFG_PRESETS,
            initial_dlss.multi_frame_generation.as_deref(),
            (!is_global).then(|| global_dlss.multi_frame_generation.as_deref().unwrap_or("")),
        );
        mfg_row.add_suffix(&mfg_dropdown);
        expander.add_row(&mfg_row);
        (Some(mfg_row), Some(mfg_dropdown), Some(mfg_keys))
    } else {
        (None, None, None)
    };

    let apply_modified_styles = {
        let expander = expander.clone();
        let upgrade_row = upgrade_row.clone();
        let streamline_row = streamline_row.clone();
        let indicator_row = indicator_row.clone();
        let sr_row = sr_row.clone();
        let rr_row = rr_row.clone();
        let fg_row_opt = fg_row_opt.clone();
        let mfg_row_opt = mfg_row_opt.clone();
        let disk_norm = disk_dlss.clone().unwrap_or_default();
        move |cur: &crate::config::DlssSettings| {
            let toggle = |w: &gtk4::Widget, modified: bool| {
                if modified {
                    w.add_css_class("modified-row");
                } else {
                    w.remove_css_class("modified-row");
                }
            };
            toggle(expander.upcast_ref(), cur != &disk_norm);
            toggle(upgrade_row.upcast_ref(), cur.upgrade != disk_norm.upgrade);
            toggle(
                streamline_row.upcast_ref(),
                cur.streamline_upgrade != disk_norm.streamline_upgrade,
            );
            toggle(indicator_row.upcast_ref(), cur.indicator != disk_norm.indicator);
            toggle(sr_row.upcast_ref(), cur.super_resolution != disk_norm.super_resolution);
            toggle(
                rr_row.upcast_ref(),
                cur.ray_reconstruction != disk_norm.ray_reconstruction,
            );
            if let Some(ref fg_row) = fg_row_opt {
                toggle(fg_row.upcast_ref(), cur.frame_generation != disk_norm.frame_generation);
            }
            if let Some(ref mfg_row) = mfg_row_opt {
                toggle(
                    mfg_row.upcast_ref(),
                    cur.multi_frame_generation != disk_norm.multi_frame_generation,
                );
            }
        }
    };

    apply_modified_styles(initial_dlss);

    let update_state = {
        let mgr = mgr.clone();
        let upgrade_dd = upgrade_dd.clone();
        let streamline_dd = streamline_dd.clone();
        let indicator_dd = indicator_dd.clone();
        let sr_dropdown = sr_dropdown.clone();
        let rr_dropdown = rr_dropdown.clone();
        let fg_dropdown_opt = fg_dropdown_opt.clone();
        let mfg_dropdown_opt = mfg_dropdown_opt.clone();
        let upgrade_keys = upgrade_keys;
        let streamline_vals = streamline_vals;
        let indicator_vals = indicator_vals;
        let sr_keys = sr_keys;
        let rr_keys = rr_keys;
        let fg_keys_opt = fg_keys_opt;
        let mfg_keys_opt = mfg_keys_opt;

        move || {
            let upgrade = upgrade_keys
                .get(upgrade_dd.selected() as usize)
                .and_then(|k| k.as_deref())
                .and_then(|k| {
                    let mode = DlssUpgradeMode::from_key(k);
                    if is_global && mode == DlssUpgradeMode::Off {
                        None
                    } else {
                        Some(mode)
                    }
                });
            let streamline_upgrade = streamline_vals
                .get(streamline_dd.selected() as usize)
                .copied()
                .flatten();
            let indicator = indicator_vals.get(indicator_dd.selected() as usize).copied().flatten();
            let super_resolution = sr_keys.get(sr_dropdown.selected() as usize).cloned().flatten();
            let ray_reconstruction = rr_keys.get(rr_dropdown.selected() as usize).cloned().flatten();
            let frame_generation = if let (Some(fg_dd), Some(fg_k)) = (&fg_dropdown_opt, &fg_keys_opt) {
                fg_k.get(fg_dd.selected() as usize).cloned().flatten()
            } else {
                None
            };
            let multi_frame_generation = if let (Some(mfg_dd), Some(mfg_k)) = (&mfg_dropdown_opt, &mfg_keys_opt) {
                mfg_k.get(mfg_dd.selected() as usize).cloned().flatten()
            } else {
                None
            };

            let new_settings = crate::config::DlssSettings {
                upgrade,
                streamline_upgrade,
                indicator,
                super_resolution,
                ray_reconstruction,
                frame_generation,
                multi_frame_generation,
            };

            apply_modified_styles(&new_settings);

            if let Some(mf) = mgr.current_managed.borrow_mut().as_mut() {
                mf.dlss = if !is_global && new_settings.is_empty() {
                    None
                } else {
                    Some(new_settings)
                };
            }
            mgr.update_dirty_state();
        }
    };

    for dd in [
        Some(&upgrade_dd),
        Some(&streamline_dd),
        Some(&indicator_dd),
        Some(&sr_dropdown),
        Some(&rr_dropdown),
        fg_dropdown_opt.as_ref(),
        mfg_dropdown_opt.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        let update_state = update_state.clone();
        dd.connect_selected_notify(move |_| {
            update_state();
        });
    }

    expander
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_resolve_displayed_proton_version() {
        let mut global_mf = ManagedFeatures::extract(&[], true);
        global_mf.proton_version = Some("GE-Proton9-20".to_string());

        // Global screen displays the saved global proton version instead of the default fallback.
        assert_eq!(
            resolve_displayed_proton_version(&global_mf, None, true),
            "GE-Proton9-20"
        );

        // Game inheriting from global displays global proton version.
        let game_inherit = ManagedFeatures::extract(&[], false);
        assert_eq!(
            resolve_displayed_proton_version(&game_inherit, Some(&global_mf), false),
            "GE-Proton9-20"
        );

        // Game overriding proton displays its own override.
        let mut game_override = ManagedFeatures::extract(&[], false);
        game_override.proton_version = Some("Proton - Experimental".to_string());
        assert_eq!(
            resolve_displayed_proton_version(&game_override, Some(&global_mf), false),
            "Proton - Experimental"
        );
    }

    #[test]
    fn test_remaining_builtin_wrappers() {
        let mut global_mf = ManagedFeatures::extract(&[], true);
        global_mf.gamemode = FeatureState::Enabled(String::new());
        global_mf.mangohud = FeatureState::Enabled("fps".into());
        global_mf.gamescope = FeatureState::Disabled;
        global_mf.disable_smt = FeatureState::Disabled;

        assert_eq!(
            remaining_builtin_wrappers(&global_mf, None, true),
            vec![BuiltinWrapper::GameScope, BuiltinWrapper::DisableSmt]
        );

        let mut game_mf = ManagedFeatures::extract(&[], false);
        assert_eq!(
            remaining_builtin_wrappers(&game_mf, Some(&global_mf), false),
            vec![BuiltinWrapper::GameScope, BuiltinWrapper::DisableSmt]
        );

        // Disabling an inherited global wrapper keeps it unchecked in the list, not in "+" menu.
        game_mf.mangohud = FeatureState::Disabled;
        game_mf.gamescope = FeatureState::Enabled(String::new());
        assert_eq!(
            remaining_builtin_wrappers(&game_mf, Some(&global_mf), false),
            vec![BuiltinWrapper::DisableSmt]
        );

        // Overriding an inherited global wrapper's config in-place also keeps it out of "+" menu.
        game_mf.mangohud = FeatureState::Enabled("fps,cpu".into());
        assert_eq!(
            remaining_builtin_wrappers(&game_mf, Some(&global_mf), false),
            vec![BuiltinWrapper::DisableSmt]
        );
    }

    #[test]
    fn test_build_proton_dropdown_items() {
        let versions = vec!["proton-cachyos-slr".into(), "GE-Proton9-20".into()];
        let mut global_mf = ManagedFeatures::extract(&[], true);
        global_mf.proton_version = Some("GE-Proton9-20".to_string());

        let (g_items, g_idx) = build_proton_dropdown_items(&versions, &global_mf, None, true);
        assert_eq!(g_items, versions);
        assert_eq!(g_idx, 1);

        let game_inherit = ManagedFeatures::extract(&[], false);
        let (inh_items, inh_idx) = build_proton_dropdown_items(&versions, &game_inherit, Some(&global_mf), false);
        assert_eq!(
            inh_items,
            vec!["Global (GE-Proton9-20)", "proton-cachyos-slr", "GE-Proton9-20"]
        );
        assert_eq!(inh_idx, 0);

        let mut game_ovr = ManagedFeatures::extract(&[], false);
        game_ovr.proton_version = Some("proton-cachyos-slr".to_string());
        let (ovr_items, ovr_idx) = build_proton_dropdown_items(&versions, &game_ovr, Some(&global_mf), false);
        assert_eq!(ovr_items, inh_items);
        assert_eq!(ovr_idx, 1);
    }

    #[test]
    fn test_compute_game_wrapper_display_order() {
        let mut global_mf = ManagedFeatures::extract(&[], true);
        global_mf.gamemode = FeatureState::Disabled;
        global_mf.add_custom_wrapper("a", "a %command%");
        global_mf.add_custom_wrapper("b", "b %command%");
        global_mf.add_custom_wrapper("c", "c %command%");

        let game_entries = vec![
            crate::config::EnvEntry {
                enabled: true,
                key: "NEUTRON_WRAPPERS".into(),
                value: "-a,+b,d".into(),
                comment_above: None,
                is_custom: false,
            },
            crate::config::EnvEntry {
                enabled: true,
                key: "NEUTRON_WRAPPER_D".into(),
                value: "d %command%".into(),
                comment_above: None,
                is_custom: false,
            },
        ];
        let game_mf = ManagedFeatures::extract(&game_entries, false);

        // Active order is [c, b, d]; disabled inherited `a` is anchored before its global neighbor `b`.
        assert_eq!(
            compute_game_wrapper_display_order(Some(&global_mf), &game_mf),
            vec![
                WrapperToken::Custom("c".into()),
                WrapperToken::Custom("a".into()),
                WrapperToken::Custom("b".into()),
                WrapperToken::Custom("d".into()),
            ]
        );
    }

    #[test]
    fn test_builtin_wrapper_command_note() {
        assert_eq!(BuiltinWrapper::GameMode.command_note(""), "gamemoderun %command%");
        assert_eq!(BuiltinWrapper::GameMode.command_note("-r"), "gamemoderun -r %command%");
        assert_eq!(BuiltinWrapper::MangoHud.command_note(""), "mangohud %command%");
        assert_eq!(
            BuiltinWrapper::MangoHud.command_note("fps,cpu_temp"),
            "MANGOHUD_CONFIG=fps,cpu_temp mangohud %command%"
        );
        assert_eq!(
            BuiltinWrapper::GameScope.command_note("-w 2560 -h 1440"),
            "gamescope -w 2560 -h 1440 -- %command%"
        );
        assert!(BuiltinWrapper::GameScope.command_note("").ends_with(" -- %command%"));
        assert!(BuiltinWrapper::DisableSmt.command_note("").contains("taskset"));
        assert!(BuiltinWrapper::DisableSmt.command_note("").ends_with("%command%"));
    }

    #[test]
    fn test_mib_global_resolution_and_state_conversion() {
        let mut gm = ManagedFeatures::extract(&[], true);
        gm.reserve_vram = FeatureState::Enabled("512".into());
        gm.shader_cache_size = FeatureState::Disabled;

        assert_eq!(resolve_mib_global_value(Some(&gm), |mf| &mf.reserve_vram, "0"), "512");
        assert_eq!(
            resolve_mib_global_value(Some(&gm), |mf| &mf.shader_cache_size, "10240"),
            "0"
        );
        assert_eq!(
            resolve_mib_global_value(None, |mf| &mf.shader_cache_size, "10240"),
            "10240"
        );

        assert_eq!(mib_state_from_str("0"), FeatureState::Disabled);
        assert_eq!(mib_state_from_str(""), FeatureState::Disabled);
        assert_eq!(mib_state_from_str("10240"), FeatureState::Enabled("10240".into()));
    }
}
