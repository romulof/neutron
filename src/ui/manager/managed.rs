use super::ManagerWindow;
use crate::config::{FeatureState, ManagedFeatures, WrapperToken};
use adw::prelude::*;
use gtk4::glib;
use libadwaita as adw;
use std::cell::RefCell;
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

    let is_overridden = !is_global && managed.proton_version.is_some();
    let current_ver = resolve_displayed_proton_version(managed, global_managed, is_global);

    let selected_ver_idx = available_versions.iter().position(|v| v == current_ver).unwrap_or(0);
    let string_list = gtk4::StringList::new(&available_versions.iter().map(|s| s.as_str()).collect::<Vec<_>>());

    let row = adw::ActionRow::builder()
        .title("Proton version")
        .subtitle("Applies when running as Steam compatibility tool")
        .build();

    if managed.proton_version != disk_managed.proton_version {
        row.add_css_class("modified-row");
    }

    let dropdown = gtk4::DropDown::builder()
        .model(&string_list)
        .selected(selected_ver_idx as u32)
        .valign(gtk4::Align::Center)
        .sensitive(is_global || is_overridden)
        .build();

    if !is_global {
        let override_check = gtk4::CheckButton::builder()
            .active(is_overridden)
            .valign(gtk4::Align::Center)
            .tooltip_text("Override global configuration")
            .build();

        let row_clone = row.clone();
        let dropdown_clone = dropdown.clone();
        let mgr_check = mgr.clone();
        let versions = available_versions.clone();
        let g_ver_str = global_managed
            .as_ref()
            .and_then(|gm| gm.proton_version.clone())
            .unwrap_or_else(|| "proton-cachyos-slr".to_string());
        let g_ver_idx = versions.iter().position(|v| v == &g_ver_str).unwrap_or(0);
        let disk_pv = disk_managed.proton_version.clone();

        override_check.connect_toggled(move |btn| {
            let is_active = btn.is_active();
            dropdown_clone.set_sensitive(is_active);
            if is_active {
                let sel = dropdown_clone.selected() as usize;
                let ver = versions.get(sel).cloned().unwrap_or_else(|| g_ver_str.clone());
                if let Some(mf) = mgr_check.current_managed.borrow_mut().as_mut() {
                    mf.proton_version = Some(ver);
                }
            } else {
                dropdown_clone.set_selected(g_ver_idx as u32);
                if let Some(mf) = mgr_check.current_managed.borrow_mut().as_mut() {
                    mf.proton_version = None;
                }
            }
            let cur_pv = mgr_check
                .current_managed
                .borrow()
                .as_ref()
                .and_then(|mf| mf.proton_version.clone());
            if cur_pv != disk_pv {
                row_clone.add_css_class("modified-row");
            } else {
                row_clone.remove_css_class("modified-row");
            }
            mgr_check.update_dirty_state();
        });

        row.add_prefix(&override_check);
    }

    row.add_suffix(&dropdown);

    {
        let mgr_combo = mgr.clone();
        let versions = available_versions;
        let row_clone = row.clone();
        let disk_pv = disk_managed.proton_version.clone();
        dropdown.connect_selected_notify(move |combo| {
            if !combo.is_sensitive() {
                return;
            }
            let sel = combo.selected() as usize;
            if let Some(ver) = versions.get(sel) {
                if let Some(mf) = mgr_combo.current_managed.borrow_mut().as_mut() {
                    mf.proton_version = Some(ver.clone());
                }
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
            let inherited_active = !is_global
                && global_managed.is_some_and(|gm| w.get_state(gm).is_enabled())
                && matches!(w.get_state(managed), FeatureState::Inherit);
            let game_active = w.get_state(managed).is_enabled();
            !inherited_active && !game_active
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

fn build_drag_handle_and_wire_dnd(
    row: &gtk4::Widget,
    token: WrapperToken,
    mgr: ManagerWindow,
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
                mf.move_wrapper(&src_tok, &target_tok);
            }
            on_rebuild(None);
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
) -> (gtk4::Button, gtk4::Entry) {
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

    (gear_btn, entry)
}

fn build_removable_builtin_wrapper_row(
    wrapper: BuiltinWrapper,
    initial_state: &FeatureState,
    disk_state: &FeatureState,
    removed_state: FeatureState,
    mgr: ManagerWindow,
    on_rebuild: RebuildWrappersFn,
) -> gtk4::Widget {
    let (is_available, subtitle, _) = wrapper.availability();
    let row = adw::ActionRow::builder().title(wrapper.title()).build();

    if initial_state != disk_state {
        row.add_css_class("modified-row");
    }
    if let Some(ref sub) = subtitle {
        row.set_subtitle(sub);
    }

    let drag_handle =
        build_drag_handle_and_wire_dnd(row.upcast_ref(), wrapper.to_token(), mgr.clone(), on_rebuild.clone());
    row.add_prefix(&drag_handle);

    if let Some((extra_title, extra_placeholder, inject_defaults)) = wrapper.extra_meta() {
        let (gear_btn, entry) = build_config_gear_button(
            extra_title,
            &extra_placeholder,
            inject_defaults.as_deref(),
            initial_state.extra_args(),
            is_available,
        );
        row.add_suffix(&gear_btn);

        let row_clone = row.clone();
        let disk_state = disk_state.clone();
        let mgr_entry = mgr.clone();
        entry.connect_changed(move |e| {
            let new_state = FeatureState::Enabled(e.text().to_string());
            if new_state != disk_state {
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
        let removed_state = removed_state;
        remove_btn.connect_clicked(move |_| {
            if let Some(mf) = mgr.current_managed.borrow_mut().as_mut() {
                wrapper.set_state(mf, removed_state.clone());
                let tok = wrapper.to_token();
                mf.wrapper_order.retain(|t| t != &tok);
            }
            on_rebuild(None);
            mgr.update_dirty_state();
        });
    }
    row.add_suffix(&remove_btn);

    row.upcast()
}

fn build_inherited_builtin_wrapper_row(
    wrapper: BuiltinWrapper,
    initial_state: &FeatureState,
    disk_state: &FeatureState,
    global_state: &FeatureState,
    mgr: ManagerWindow,
    on_rebuild: RebuildWrappersFn,
) -> gtk4::Widget {
    let (is_available, subtitle, _) = wrapper.availability();
    let is_overridden = initial_state.is_enabled();
    let is_inherited_active = matches!(initial_state, FeatureState::Inherit);
    let disk_inherited_active = matches!(disk_state, FeatureState::Inherit);

    let effective_subtitle = if let Some(sub) = subtitle {
        sub
    } else if wrapper.extra_meta().is_some() && !global_state.extra_args().trim().is_empty() {
        format!("Inherited from global ({})", global_state.extra_args().trim())
    } else {
        "Inherited from global".to_string()
    };

    let row = adw::ActionRow::builder()
        .title(wrapper.title())
        .subtitle(effective_subtitle)
        .use_markup(false)
        .build();
    if is_inherited_active != disk_inherited_active {
        row.add_css_class("modified-row");
    }

    let check_tooltip = if is_overridden {
        "Overridden below — remove the overriding wrapper first to re-enable"
    } else if !is_available {
        "Wrapper is not available on this system"
    } else if is_inherited_active {
        "Disable inherited wrapper"
    } else {
        "Enable inherited wrapper"
    };

    let check = gtk4::CheckButton::builder()
        .active(is_inherited_active)
        .valign(gtk4::Align::Center)
        .sensitive(is_available && !is_overridden)
        .build();

    let check_box = gtk4::Box::builder()
        .valign(gtk4::Align::Center)
        .tooltip_text(check_tooltip)
        .build();
    check_box.append(&check);
    row.add_prefix(&check_box);

    check.connect_toggled(move |btn| {
        if !is_available || is_overridden {
            return;
        }
        let new_state = if btn.is_active() {
            FeatureState::Inherit
        } else {
            FeatureState::Disabled
        };
        if let Some(mf) = mgr.current_managed.borrow_mut().as_mut() {
            wrapper.set_state(mf, new_state);
        }
        on_rebuild(None);
        mgr.update_dirty_state();
    });

    row.upcast()
}

fn build_inherited_custom_wrapper_row(
    template: &str,
    is_disabled: bool,
    disk_disabled: bool,
    mgr: ManagerWindow,
) -> gtk4::Widget {
    let row = adw::ActionRow::builder()
        .title(template)
        .use_markup(false)
        .subtitle("Inherited from global")
        .build();

    if is_disabled != disk_disabled {
        row.add_css_class("modified-row");
    }

    let check = gtk4::CheckButton::builder()
        .active(!is_disabled)
        .valign(gtk4::Align::Center)
        .tooltip_text("Enable inherited wrapper")
        .build();

    let template_str = template.to_string();
    let row_clone = row.clone();
    check.connect_toggled(move |btn| {
        let now_disabled = !btn.is_active();
        if let Some(mf) = mgr.current_managed.borrow_mut().as_mut() {
            mf.disabled_custom_wrappers.retain(|w| w.trim() != template_str.trim());
            if now_disabled {
                mf.disabled_custom_wrappers.push(template_str.clone());
            }
        }
        if now_disabled != disk_disabled {
            row_clone.add_css_class("modified-row");
        } else {
            row_clone.remove_css_class("modified-row");
        }
        mgr.update_dirty_state();
    });

    row.add_prefix(&check);
    row.upcast()
}

fn build_custom_wrapper_row(
    cw_idx: usize,
    template: &str,
    disk_wrappers: &[String],
    mgr: ManagerWindow,
    on_rebuild: RebuildWrappersFn,
) -> (gtk4::Widget, gtk4::Entry) {
    let row = non_activatable_row();
    let disk_match = disk_wrappers.get(cw_idx).map(|s| s.as_str()) == Some(template);
    if !disk_match && !template.trim().is_empty() {
        row.add_css_class("modified-row");
    }

    let hbox = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(8)
        .margin_top(8)
        .margin_bottom(8)
        .margin_start(12)
        .margin_end(12)
        .build();

    let drag_handle = build_drag_handle_and_wire_dnd(
        row.upcast_ref(),
        WrapperToken::Custom(cw_idx),
        mgr.clone(),
        on_rebuild.clone(),
    );

    let entry = gtk4::Entry::builder()
        .text(template)
        .placeholder_text("e.g. prime-run %command%")
        .tooltip_text("Steam launch-style wrapper (%command% is replaced by the game command)")
        .hexpand(true)
        .valign(gtk4::Align::Center)
        .css_classes(["monospace"])
        .build();

    let remove_btn = build_remove_wrapper_button();

    hbox.append(&drag_handle);
    hbox.append(&entry);
    hbox.append(&remove_btn);
    row.set_child(Some(&hbox));

    {
        let row_clone = row.clone();
        let disk_wrappers = disk_wrappers.to_vec();
        let mgr = mgr.clone();
        entry.connect_changed(move |e| {
            let text = e.text().to_string();
            if let Some(mf) = mgr.current_managed.borrow_mut().as_mut() {
                if let Some(slot) = mf.custom_wrappers.get_mut(cw_idx) {
                    *slot = text.clone();
                }
            }
            let matches_disk = disk_wrappers.get(cw_idx).map(|s| s.as_str()) == Some(text.as_str())
                || (text.trim().is_empty() && disk_wrappers.get(cw_idx).is_none());
            if matches_disk {
                row_clone.remove_css_class("modified-row");
            } else {
                row_clone.add_css_class("modified-row");
            }
            mgr.update_dirty_state();
        });
    }

    {
        let mgr = mgr;
        let on_rebuild = on_rebuild;
        remove_btn.connect_clicked(move |_| {
            if let Some(mf) = mgr.current_managed.borrow_mut().as_mut() {
                mf.remove_custom_wrapper(cw_idx);
            }
            on_rebuild(None);
            mgr.update_dirty_state();
        });
    }

    (row.upcast(), entry)
}

fn build_add_wrapper_row(
    remaining: &[BuiltinWrapper],
    mgr: ManagerWindow,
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
                if !mf.wrapper_order.is_empty() && !mf.wrapper_order.contains(&tok) {
                    mf.wrapper_order.push(tok);
                }
            }
            on_rebuild(None);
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
        let mgr = mgr.clone();
        let on_rebuild = on_rebuild;
        custom_btn.connect_clicked(move |_| {
            pop.popdown();
            let new_idx = {
                let mut guard = mgr.current_managed.borrow_mut();
                guard.as_mut().map(|mf| mf.add_custom_wrapper())
            };
            on_rebuild(new_idx);
            mgr.update_dirty_state();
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

type RebuildWrappersFn = Rc<dyn Fn(Option<usize>)>;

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
        Rc::new(move |focus_custom_idx: Option<usize>| {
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
            let mut focus_entry: Option<gtk4::Entry> = None;

            if is_global {
                for tok in managed.normalized_wrapper_order() {
                    if let Some(wrapper) = BuiltinWrapper::from_token(&tok) {
                        let state = wrapper.get_state(&managed);
                        if state.is_enabled() {
                            let w = build_removable_builtin_wrapper_row(
                                wrapper,
                                state,
                                wrapper.get_state(&disk_managed),
                                FeatureState::Disabled,
                                mgr.clone(),
                                on_rebuild.clone(),
                            );
                            group.add(&w);
                            new_widgets.push(w);
                        }
                    } else if let WrapperToken::Custom(cw_idx) = tok {
                        if let Some(template) = managed.custom_wrappers.get(cw_idx) {
                            let (w, entry) = build_custom_wrapper_row(
                                cw_idx,
                                template,
                                &disk_managed.custom_wrappers,
                                mgr.clone(),
                                on_rebuild.clone(),
                            );
                            if focus_custom_idx == Some(cw_idx) {
                                focus_entry = Some(entry);
                            }
                            group.add(&w);
                            new_widgets.push(w);
                        }
                    }
                }
            } else {
                // Game view:
                // 1. Inherited list from global at the top, with checkbox to disable
                if let Some(ref gm) = global_managed {
                    for tok in gm.normalized_wrapper_order() {
                        if let Some(wrapper) = BuiltinWrapper::from_token(&tok) {
                            let g_state = wrapper.get_state(gm);
                            if g_state.is_enabled() {
                                let w = build_inherited_builtin_wrapper_row(
                                    wrapper,
                                    wrapper.get_state(&managed),
                                    wrapper.get_state(&disk_managed),
                                    g_state,
                                    mgr.clone(),
                                    on_rebuild.clone(),
                                );
                                group.add(&w);
                                new_widgets.push(w);
                            }
                        } else if let WrapperToken::Custom(cw_idx) = tok {
                            if let Some(template) = gm.custom_wrappers.get(cw_idx) {
                                if !template.trim().is_empty() {
                                    let is_disabled = managed
                                        .disabled_custom_wrappers
                                        .iter()
                                        .any(|d| d.trim() == template.trim());
                                    let disk_disabled = disk_managed
                                        .disabled_custom_wrappers
                                        .iter()
                                        .any(|d| d.trim() == template.trim());
                                    let w = build_inherited_custom_wrapper_row(
                                        template,
                                        is_disabled,
                                        disk_disabled,
                                        mgr.clone(),
                                    );
                                    group.add(&w);
                                    new_widgets.push(w);
                                }
                            }
                        }
                    }
                }

                // 2. Game-added wrappers at the end, with drag handle + trash icon
                for tok in managed.normalized_wrapper_order() {
                    if let Some(wrapper) = BuiltinWrapper::from_token(&tok) {
                        let inherited = global_managed
                            .as_ref()
                            .is_some_and(|gm| wrapper.get_state(gm).is_enabled());
                        let state = wrapper.get_state(&managed);
                        if state.is_enabled() {
                            let removed_state = if inherited {
                                FeatureState::Disabled
                            } else {
                                FeatureState::Inherit
                            };
                            let w = build_removable_builtin_wrapper_row(
                                wrapper,
                                state,
                                wrapper.get_state(&disk_managed),
                                removed_state,
                                mgr.clone(),
                                on_rebuild.clone(),
                            );
                            group.add(&w);
                            new_widgets.push(w);
                        }
                    } else if let WrapperToken::Custom(cw_idx) = tok {
                        if let Some(template) = managed.custom_wrappers.get(cw_idx) {
                            let (w, entry) = build_custom_wrapper_row(
                                cw_idx,
                                template,
                                &disk_managed.custom_wrappers,
                                mgr.clone(),
                                on_rebuild.clone(),
                            );
                            if focus_custom_idx == Some(cw_idx) {
                                focus_entry = Some(entry);
                            }
                            group.add(&w);
                            new_widgets.push(w);
                        }
                    }
                }
            }

            let remaining = remaining_builtin_wrappers(&managed, global_managed.as_ref(), is_global);
            let add_row = build_add_wrapper_row(&remaining, mgr.clone(), on_rebuild);
            group.add(&add_row);
            new_widgets.push(add_row);

            *rendered_rows.borrow_mut() = new_widgets;

            if let Some(entry) = focus_entry {
                entry.grab_focus();
            }
        })
    };

    *rebuild_cell.borrow_mut() = Some(rebuild.clone());
    rebuild(None);
    group
}

fn build_vram_row(
    mgr: &ManagerWindow,
    managed: &ManagedFeatures,
    disk_managed: &ManagedFeatures,
    global_managed: Option<&ManagedFeatures>,
    is_global: bool,
) -> adw::ActionRow {
    let is_overridden = is_global || !matches!(managed.reserve_vram, FeatureState::Inherit);
    let disk_vram = disk_managed.reserve_vram.clone();

    let global_mb = global_managed
        .as_ref()
        .and_then(|gm| {
            if gm.reserve_vram.is_enabled() {
                Some(gm.reserve_vram.extra_args().to_string())
            } else {
                None
            }
        })
        .unwrap_or_else(|| "0".to_string());

    let initial_mb = if is_overridden {
        match &managed.reserve_vram {
            FeatureState::Enabled(mb) => mb.clone(),
            FeatureState::Disabled => "0".to_string(),
            FeatureState::Inherit => global_mb.clone(),
        }
    } else {
        global_mb.clone()
    };

    let row = adw::ActionRow::builder().title("Reserve VRAM headroom").build();

    if managed.reserve_vram != disk_managed.reserve_vram {
        row.add_css_class("modified-row");
    }

    let is_vram_editable = is_global || is_overridden;

    let overlay = gtk4::Overlay::builder()
        .valign(gtk4::Align::Center)
        .halign(gtk4::Align::End)
        .build();

    let vram_entry = gtk4::Entry::builder()
        .text(&initial_mb)
        .placeholder_text("0")
        .tooltip_text("Use 0 to disable")
        .input_purpose(gtk4::InputPurpose::Digits)
        .valign(gtk4::Align::Center)
        .halign(gtk4::Align::End)
        .width_chars(6)
        .max_width_chars(8)
        .editable(is_vram_editable)
        .sensitive(is_vram_editable)
        .css_classes(["monospace", "vram-entry"])
        .build();

    gtk4::prelude::EditableExt::set_alignment(&vram_entry, 1.0);

    let unit_label = gtk4::Label::builder()
        .label("MiB")
        .can_target(false)
        .valign(gtk4::Align::Center)
        .halign(gtk4::Align::End)
        .margin_end(8)
        .css_classes(["dim-label"])
        .sensitive(is_vram_editable)
        .build();

    overlay.set_child(Some(&vram_entry));
    overlay.add_overlay(&unit_label);

    if !is_global {
        let override_check = gtk4::CheckButton::builder()
            .active(is_overridden)
            .valign(gtk4::Align::Center)
            .tooltip_text("Override global configuration")
            .build();

        let row_clone = row.clone();
        let vram_entry_clone = vram_entry.clone();
        let unit_label_clone = unit_label.clone();
        let mgr_check = mgr.clone();
        let g_mb = global_mb;
        let disk_vram_clone = disk_vram.clone();

        override_check.connect_toggled(move |btn| {
            let is_active = btn.is_active();
            vram_entry_clone.set_sensitive(is_active);
            vram_entry_clone.set_editable(is_active);
            unit_label_clone.set_sensitive(is_active);

            if is_active {
                let digits: String = vram_entry_clone.text().chars().filter(|c| c.is_ascii_digit()).collect();
                let state = if digits.is_empty() || digits == "0" {
                    FeatureState::Disabled
                } else {
                    FeatureState::Enabled(digits)
                };
                if let Some(mf) = mgr_check.current_managed.borrow_mut().as_mut() {
                    mf.reserve_vram = state;
                }
            } else {
                vram_entry_clone.set_text(&g_mb);
                if let Some(mf) = mgr_check.current_managed.borrow_mut().as_mut() {
                    mf.reserve_vram = FeatureState::Inherit;
                }
            }

            let cur_state = mgr_check
                .current_managed
                .borrow()
                .as_ref()
                .map(|mf| mf.reserve_vram.clone())
                .unwrap_or(FeatureState::Inherit);
            if cur_state != disk_vram_clone {
                row_clone.add_css_class("modified-row");
            } else {
                row_clone.remove_css_class("modified-row");
            }
            mgr_check.update_dirty_state();
        });

        row.add_prefix(&override_check);
    }

    row.add_suffix(&overlay);

    {
        let row_clone = row.clone();
        let mgr_entry = mgr.clone();
        let disk_vram_clone = disk_vram;
        vram_entry.connect_changed(move |e| {
            if !e.is_editable() {
                return;
            }
            let raw = e.text().to_string();
            let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
            if digits != raw {
                e.set_text(&digits);
                return;
            }
            let state = if digits.is_empty() || digits == "0" {
                FeatureState::Disabled
            } else {
                FeatureState::Enabled(digits)
            };
            if let Some(mf) = mgr_entry.current_managed.borrow_mut().as_mut() {
                mf.reserve_vram = state.clone();
            }
            if state != disk_vram_clone {
                row_clone.add_css_class("modified-row");
            } else {
                row_clone.remove_css_class("modified-row");
            }
            mgr_entry.update_dirty_state();
        });
    }

    row
}

fn build_shader_cache_row(
    mgr: &ManagerWindow,
    managed: &ManagedFeatures,
    disk_managed: &ManagedFeatures,
    global_managed: Option<&ManagedFeatures>,
    is_global: bool,
) -> adw::ActionRow {
    let is_overridden = is_global || !matches!(managed.shader_cache_size, FeatureState::Inherit);
    let disk_shader = disk_managed.shader_cache_size.clone();

    let global_mb = global_managed
        .as_ref()
        .and_then(|gm| {
            if gm.shader_cache_size.is_enabled() {
                Some(gm.shader_cache_size.extra_args().to_string())
            } else {
                None
            }
        })
        .unwrap_or_else(|| "10240".to_string());

    let initial_mb = if is_overridden {
        match &managed.shader_cache_size {
            FeatureState::Enabled(mb) => mb.clone(),
            FeatureState::Disabled => "0".to_string(),
            FeatureState::Inherit => global_mb.clone(),
        }
    } else {
        global_mb.clone()
    };

    let vendor = crate::config::detect_gpu_vendor();
    let vendor_text = match vendor {
        crate::config::GpuVendor::Unknown => "Generic GPU detected".to_string(),
        v => format!("{} detected", v.name()),
    };

    let row = adw::ActionRow::builder()
        .title("Shader cache size")
        .subtitle(&vendor_text)
        .build();

    if managed.shader_cache_size != disk_managed.shader_cache_size {
        row.add_css_class("modified-row");
    }

    let is_editable = is_global || is_overridden;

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

    if !is_global {
        let override_check = gtk4::CheckButton::builder()
            .active(is_overridden)
            .valign(gtk4::Align::Center)
            .tooltip_text("Override global configuration")
            .build();

        let row_clone = row.clone();
        let entry_clone = entry.clone();
        let unit_label_clone = unit_label.clone();
        let mgr_check = mgr.clone();
        let g_mb = global_mb;
        let disk_shader_clone = disk_shader.clone();

        override_check.connect_toggled(move |btn| {
            let is_active = btn.is_active();
            entry_clone.set_sensitive(is_active);
            entry_clone.set_editable(is_active);
            unit_label_clone.set_sensitive(is_active);

            if is_active {
                let digits: String = entry_clone.text().chars().filter(|c| c.is_ascii_digit()).collect();
                let state = if digits.is_empty() || digits == "0" {
                    FeatureState::Disabled
                } else {
                    FeatureState::Enabled(digits)
                };
                if let Some(mf) = mgr_check.current_managed.borrow_mut().as_mut() {
                    mf.shader_cache_size = state;
                }
            } else {
                entry_clone.set_text(&g_mb);
                if let Some(mf) = mgr_check.current_managed.borrow_mut().as_mut() {
                    mf.shader_cache_size = FeatureState::Inherit;
                }
            }

            let cur_state = mgr_check
                .current_managed
                .borrow()
                .as_ref()
                .map(|mf| mf.shader_cache_size.clone())
                .unwrap_or(FeatureState::Inherit);
            if cur_state != disk_shader_clone {
                row_clone.add_css_class("modified-row");
            } else {
                row_clone.remove_css_class("modified-row");
            }
            mgr_check.update_dirty_state();
        });

        row.add_prefix(&override_check);
    }

    row.add_suffix(&overlay);

    {
        let row_clone = row.clone();
        let mgr_entry = mgr.clone();
        let disk_shader_clone = disk_shader;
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
            let state = if digits.is_empty() || digits == "0" {
                FeatureState::Disabled
            } else {
                FeatureState::Enabled(digits)
            };
            if let Some(mf) = mgr_entry.current_managed.borrow_mut().as_mut() {
                mf.shader_cache_size = state.clone();
            }
            if state != disk_shader_clone {
                row_clone.add_css_class("modified-row");
            } else {
                row_clone.remove_css_class("modified-row");
            }
            mgr_entry.update_dirty_state();
        });
    }

    row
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

fn create_preset_dropdown(
    presets: &'static [crate::config::DlssPresetOption],
    selected_key: &str,
    extra_custom_key: Option<&str>,
) -> (gtk4::DropDown, Rc<Vec<String>>) {
    let mut keys: Vec<String> = presets.iter().map(|p| p.key.to_string()).collect();
    let mut strings: Vec<String> = presets.iter().map(|p| format!("{}|||{}", p.title, p.note)).collect();

    let mut selected_idx = presets.iter().position(|p| p.key == selected_key);
    if selected_idx.is_none() && !selected_key.is_empty() {
        keys.push(selected_key.to_string());
        strings.push(format!("{}|||Custom value", selected_key));
        selected_idx = Some(keys.len() - 1);
    }

    if let Some(extra) = extra_custom_key {
        if !extra.is_empty() && !keys.iter().any(|k| k == extra) {
            keys.push(extra.to_string());
            strings.push(format!("{}|||Custom value", extra));
        }
    }

    let str_slices: Vec<&str> = strings.iter().map(|s| s.as_str()).collect();
    let string_list = gtk4::StringList::new(&str_slices);

    let dropdown = gtk4::DropDown::builder()
        .model(&string_list)
        .selected(selected_idx.unwrap_or(0) as u32)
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
    let is_overridden = is_global || managed.dlss.is_some();
    let disk_dlss = disk_managed.dlss.clone();

    let default_dlss = crate::config::DlssSettings::default();
    let global_dlss = global_managed.and_then(|gm| gm.dlss.as_ref()).unwrap_or(&default_dlss);

    let effective_dlss = if is_overridden {
        managed.dlss.as_ref().unwrap_or(global_dlss).clone()
    } else {
        global_dlss.clone()
    };

    let expander = adw::ExpanderRow::builder().title("DLSS overrides").build();

    if managed.dlss != disk_managed.dlss {
        expander.add_css_class("modified-row");
    }

    let is_editable = is_global || is_overridden;

    // 1. DLSS Upgrade
    let upgrade_row = adw::ActionRow::builder().title("DLSS upgrade").build();
    let upgrade_switch = gtk4::Switch::builder()
        .active(effective_dlss.upgrade)
        .valign(gtk4::Align::Center)
        .sensitive(is_editable)
        .build();
    upgrade_row.add_suffix(&upgrade_switch);
    expander.add_row(&upgrade_row);

    // 2. DLSS Indicator
    let indicator_row = adw::ActionRow::builder().title("DLSS indicator").build();
    let indicator_switch = gtk4::Switch::builder()
        .active(effective_dlss.indicator)
        .valign(gtk4::Align::Center)
        .sensitive(is_editable)
        .build();
    indicator_row.add_suffix(&indicator_switch);
    expander.add_row(&indicator_row);

    // 3. Super resolution model
    let sr_row = adw::ActionRow::builder().title("Super resolution model").build();
    let (sr_dropdown, sr_keys) = create_preset_dropdown(
        crate::config::DLSS_SR_PRESETS,
        &effective_dlss.super_resolution,
        global_managed
            .and_then(|gm| gm.dlss.as_ref())
            .map(|d| d.super_resolution.as_str()),
    );
    sr_dropdown.set_sensitive(is_editable);
    sr_row.add_suffix(&sr_dropdown);
    expander.add_row(&sr_row);

    // 4. Ray reconstruction model
    let rr_row = adw::ActionRow::builder().title("Ray reconstruction model").build();
    let (rr_dropdown, rr_keys) = create_preset_dropdown(
        crate::config::DLSS_RR_PRESETS,
        &effective_dlss.ray_reconstruction,
        global_managed
            .and_then(|gm| gm.dlss.as_ref())
            .map(|d| d.ray_reconstruction.as_str()),
    );
    rr_dropdown.set_sensitive(is_editable);
    rr_row.add_suffix(&rr_dropdown);
    expander.add_row(&rr_row);

    // 5. Frame generation model (only if GPU supports it)
    let has_fg = crate::config::supports_dlss_frame_generation();
    let (fg_dropdown_opt, fg_keys_opt) = if has_fg {
        let fg_row = adw::ActionRow::builder().title("Frame generation model").build();
        let (fg_dropdown, fg_keys) = create_preset_dropdown(
            crate::config::DLSS_FG_PRESETS,
            &effective_dlss.frame_generation,
            global_managed
                .and_then(|gm| gm.dlss.as_ref())
                .map(|d| d.frame_generation.as_str()),
        );
        fg_dropdown.set_sensitive(is_editable);
        fg_row.add_suffix(&fg_dropdown);
        expander.add_row(&fg_row);
        (Some(fg_dropdown), Some(fg_keys))
    } else {
        (None, None)
    };

    let update_state = {
        let mgr = mgr.clone();
        let expander = expander.clone();
        let disk_dlss = disk_dlss.clone();
        let upgrade_switch = upgrade_switch.clone();
        let indicator_switch = indicator_switch.clone();
        let sr_dropdown = sr_dropdown.clone();
        let rr_dropdown = rr_dropdown.clone();
        let fg_dropdown_opt = fg_dropdown_opt.clone();
        let sr_keys = sr_keys.clone();
        let rr_keys = rr_keys.clone();
        let fg_keys_opt = fg_keys_opt.clone();

        move || {
            let sr_idx = sr_dropdown.selected() as usize;
            let sr_key = sr_keys.get(sr_idx).cloned().unwrap_or_default();

            let rr_idx = rr_dropdown.selected() as usize;
            let rr_key = rr_keys.get(rr_idx).cloned().unwrap_or_default();

            let fg_key = if let (Some(fg_dd), Some(fg_k)) = (&fg_dropdown_opt, &fg_keys_opt) {
                let fg_idx = fg_dd.selected() as usize;
                fg_k.get(fg_idx).cloned().unwrap_or_default()
            } else {
                String::new()
            };

            let new_settings = crate::config::DlssSettings {
                upgrade: upgrade_switch.is_active(),
                indicator: indicator_switch.is_active(),
                super_resolution: sr_key,
                ray_reconstruction: rr_key,
                frame_generation: fg_key,
            };

            if let Some(mf) = mgr.current_managed.borrow_mut().as_mut() {
                mf.dlss = Some(new_settings);
            }

            let cur_dlss = mgr.current_managed.borrow().as_ref().and_then(|mf| mf.dlss.clone());
            if cur_dlss != disk_dlss {
                expander.add_css_class("modified-row");
            } else {
                expander.remove_css_class("modified-row");
            }
            mgr.update_dirty_state();
        }
    };

    // Connect signals
    {
        let update_state = update_state.clone();
        upgrade_switch.connect_state_set(move |sw, _| {
            if !sw.is_sensitive() {
                return glib::Propagation::Proceed;
            }
            update_state();
            glib::Propagation::Proceed
        });
    }

    {
        let update_state = update_state.clone();
        indicator_switch.connect_state_set(move |sw, _| {
            if !sw.is_sensitive() {
                return glib::Propagation::Proceed;
            }
            update_state();
            glib::Propagation::Proceed
        });
    }

    {
        let update_state = update_state.clone();
        sr_dropdown.connect_selected_notify(move |combo| {
            if !combo.is_sensitive() {
                return;
            }
            update_state();
        });
    }

    {
        let update_state = update_state.clone();
        rr_dropdown.connect_selected_notify(move |combo| {
            if !combo.is_sensitive() {
                return;
            }
            update_state();
        });
    }

    if let Some(ref fg_dd) = fg_dropdown_opt {
        let update_state = update_state.clone();
        fg_dd.connect_selected_notify(move |combo| {
            if !combo.is_sensitive() {
                return;
            }
            update_state();
        });
    }

    if !is_global {
        let override_check = gtk4::CheckButton::builder()
            .active(is_overridden)
            .valign(gtk4::Align::Center)
            .tooltip_text("Override global configuration")
            .build();

        let upgrade_switch_c = upgrade_switch;
        let indicator_switch_c = indicator_switch;
        let sr_dropdown_c = sr_dropdown;
        let rr_dropdown_c = rr_dropdown;
        let fg_dd_c = fg_dropdown_opt;
        let sr_keys_c = sr_keys;
        let rr_keys_c = rr_keys;
        let fg_keys_c = fg_keys_opt;
        let update_state_c = update_state;
        let g_dlss = global_dlss.clone();
        let mgr_toggle = mgr.clone();
        let disk_dlss_c = disk_dlss;
        let expander_c = expander.clone();

        override_check.connect_toggled(move |btn| {
            let is_active = btn.is_active();
            upgrade_switch_c.set_sensitive(is_active);
            indicator_switch_c.set_sensitive(is_active);
            sr_dropdown_c.set_sensitive(is_active);
            rr_dropdown_c.set_sensitive(is_active);
            if let Some(ref fg_dd) = fg_dd_c {
                fg_dd.set_sensitive(is_active);
            }

            if is_active {
                update_state_c();
            } else {
                upgrade_switch_c.set_active(g_dlss.upgrade);
                indicator_switch_c.set_active(g_dlss.indicator);

                let g_sr_idx = sr_keys_c
                    .iter()
                    .position(|k| k == &g_dlss.super_resolution)
                    .unwrap_or(0);
                sr_dropdown_c.set_selected(g_sr_idx as u32);

                let g_rr_idx = rr_keys_c
                    .iter()
                    .position(|k| k == &g_dlss.ray_reconstruction)
                    .unwrap_or(0);
                rr_dropdown_c.set_selected(g_rr_idx as u32);

                if let (Some(fg_dd), Some(fg_k)) = (&fg_dd_c, &fg_keys_c) {
                    let g_fg_idx = fg_k.iter().position(|k| k == &g_dlss.frame_generation).unwrap_or(0);
                    fg_dd.set_selected(g_fg_idx as u32);
                }

                if let Some(mf) = mgr_toggle.current_managed.borrow_mut().as_mut() {
                    mf.dlss = None;
                }

                let cur_dlss = mgr_toggle
                    .current_managed
                    .borrow()
                    .as_ref()
                    .and_then(|mf| mf.dlss.clone());
                if cur_dlss != disk_dlss_c {
                    expander_c.add_css_class("modified-row");
                } else {
                    expander_c.remove_css_class("modified-row");
                }
                mgr_toggle.update_dirty_state();
            }
        });

        expander.add_prefix(&override_check);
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

        // Disabling an inherited global wrapper allows adding it again with custom config.
        game_mf.mangohud = FeatureState::Disabled;
        game_mf.gamescope = FeatureState::Enabled(String::new());
        assert_eq!(
            remaining_builtin_wrappers(&game_mf, Some(&global_mf), false),
            vec![BuiltinWrapper::MangoHud, BuiltinWrapper::DisableSmt]
        );

        // Once re-added as an override in game config, it is removed from the "+" menu again.
        game_mf.mangohud = FeatureState::Enabled("fps,cpu".into());
        assert_eq!(
            remaining_builtin_wrappers(&game_mf, Some(&global_mf), false),
            vec![BuiltinWrapper::DisableSmt]
        );
    }
}
