use gtk4::prelude::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvEntry {
    pub key: String,
    pub value: String,
    pub enabled: bool,
    pub is_custom: bool,
    pub comment_above: Option<String>,
}

impl EnvEntry {
    pub fn is_custom_entry(&self) -> bool {
        let k = self.key.trim();
        !k.to_ascii_uppercase().starts_with("NEUTRON_") && (self.is_custom || !ManagedFeatures::is_managed_key(k))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManagedCategory {
    Wrapper,
    ManagedConfig,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedEnvVar {
    pub key: String,
    pub value: String,
    pub source: String,
    pub category: ManagedCategory,
    pub from_game_override: bool,
}

fn is_valid_env_key(key: &str) -> bool {
    let mut chars = key.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() || first == '_' => {
            chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        }
        _ => false,
    }
}

fn parse_env_value(raw_val: &str) -> String {
    let mut val = raw_val.trim();
    if !val.starts_with('"') && !val.starts_with('\'') {
        if let Some((v, _)) = val.split_once('#') {
            val = v.trim();
        }
    }
    val.trim_matches(|c| c == '\'' || c == '"').to_string()
}

fn parse_disabled_env_line(trimmed: &str, in_custom_section: bool) -> Option<EnvEntry> {
    let after_hash = trimmed.strip_prefix('#')?;
    if after_hash.starts_with('#') {
        return None;
    }
    let candidate = after_hash.trim_start();
    let var_line = candidate.strip_prefix("export ").unwrap_or(candidate).trim_start();
    let (raw_key, raw_val) = var_line.split_once('=')?;
    if !is_valid_env_key(raw_key) || raw_key.starts_with("NEUTRON_") {
        return None;
    }
    if !in_custom_section && ManagedFeatures::is_managed_key(raw_key) {
        return None;
    }
    Some(EnvEntry {
        key: raw_key.to_string(),
        value: parse_env_value(raw_val),
        enabled: false,
        is_custom: true,
        comment_above: None,
    })
}

pub fn is_key_overridden_in_entries(entries: &[EnvEntry], global_key: &str) -> bool {
    let target = global_key.trim();
    if target.is_empty() {
        return false;
    }
    entries.iter().any(|e| e.enabled && e.key.trim() == target)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeatureState {
    Inherit,
    Enabled(String),
    Disabled,
}

impl FeatureState {
    pub fn is_enabled(&self) -> bool {
        matches!(self, FeatureState::Enabled(_))
    }

    pub fn extra_args(&self) -> &str {
        match self {
            FeatureState::Enabled(s) => s.as_str(),
            _ => "",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuVendor {
    Nvidia,
    Amd,
    Intel,
    Unknown,
}

impl GpuVendor {
    fn pci_vendor_id(self) -> Option<&'static str> {
        match self {
            GpuVendor::Nvidia => Some("0x10de"),
            GpuVendor::Amd => Some("0x1002"),
            GpuVendor::Intel => Some("0x8086"),
            GpuVendor::Unknown => None,
        }
    }
}

pub fn detect_gpu_vendor() -> GpuVendor {
    if let Ok(entries) = fs::read_dir("/sys/class/drm") {
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            let name = file_name.to_string_lossy();
            if name.starts_with("card") && name[4..].chars().all(|c| c.is_ascii_digit()) {
                let vendor_file = entry.path().join("device/vendor");
                if let Ok(content) = fs::read_to_string(vendor_file) {
                    let v = content.trim().to_lowercase();
                    if v == "0x10de" {
                        return GpuVendor::Nvidia;
                    } else if v == "0x1002" {
                        return GpuVendor::Amd;
                    } else if v == "0x8086" {
                        return GpuVendor::Intel;
                    }
                }
            }
        }
    }

    if is_command_available("nvidia-smi") {
        return GpuVendor::Nvidia;
    }

    GpuVendor::Unknown
}

fn normalize_hex_id(raw: &str) -> String {
    let trimmed = raw.trim().to_lowercase();
    if trimmed.starts_with("0x") {
        trimmed
    } else {
        format!("0x{trimmed}")
    }
}

fn find_drm_card_device(vendor: GpuVendor) -> Option<PathBuf> {
    let target_vendor = vendor.pci_vendor_id();
    let entries = std::fs::read_dir("/sys/class/drm").ok()?;
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let name = file_name.to_string_lossy();
        if !name.starts_with("card") || !name[4..].chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let dev_dir = entry.path().join("device");
        if let Some(tv) = target_vendor {
            let Ok(v) = std::fs::read_to_string(dev_dir.join("vendor")) else {
                continue;
            };
            if normalize_hex_id(&v) != tv {
                continue;
            }
        }
        return Some(dev_dir);
    }
    None
}

pub fn get_pci_device_id(vendor: GpuVendor) -> Option<String> {
    if let Some(dev_dir) = find_drm_card_device(vendor) {
        if let (Ok(v), Ok(d)) = (
            std::fs::read_to_string(dev_dir.join("vendor")),
            std::fs::read_to_string(dev_dir.join("device")),
        ) {
            return Some(format!("{}:{}", normalize_hex_id(&v), normalize_hex_id(&d)));
        }
    }

    if vendor == GpuVendor::Nvidia {
        if let Ok(output) = std::process::Command::new("nvidia-smi")
            .args(["--query-gpu=pci.device_id", "--format=csv,noheader"])
            .output()
        {
            if output.status.success() {
                let text = String::from_utf8_lossy(&output.stdout);
                if let Some(first_line) = text.lines().next() {
                    let id = first_line.trim().to_lowercase();
                    if id.starts_with("0x") && id.len() == 10 {
                        return Some(format!("0x{}:0x{}", &id[6..10], &id[2..6]));
                    }
                }
            }
        }
    }

    None
}

pub fn detect_gpu_vram_mb(vendor: GpuVendor) -> Option<u64> {
    if vendor == GpuVendor::Nvidia {
        if let Ok(output) = std::process::Command::new("nvidia-smi")
            .args(["--query-gpu=memory.total", "--format=csv,noheader,nounits"])
            .output()
        {
            if output.status.success() {
                let text = String::from_utf8_lossy(&output.stdout);
                if let Some(first_line) = text.lines().next() {
                    if let Ok(mb) = first_line.trim().parse::<u64>() {
                        if mb > 0 {
                            return Some(mb);
                        }
                    }
                }
            }
        }
    }

    if let Some(dev_dir) = find_drm_card_device(vendor) {
        if let Ok(bytes_str) = std::fs::read_to_string(dev_dir.join("mem_info_vram_total")) {
            if let Ok(bytes) = bytes_str.trim().parse::<u64>() {
                let mb = bytes / (1024 * 1024);
                if mb > 0 {
                    return Some(mb);
                }
            }
        }
    }

    None
}

pub fn compute_vram_envvars_with(
    mb_str: &str,
    total_vram_mb: Option<u64>,
    pci_device: Option<&str>,
) -> Vec<(&'static str, String)> {
    let digits: String = mb_str.chars().filter(|c| c.is_ascii_digit()).collect();
    let reserve_mb = digits.parse::<u64>().unwrap_or(0);
    if reserve_mb == 0 {
        return Vec::new();
    }

    let Some(total_mb) = total_vram_mb else {
        return Vec::new();
    };
    if reserve_mb >= total_mb {
        return Vec::new();
    }

    let Some(dev_str) = pci_device.filter(|s| !s.trim().is_empty()) else {
        return Vec::new();
    };

    let limit_mb = total_mb - reserve_mb;
    vec![
        ("VK_LOADER_LAYERS_ENABLE", "VK_LAYER_MESA_vram_report_limit".to_string()),
        ("VK_VRAM_REPORT_LIMIT_HEAP_SIZE", limit_mb.to_string()),
        ("VK_VRAM_REPORT_LIMIT_DEVICE_ID", dev_str.to_string()),
    ]
}

pub fn compute_vram_envvars(mb_str: &str, vendor: GpuVendor) -> Vec<(&'static str, String)> {
    static CACHED_GPU_INFO: std::sync::OnceLock<(Option<u64>, Option<String>)> = std::sync::OnceLock::new();
    let (total_vram_mb, pci_device) =
        CACHED_GPU_INFO.get_or_init(|| (detect_gpu_vram_mb(vendor), get_pci_device_id(vendor)));
    compute_vram_envvars_with(mb_str, *total_vram_mb, pci_device.as_deref())
}

pub fn compute_shader_cache_envvars(mb_str: &str, vendor: GpuVendor) -> Vec<(&'static str, String)> {
    let digits: String = mb_str.chars().filter(|c| c.is_ascii_digit()).collect();
    let mb = digits.parse::<u64>().unwrap_or(0);
    if mb == 0 {
        return match vendor {
            GpuVendor::Nvidia => {
                vec![("__GL_SHADER_DISK_CACHE", "0".to_string())]
            }
            GpuVendor::Amd | GpuVendor::Intel => {
                vec![("MESA_SHADER_CACHE_DISABLE", "true".to_string())]
            }
            GpuVendor::Unknown => {
                vec![
                    ("__GL_SHADER_DISK_CACHE", "0".to_string()),
                    ("MESA_SHADER_CACHE_DISABLE", "true".to_string()),
                ]
            }
        };
    }

    let bytes = mb.saturating_mul(1024 * 1024);
    match vendor {
        GpuVendor::Nvidia => {
            vec![
                ("__GL_SHADER_DISK_CACHE", "1".to_string()),
                ("__GL_SHADER_DISK_CACHE_SKIP_CLEANUP", "1".to_string()),
                ("__GL_SHADER_DISK_CACHE_SIZE", bytes.to_string()),
            ]
        }
        GpuVendor::Amd | GpuVendor::Intel => {
            vec![("MESA_SHADER_CACHE_MAX_SIZE", format!("{mb}M"))]
        }
        GpuVendor::Unknown => {
            vec![
                ("__GL_SHADER_DISK_CACHE_SIZE", bytes.to_string()),
                ("MESA_SHADER_CACHE_MAX_SIZE", format!("{mb}M")),
            ]
        }
    }
}

pub fn compute_managed_envvars_with<F>(
    global_mf: &ManagedFeatures,
    game_mf: Option<&ManagedFeatures>,
    vendor: GpuVendor,
    vram_fn: F,
    physical_cpus: &[usize],
) -> Vec<ManagedEnvVar>
where
    F: Fn(&str, GpuVendor) -> Vec<(&'static str, String)>,
{
    let mut vars = Vec::new();
    let is_game = game_mf.is_some();

    let push_var = |vars: &mut Vec<ManagedEnvVar>,
                    key: &str,
                    value: String,
                    label: &str,
                    category: ManagedCategory,
                    from_game: bool| {
        let source = if !is_game {
            label.to_string()
        } else if from_game {
            format!("{} (Game override)", label)
        } else {
            format!("{} (Global)", label)
        };
        vars.push(ManagedEnvVar {
            key: key.to_string(),
            value,
            source,
            category,
            from_game_override: from_game,
        });
    };

    // 1. MangoHud
    let (mangohud, mangohud_from_game) = match game_mf.map(|g| &g.mangohud) {
        Some(m) if !matches!(m, FeatureState::Inherit) => (m, true),
        _ => (&global_mf.mangohud, false),
    };
    if let FeatureState::Enabled(cfg) = mangohud {
        if !cfg.trim().is_empty() {
            push_var(
                &mut vars,
                "MANGOHUD_CONFIG",
                cfg.trim().to_string(),
                "MangoHud",
                ManagedCategory::Wrapper,
                mangohud_from_game,
            );
        }
    }

    // 2. GameScope
    let (gamescope, gamescope_from_game) = match game_mf.map(|g| &g.gamescope) {
        Some(m) if !matches!(m, FeatureState::Inherit) => (m, true),
        _ => (&global_mf.gamescope, false),
    };
    if gamescope.is_enabled() {
        push_var(
            &mut vars,
            "ENABLE_GAMESCOPE_WSI",
            "1".to_string(),
            "GameScope",
            ManagedCategory::Wrapper,
            gamescope_from_game,
        );
    }

    // 3. Disable SMT
    let (disable_smt, smt_from_game) = match game_mf.map(|g| &g.disable_smt) {
        Some(m) if !matches!(m, FeatureState::Inherit) => (m, true),
        _ => (&global_mf.disable_smt, false),
    };
    if disable_smt.is_enabled() && !physical_cpus.is_empty() {
        let count = physical_cpus.len();
        let cpus_str = physical_cpus
            .iter()
            .map(|c| c.to_string())
            .collect::<Vec<_>>()
            .join(",");
        push_var(
            &mut vars,
            "WINE_CPU_TOPOLOGY",
            format!("{}:{}", count, cpus_str),
            "Disable SMT",
            ManagedCategory::Wrapper,
            smt_from_game,
        );
    }

    // 4. Reserve VRAM headroom
    let (vram, vram_from_game) = match game_mf.map(|g| &g.reserve_vram) {
        Some(m) if !matches!(m, FeatureState::Inherit) => (m, true),
        _ => (&global_mf.reserve_vram, false),
    };
    if let FeatureState::Enabled(mb_str) = vram {
        for (k, v) in vram_fn(mb_str, vendor) {
            push_var(
                &mut vars,
                k,
                v,
                "Reserve VRAM headroom",
                ManagedCategory::ManagedConfig,
                vram_from_game,
            );
        }
    }

    // 5. Shader cache size
    let (shader, shader_from_game) = match game_mf.map(|g| &g.shader_cache_size) {
        Some(m) if !matches!(m, FeatureState::Inherit) => (m, true),
        _ => (&global_mf.shader_cache_size, false),
    };
    match shader {
        FeatureState::Enabled(mb_str) => {
            for (k, v) in compute_shader_cache_envvars(mb_str, vendor) {
                push_var(
                    &mut vars,
                    k,
                    v,
                    "Shader cache size",
                    ManagedCategory::ManagedConfig,
                    shader_from_game,
                );
            }
        }
        FeatureState::Disabled => {
            for (k, v) in compute_shader_cache_envvars("0", vendor) {
                push_var(
                    &mut vars,
                    k,
                    v,
                    "Shader cache size",
                    ManagedCategory::ManagedConfig,
                    shader_from_game,
                );
            }
        }
        FeatureState::Inherit => {}
    }

    // 6. DLSS overrides (each field can be overridden independently)
    let global_dlss = global_mf.dlss.as_ref();
    let game_dlss = game_mf.and_then(|g| g.dlss.as_ref());

    // Mutual-exclusion rule: never combine PROTON_ENABLE_NGX_UPDATER and PROTON_DLSS_UPGRADE.
    let (upgrade, upgrade_from_game) = match game_dlss.and_then(|d| d.upgrade) {
        Some(v) => (v, true),
        None => (
            global_dlss.and_then(|d| d.upgrade).unwrap_or(DlssUpgradeMode::Off),
            false,
        ),
    };
    match upgrade {
        DlssUpgradeMode::NgxUpdater => push_var(
            &mut vars,
            "PROTON_ENABLE_NGX_UPDATER",
            "1".to_string(),
            "DLSS overrides (DLSS upgrade)",
            ManagedCategory::ManagedConfig,
            upgrade_from_game,
        ),
        DlssUpgradeMode::ProtonUpgrade => push_var(
            &mut vars,
            "PROTON_DLSS_UPGRADE",
            "1".to_string(),
            "DLSS overrides (DLSS upgrade)",
            ManagedCategory::ManagedConfig,
            upgrade_from_game,
        ),
        DlssUpgradeMode::Off => {}
    }

    let (streamline_upgrade, streamline_from_game) = match game_dlss.and_then(|d| d.streamline_upgrade) {
        Some(v) => (v, true),
        None => (global_dlss.and_then(|d| d.streamline_upgrade).unwrap_or(false), false),
    };
    if streamline_upgrade {
        push_var(
            &mut vars,
            "PROTON_STREAMLINE_UPGRADE",
            "1".to_string(),
            "DLSS overrides (Streamline upgrade)",
            ManagedCategory::ManagedConfig,
            streamline_from_game,
        );
    }

    let (indicator, indicator_from_game) = match game_dlss.and_then(|d| d.indicator) {
        Some(v) => (v, true),
        None => (global_dlss.and_then(|d| d.indicator).unwrap_or(false), false),
    };
    if indicator {
        push_var(
            &mut vars,
            "DXVK_NVAPI_SET_NGX_DEBUG_OPTIONS",
            "DLSSIndicator=1024,DLSSGIndicator=2".to_string(),
            "DLSS overrides (DLSS indicator)",
            ManagedCategory::ManagedConfig,
            indicator_from_game,
        );
    }

    let mut fg_override_emitted = false;
    for (game_opt, global_opt, override_key, preset_key, label) in [
        (
            game_dlss.and_then(|d| d.super_resolution.as_deref()),
            global_dlss.and_then(|d| d.super_resolution.as_deref()),
            "DXVK_NVAPI_DRS_NGX_DLSS_SR_OVERRIDE",
            "DXVK_NVAPI_DRS_NGX_DLSS_SR_OVERRIDE_RENDER_PRESET_SELECTION",
            "DLSS overrides (Super Resolution)",
        ),
        (
            game_dlss.and_then(|d| d.ray_reconstruction.as_deref()),
            global_dlss.and_then(|d| d.ray_reconstruction.as_deref()),
            "DXVK_NVAPI_DRS_NGX_DLSS_RR_OVERRIDE",
            "DXVK_NVAPI_DRS_NGX_DLSS_RR_OVERRIDE_RENDER_PRESET_SELECTION",
            "DLSS overrides (Ray Reconstruction)",
        ),
        (
            game_dlss.and_then(|d| d.frame_generation.as_deref()),
            global_dlss.and_then(|d| d.frame_generation.as_deref()),
            "DXVK_NVAPI_DRS_NGX_DLSS_FG_OVERRIDE",
            "DXVK_NVAPI_DRS_NGX_DLSS_FG_OVERRIDE_RENDER_PRESET_SELECTION",
            "DLSS overrides (Frame Generation)",
        ),
    ] {
        let (preset, from_game) = match game_opt {
            Some(v) => (v, true),
            None => (global_opt.unwrap_or(""), false),
        };
        if !preset.is_empty() {
            if override_key == "DXVK_NVAPI_DRS_NGX_DLSS_FG_OVERRIDE" {
                fg_override_emitted = true;
            }
            push_var(
                &mut vars,
                override_key,
                "on".to_string(),
                label,
                ManagedCategory::ManagedConfig,
                from_game,
            );
            push_var(
                &mut vars,
                preset_key,
                preset.to_string(),
                label,
                ManagedCategory::ManagedConfig,
                from_game,
            );
        }
    }

    let (mfg, mfg_from_game) = match game_dlss.and_then(|d| d.multi_frame_generation.as_deref()) {
        Some(v) => (v, true),
        None => (
            global_dlss
                .and_then(|d| d.multi_frame_generation.as_deref())
                .unwrap_or(""),
            false,
        ),
    };
    if !mfg.is_empty() {
        if !fg_override_emitted {
            push_var(
                &mut vars,
                "DXVK_NVAPI_DRS_NGX_DLSS_FG_OVERRIDE",
                "on".to_string(),
                "DLSS overrides (Multi-Frame Generation)",
                ManagedCategory::ManagedConfig,
                mfg_from_game,
            );
        }
        push_var(
            &mut vars,
            "DXVK_NVAPI_DRS_NGX_DLSSG_MULTI_FRAME_COUNT",
            mfg.to_string(),
            "DLSS overrides (Multi-Frame Generation)",
            ManagedCategory::ManagedConfig,
            mfg_from_game,
        );
    }

    vars
}

pub fn compute_managed_envvars(global_mf: &ManagedFeatures, game_mf: Option<&ManagedFeatures>) -> Vec<ManagedEnvVar> {
    let vendor = detect_gpu_vendor();
    let physical_cpus = get_physical_cpu_ids();
    compute_managed_envvars_with(global_mf, game_mf, vendor, compute_vram_envvars, &physical_cpus)
}

pub fn compute_effective_envvars(app_id: &str) -> Vec<(String, String)> {
    compute_effective_envvars_from_dir(&get_config_dir(), app_id)
}

pub fn compute_effective_envvars_from_dir(config_dir: &Path, app_id: &str) -> Vec<(String, String)> {
    let trimmed = app_id.trim();
    let global_cfg = GameConfig::load_from_file(&config_dir.join("global.env")).ok();
    let game_cfg = if !trimmed.is_empty() && trimmed != "global" {
        GameConfig::load_from_file(&config_dir.join(format!("{}.env", trimmed))).ok()
    } else {
        None
    };

    let global_mf = global_cfg
        .as_ref()
        .map(|c| ManagedFeatures::extract(&c.entries, true))
        .unwrap_or_else(|| ManagedFeatures::extract(&[], true));
    let game_mf = game_cfg.as_ref().map(|c| ManagedFeatures::extract(&c.entries, false));
    let managed_vars = compute_managed_envvars(&global_mf, game_mf.as_ref());

    let mut env_map = std::collections::BTreeMap::<String, String>::new();

    // 1. Managed envvars inherited from global
    for m in managed_vars.iter().filter(|m| !m.from_game_override) {
        env_map.insert(m.key.clone(), m.value.clone());
    }

    // 2. Custom envvars from global.env (can override global managed envvars)
    if let Some(cfg) = &global_cfg {
        for entry in &cfg.entries {
            if !entry.enabled || !entry.is_custom_entry() {
                continue;
            }
            let k = entry.key.trim();
            if !k.is_empty() {
                env_map.insert(k.to_string(), entry.value.clone());
            }
        }
    }

    // 3. Managed envvars overridden per-game
    for m in managed_vars.iter().filter(|m| m.from_game_override) {
        env_map.insert(m.key.clone(), m.value.clone());
    }

    // 4. Custom envvars from game config (override global & managed envvars)
    if let Some(cfg) = &game_cfg {
        for entry in &cfg.entries {
            if !entry.enabled || !entry.is_custom_entry() {
                continue;
            }
            let k = entry.key.trim();
            if !k.is_empty() {
                env_map.insert(k.to_string(), entry.value.clone());
            }
        }
    }

    env_map.into_iter().collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DlssUpgradeMode {
    Off,
    NgxUpdater,
    ProtonUpgrade,
}

impl DlssUpgradeMode {
    pub fn as_key(&self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::NgxUpdater => "ngx",
            Self::ProtonUpgrade => "proton",
        }
    }

    pub fn from_key(key: &str) -> Self {
        match key {
            "ngx" => Self::NgxUpdater,
            "proton" => Self::ProtonUpgrade,
            _ => Self::Off,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DlssSettings {
    pub upgrade: Option<DlssUpgradeMode>,
    pub streamline_upgrade: Option<bool>,
    pub indicator: Option<bool>,
    pub super_resolution: Option<String>,
    pub ray_reconstruction: Option<String>,
    pub frame_generation: Option<String>,
    pub multi_frame_generation: Option<String>,
}

impl DlssSettings {
    pub fn is_empty(&self) -> bool {
        self.upgrade.is_none()
            && self.streamline_upgrade.is_none()
            && self.indicator.is_none()
            && self.super_resolution.is_none()
            && self.ray_reconstruction.is_none()
            && self.frame_generation.is_none()
            && self.multi_frame_generation.is_none()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DlssPresetOption {
    pub key: &'static str,
    pub title: &'static str,
    pub note: &'static str,
}

pub const DLSS_UPGRADE_OPTIONS: &[DlssPresetOption] = &[
    DlssPresetOption {
        key: "off",
        title: "Off",
        note: "Use game/Proton default",
    },
    DlssPresetOption {
        key: "ngx",
        title: "NGX Updater",
        note: "Driver OTA · official Proton, anti-cheat safe",
    },
    DlssPresetOption {
        key: "proton",
        title: "Proton DLSS Upgrade",
        note: "Wine DLL redirection · GE-Proton / CachyOS",
    },
];

pub const DLSS_SR_PRESETS: &[DlssPresetOption] = &[
    DlssPresetOption {
        key: "",
        title: "Default",
        note: "Game default selection",
    },
    DlssPresetOption {
        key: "render_preset_latest",
        title: "Preset Latest",
        note: "Recommended auto-selection",
    },
    DlssPresetOption {
        key: "render_preset_e",
        title: "Preset E",
        note: "CNN model",
    },
    DlssPresetOption {
        key: "render_preset_f",
        title: "Preset F",
        note: "DLAA / Ultra Quality modes",
    },
    DlssPresetOption {
        key: "render_preset_j",
        title: "Preset J",
        note: "CNN refined",
    },
    DlssPresetOption {
        key: "render_preset_k",
        title: "Preset K",
        note: "Transformer 1st gen (fast on RTX 20/30)",
    },
    DlssPresetOption {
        key: "render_preset_m",
        title: "Preset M",
        note: "Transformer 2nd gen (DLSS 4.5 FP8)",
    },
];

pub const DLSS_RR_PRESETS: &[DlssPresetOption] = &[
    DlssPresetOption {
        key: "",
        title: "Default",
        note: "Game default selection",
    },
    DlssPresetOption {
        key: "render_preset_latest",
        title: "Preset Latest",
        note: "Recommended auto-selection",
    },
    DlssPresetOption {
        key: "render_preset_d",
        title: "Preset D",
        note: "Transformer 1st gen (DLSS 3.5 baseline)",
    },
    DlssPresetOption {
        key: "render_preset_e",
        title: "Preset E",
        note: "Transformer refined (improved stability)",
    },
    DlssPresetOption {
        key: "render_preset_f",
        title: "Preset F",
        note: "Transformer 2nd gen (DLSS 4.5, minimal ghosting)",
    },
];

pub const DLSS_FG_PRESETS: &[DlssPresetOption] = &[
    DlssPresetOption {
        key: "",
        title: "Default",
        note: "Game default selection",
    },
    DlssPresetOption {
        key: "render_preset_latest",
        title: "Preset Latest",
        note: "Recommended auto-selection",
    },
    DlssPresetOption {
        key: "render_preset_a",
        title: "Preset A",
        note: "Standard frame generation",
    },
    DlssPresetOption {
        key: "render_preset_b",
        title: "Preset B",
        note: "Alternative frame generation",
    },
    DlssPresetOption {
        key: "render_preset_c",
        title: "Preset C",
        note: "Refined frame generation",
    },
    DlssPresetOption {
        key: "render_preset_d",
        title: "Preset D",
        note: "Transformer frame generation",
    },
];

pub const DLSS_MFG_PRESETS: &[DlssPresetOption] = &[
    DlssPresetOption {
        key: "",
        title: "Default",
        note: "Application controlled",
    },
    DlssPresetOption {
        key: "1",
        title: "2x",
        note: "1 extra generated frame (RTX 50+)",
    },
    DlssPresetOption {
        key: "2",
        title: "3x",
        note: "2 extra generated frames (RTX 50+)",
    },
    DlssPresetOption {
        key: "3",
        title: "4x",
        note: "3 extra generated frames (RTX 50+)",
    },
];

pub fn get_nvidia_gpu_model() -> Option<String> {
    // 1. Check /proc/driver/nvidia/gpus/*/information
    if let Ok(entries) = fs::read_dir("/proc/driver/nvidia/gpus") {
        for entry in entries.flatten() {
            let info = entry.path().join("information");
            if let Ok(content) = fs::read_to_string(info) {
                for line in content.lines() {
                    let trimmed = line.trim();
                    if trimmed.starts_with("Model:") {
                        let model = trimmed.strip_prefix("Model:").unwrap_or("").trim();
                        if !model.is_empty() {
                            return Some(model.to_string());
                        }
                    }
                }
            }
        }
    }

    // 2. Query nvidia-smi if available
    if let Ok(output) = std::process::Command::new("nvidia-smi")
        .args(["--query-gpu=name", "--format=csv,noheader"])
        .output()
    {
        if output.status.success() {
            let name = String::from_utf8_lossy(&output.stdout);
            if let Some(first_line) = name.lines().next() {
                let trimmed = first_line.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
        }
    }

    None
}

pub fn is_dlss_capable_model(model: &str) -> bool {
    let lower = model.to_lowercase();
    lower.contains("rtx")
        || lower.contains("titan v")
        || lower.contains("titan rtx")
        || lower.contains("ada generation")
        || lower.contains("blackwell")
}

pub fn supports_dlss() -> bool {
    let vendor = detect_gpu_vendor();
    if vendor != GpuVendor::Nvidia {
        return false;
    }

    if let Some(model) = get_nvidia_gpu_model() {
        return is_dlss_capable_model(&model);
    }

    // Fallback: If Nvidia vendor was detected but model couldn't be parsed, default to true
    true
}

pub fn supports_dlss_frame_generation() -> bool {
    if let Some(model) = get_nvidia_gpu_model() {
        return is_frame_generation_capable_model(&model);
    }
    false
}

pub fn is_frame_generation_capable_model(model: &str) -> bool {
    let lower = model.to_lowercase();
    lower.contains("rtx 40")
        || lower.contains("rtx 50")
        || lower.contains("rtx 60")
        || lower.contains("ada generation")
        || lower.contains("blackwell")
}

pub fn supports_dlss_multi_frame_generation() -> bool {
    if let Some(model) = get_nvidia_gpu_model() {
        return is_multi_frame_generation_capable_model(&model);
    }
    false
}

pub fn is_multi_frame_generation_capable_model(model: &str) -> bool {
    let lower = model.to_lowercase();
    lower.contains("rtx 50") || lower.contains("rtx 60") || lower.contains("blackwell")
}

pub fn parse_cpu_list_string(content: &str) -> Vec<usize> {
    let trimmed = content.trim();
    let list_part = match trimmed.split_once(':') {
        Some((prefix, rest)) if prefix.trim().is_empty() || prefix.trim().chars().all(|c| c.is_ascii_digit()) => {
            rest.trim()
        }
        _ => trimmed,
    };

    let mut cpus = Vec::new();
    for part in list_part.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some((start_str, end_str)) = part.split_once('-') {
            if let (Ok(start), Ok(end)) = (start_str.trim().parse::<usize>(), end_str.trim().parse::<usize>()) {
                for id in start..=end {
                    cpus.push(id);
                }
            }
        } else if let Ok(id) = part.parse::<usize>() {
            cpus.push(id);
        }
    }
    cpus.sort_unstable();
    cpus.dedup();
    cpus
}

pub fn get_physical_cpu_ids() -> Vec<usize> {
    let mut primary_threads = std::collections::BTreeSet::new();
    let cpu_base = Path::new("/sys/devices/system/cpu");
    if let Ok(entries) = fs::read_dir(cpu_base) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if name_str.starts_with("cpu") && name_str[3..].chars().all(|c| c.is_ascii_digit()) {
                let topo_dir = entry.path().join("topology");
                let siblings_file = topo_dir.join("thread_siblings_list");
                let core_cpus_file = topo_dir.join("core_cpus_list");
                let file_to_read = if siblings_file.is_file() {
                    Some(siblings_file)
                } else if core_cpus_file.is_file() {
                    Some(core_cpus_file)
                } else {
                    None
                };
                if let Some(path) = file_to_read {
                    if let Ok(content) = fs::read_to_string(path) {
                        let cpus = parse_cpu_list_string(&content);
                        if let Some(&first) = cpus.first() {
                            primary_threads.insert(first);
                        }
                    }
                }
            }
        }
    }
    primary_threads.into_iter().collect()
}

pub fn get_total_cpu_count() -> usize {
    let cpu_base = Path::new("/sys/devices/system/cpu");
    let mut count = 0;
    if let Ok(entries) = fs::read_dir(cpu_base) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if name_str.starts_with("cpu") && name_str[3..].chars().all(|c| c.is_ascii_digit()) {
                count += 1;
            }
        }
    }
    if count > 0 {
        count
    } else {
        std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1)
    }
}

pub fn get_physical_cpu_count() -> usize {
    let ids = get_physical_cpu_ids();
    if !ids.is_empty() {
        ids.len()
    } else {
        get_total_cpu_count()
    }
}

pub fn is_smt_supported_and_active() -> bool {
    if let Ok(control) = fs::read_to_string("/sys/devices/system/cpu/smt/control") {
        let trimmed = control.trim();
        if trimmed == "off" || trimmed == "notsupported" || trimmed == "notimplemented" {
            return false;
        }
    }
    let total = get_total_cpu_count();
    let phys = get_physical_cpu_ids().len();
    phys > 0 && total > phys
}

pub fn format_cpu_ranges(cpus: &[usize]) -> String {
    if cpus.is_empty() {
        return String::new();
    }
    let mut sorted = cpus.to_vec();
    sorted.sort_unstable();
    sorted.dedup();

    let mut ranges = Vec::new();
    let mut start = sorted[0];
    let mut prev = start;

    for &c in &sorted[1..] {
        if c == prev + 1 {
            prev = c;
        } else {
            if start == prev {
                ranges.push(start.to_string());
            } else if prev == start + 1 {
                ranges.push(format!("{},{}", start, prev));
            } else {
                ranges.push(format!("{}-{}", start, prev));
            }
            start = c;
            prev = c;
        }
    }

    if start == prev {
        ranges.push(start.to_string());
    } else if prev == start + 1 {
        ranges.push(format!("{},{}", start, prev));
    } else {
        ranges.push(format!("{}-{}", start, prev));
    }

    ranges.join(",")
}

pub fn get_physical_cpu_cores_arg() -> String {
    let ids = get_physical_cpu_ids();
    format_cpu_ranges(&ids)
}

pub fn sanitize_wrapper_name(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_underscore = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_underscore = false;
        } else if (ch == '_' || ch == '-' || ch.is_ascii_whitespace()) && !out.is_empty() && !prev_underscore {
            out.push('_');
            prev_underscore = true;
        }
    }
    while out.ends_with('_') {
        out.pop();
    }
    out
}

pub fn is_reserved_wrapper_name(name: &str) -> bool {
    matches!(
        sanitize_wrapper_name(name).as_str(),
        "gamemode" | "mangohud" | "gamescope" | "disable_smt" | "wrappers"
    )
}

pub fn derive_wrapper_name_from_command(cmd: &str) -> String {
    for part in cmd.split_whitespace() {
        if part == "env" || part == "%command%" {
            continue;
        }
        if let Some((k, _)) = part.split_once('=') {
            if !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                continue;
            }
        }
        let base = part.rsplit('/').next().unwrap_or(part);
        let sanitized = sanitize_wrapper_name(base);
        if !sanitized.is_empty() && !is_reserved_wrapper_name(&sanitized) {
            return sanitized;
        }
    }
    "custom".to_string()
}

fn extract_builtin_wrapper_args(raw: &str, bin: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case(bin)
        || trimmed.eq_ignore_ascii_case(&format!("{bin} %command%"))
        || trimmed.eq_ignore_ascii_case(&format!("{bin} -- %command%"))
    {
        return String::new();
    }
    let prefix = format!("{bin} ");
    if trimmed.len() >= prefix.len() && trimmed[..prefix.len()].eq_ignore_ascii_case(&prefix) {
        let rest = trimmed[prefix.len()..].trim();
        if let Some(mid) = rest.strip_suffix("-- %command%") {
            return mid.trim().to_string();
        }
        if let Some(mid) = rest.strip_suffix("%command%") {
            return mid.trim().to_string();
        }
    }
    trimmed.to_string()
}

fn format_builtin_wrapper_template(args: &str, bin: &str, with_double_dash: bool) -> String {
    let trimmed = args.trim();
    if trimmed.contains("%command%") {
        trimmed.to_string()
    } else if with_double_dash {
        format!("{bin} {trimmed} -- %command%")
    } else {
        format!("{bin} {trimmed} %command%")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomWrapper {
    pub name: String,
    pub template: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WrapperToken {
    GameMode,
    MangoHud,
    GameScope,
    DisableSmt,
    Custom(String),
}

impl WrapperToken {
    pub fn as_str(&self) -> String {
        match self {
            WrapperToken::GameMode => "gamemode".to_string(),
            WrapperToken::MangoHud => "mangohud".to_string(),
            WrapperToken::GameScope => "gamescope".to_string(),
            WrapperToken::DisableSmt => "disable_smt".to_string(),
            WrapperToken::Custom(name) => name.clone(),
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        let t = s.trim();
        if t.is_empty() {
            return None;
        }
        let lower = t.to_ascii_lowercase();
        match lower.as_str() {
            "gamemode" => Some(WrapperToken::GameMode),
            "mangohud" => Some(WrapperToken::MangoHud),
            "gamescope" => Some(WrapperToken::GameScope),
            "disable_smt" | "disable-smt" => Some(WrapperToken::DisableSmt),
            _ => {
                let norm = sanitize_wrapper_name(&lower);
                if norm.is_empty() || norm == "wrappers" {
                    None
                } else {
                    Some(WrapperToken::Custom(norm))
                }
            }
        }
    }
}

struct ParsedWrappersList {
    placed: Vec<WrapperToken>,
    repositioned: Vec<WrapperToken>,
    added: Vec<WrapperToken>,
    disabled: Vec<WrapperToken>,
}

fn parse_wrappers_list(raw: &str) -> ParsedWrappersList {
    let mut out = ParsedWrappersList {
        placed: Vec::new(),
        repositioned: Vec::new(),
        added: Vec::new(),
        disabled: Vec::new(),
    };
    for part in raw.split(',') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('-').or_else(|| trimmed.strip_prefix('!')) {
            if let Some(tok) = WrapperToken::parse(rest) {
                if !out.disabled.contains(&tok) {
                    out.disabled.push(tok);
                }
            }
        } else if let Some(rest) = trimmed.strip_prefix('+') {
            if let Some(tok) = WrapperToken::parse(rest) {
                if !out.placed.contains(&tok) {
                    out.placed.push(tok.clone());
                }
                if !out.repositioned.contains(&tok) {
                    out.repositioned.push(tok);
                }
            }
        } else if let Some(tok) = WrapperToken::parse(trimmed) {
            if !out.placed.contains(&tok) {
                out.placed.push(tok.clone());
            }
            if !out.added.contains(&tok) {
                out.added.push(tok);
            }
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedFeatures {
    pub proton_version: Option<String>,
    pub gamemode: FeatureState,
    pub gamescope: FeatureState,
    pub mangohud: FeatureState,
    pub disable_smt: FeatureState,
    pub custom_wrappers: Vec<CustomWrapper>,
    pub disabled_custom_wrappers: Vec<String>,
    pub wrapper_order: Vec<WrapperToken>,
    pub repositioned_wrappers: Vec<WrapperToken>,
    pub added_wrappers: Vec<WrapperToken>,
    pub reserve_vram: FeatureState,
    pub shader_cache_size: FeatureState,
    pub launcher_timeout: Option<String>,
    pub dlss: Option<DlssSettings>,
}

fn extract_indexed_values(entries: &[EnvEntry], prefix: &str) -> Vec<String> {
    let mut indexed: Vec<(usize, String)> = entries
        .iter()
        .filter(|e| !e.is_custom && e.enabled)
        .filter_map(|e| {
            let suffix = e.key.strip_prefix(prefix)?;
            let idx = suffix.parse::<usize>().ok()?;
            let val = e.value.trim();
            if val.is_empty() {
                None
            } else {
                Some((idx, val.to_string()))
            }
        })
        .collect();
    indexed.sort_by_key(|(idx, _)| *idx);
    indexed.into_iter().map(|(_, v)| v).collect()
}

pub fn resolve_effective_wrapper_order(
    global_mf: Option<&ManagedFeatures>,
    game_mf: Option<&ManagedFeatures>,
) -> Vec<WrapperToken> {
    let global_order = global_mf.map(|g| g.normalized_wrapper_order()).unwrap_or_default();
    let Some(gm) = game_mf else {
        return global_order;
    };

    let mut placed: Vec<WrapperToken> = Vec::new();
    for tok in &gm.wrapper_order {
        if gm.is_token_disabled(tok) || placed.contains(tok) {
            continue;
        }
        if gm.is_token_active(tok) || global_order.contains(tok) {
            placed.push(tok.clone());
        }
    }
    for tok in gm.default_wrapper_order() {
        if !gm.is_token_disabled(&tok) && !global_order.contains(&tok) && !placed.contains(&tok) {
            placed.push(tok);
        }
    }

    let mut out: Vec<WrapperToken> = global_order
        .into_iter()
        .filter(|t| !gm.is_token_disabled(t) && !placed.contains(t))
        .collect();
    out.extend(placed);
    out
}

pub fn compute_effective_custom_wrappers(
    global_mf: Option<&ManagedFeatures>,
    game_mf: Option<&ManagedFeatures>,
) -> Vec<String> {
    let disabled_names: Vec<String> = game_mf
        .map(|g| {
            g.disabled_custom_wrappers
                .iter()
                .map(|s| sanitize_wrapper_name(s))
                .collect()
        })
        .unwrap_or_default();
    let game_names: Vec<String> = game_mf
        .map(|g| {
            g.custom_wrappers
                .iter()
                .map(|w| sanitize_wrapper_name(&w.name))
                .collect()
        })
        .unwrap_or_default();

    let mut wrappers = Vec::new();
    if let Some(gm) = global_mf {
        for cw in &gm.custom_wrappers {
            let trimmed = cw.template.trim();
            let norm = sanitize_wrapper_name(&cw.name);
            if !trimmed.is_empty() && !disabled_names.contains(&norm) && !game_names.contains(&norm) {
                wrappers.push(trimmed.to_string());
            }
        }
    }
    if let Some(gm) = game_mf {
        for cw in &gm.custom_wrappers {
            let trimmed = cw.template.trim();
            if !trimmed.is_empty() {
                wrappers.push(trimmed.to_string());
            }
        }
    }
    wrappers
}

impl ManagedFeatures {
    pub fn extract(entries: &[EnvEntry], is_global: bool) -> Self {
        let get = |key: &str| -> Option<String> {
            entries
                .iter()
                .rev()
                .find(|e| !e.is_custom && e.enabled && e.key.eq_ignore_ascii_case(key))
                .map(|e| e.value.clone())
        };

        // Collect all NEUTRON_WRAPPER_<NAME> definitions (case-insensitive) preserving order
        let mut custom_defs_ordered: Vec<(String, String)> = Vec::new();
        for e in entries {
            if e.is_custom || !e.enabled {
                continue;
            }
            let upper = e.key.trim().to_ascii_uppercase();
            if let Some(suffix) = upper.strip_prefix("NEUTRON_WRAPPER_") {
                if suffix == "ORDER" || suffix.is_empty() {
                    continue;
                }
                let norm = sanitize_wrapper_name(suffix);
                if !norm.is_empty() && !is_reserved_wrapper_name(&norm) {
                    if let Some(existing) = custom_defs_ordered.iter_mut().find(|(k, _)| k == &norm) {
                        existing.1 = e.value.trim().to_string();
                    } else {
                        custom_defs_ordered.push((norm, e.value.trim().to_string()));
                    }
                }
            }
        }
        let custom_defs: std::collections::HashMap<String, String> = custom_defs_ordered.iter().cloned().collect();

        let wrappers_raw = get("NEUTRON_WRAPPERS");
        let has_wrappers = wrappers_raw.is_some();
        let parsed_wrappers = wrappers_raw.as_deref().map(parse_wrappers_list);

        // Legacy fallback: NEUTRON_WRAPPER_ORDER if NEUTRON_WRAPPERS is absent
        let legacy_order_raw = if has_wrappers {
            None
        } else {
            get("NEUTRON_WRAPPER_ORDER")
        };
        let has_legacy_order = legacy_order_raw.is_some();
        let legacy_order: Vec<String> = legacy_order_raw
            .as_deref()
            .map(|raw| raw.split(',').map(|s| s.trim().to_string()).collect())
            .unwrap_or_default();

        let in_added_list = |tok: &WrapperToken, legacy_key: &str| -> bool {
            if let Some(ref p) = parsed_wrappers {
                if is_global {
                    p.placed.contains(tok)
                } else {
                    p.added.contains(tok)
                }
            } else {
                legacy_order.iter().any(|s| s.eq_ignore_ascii_case(legacy_key))
            }
        };
        let in_disabled_list = |tok: &WrapperToken| -> bool {
            !is_global && parsed_wrappers.as_ref().is_some_and(|p| p.disabled.contains(tok))
        };

        let proton_version = get("NEUTRON_USE_PROTON").or_else(|| get("PROTON_VERSION")).or_else(|| {
            if is_global {
                Some("proton-cachyos-slr".to_string())
            } else {
                None
            }
        });

        let gamemode = {
            let def = get("NEUTRON_WRAPPER_GAMEMODE").map(|s| extract_builtin_wrapper_args(&s, "gamemoderun"));
            let legacy_v = get("NEUTRON_USE_GAMEMODE")
                .or_else(|| get("NEUTRON_GAMEMODE"))
                .or_else(|| get("GAMEMODERUN"));
            if in_disabled_list(&WrapperToken::GameMode) || legacy_v.as_deref() == Some("0") {
                FeatureState::Disabled
            } else if is_global {
                if has_wrappers || has_legacy_order {
                    if in_added_list(&WrapperToken::GameMode, "gamemode") {
                        let args = def.unwrap_or_else(|| match legacy_v {
                            Some(s) if s != "1" && !s.trim().is_empty() => s,
                            _ => String::new(),
                        });
                        FeatureState::Enabled(args)
                    } else {
                        FeatureState::Disabled
                    }
                } else if let Some(args) = def {
                    FeatureState::Enabled(args)
                } else if let Some(v) = legacy_v {
                    if v == "1" || v.is_empty() {
                        FeatureState::Enabled("".to_string())
                    } else {
                        FeatureState::Enabled(v)
                    }
                } else {
                    FeatureState::Enabled("".to_string())
                }
            } else if in_added_list(&WrapperToken::GameMode, "gamemode") {
                let args = def.unwrap_or_else(|| match legacy_v {
                    Some(s) if s != "1" && !s.trim().is_empty() => s,
                    _ => String::new(),
                });
                FeatureState::Enabled(args)
            } else if let Some(args) = def {
                FeatureState::Enabled(args)
            } else if let Some(v) = legacy_v {
                if v == "1" || v.is_empty() {
                    FeatureState::Enabled("".to_string())
                } else {
                    FeatureState::Enabled(v)
                }
            } else {
                FeatureState::Inherit
            }
        };

        let gamescope = {
            let def = get("NEUTRON_WRAPPER_GAMESCOPE").map(|s| extract_builtin_wrapper_args(&s, "gamescope"));
            let legacy_v = get("NEUTRON_USE_GAMESCOPE").or_else(|| get("NEUTRON_GAMESCOPE"));
            if in_disabled_list(&WrapperToken::GameScope) || legacy_v.as_deref() == Some("0") {
                FeatureState::Disabled
            } else if is_global {
                if has_wrappers || has_legacy_order {
                    if in_added_list(&WrapperToken::GameScope, "gamescope") {
                        let args = def.unwrap_or_else(|| match legacy_v {
                            Some(s) if s != "1" && !s.trim().is_empty() => s,
                            _ => String::new(),
                        });
                        FeatureState::Enabled(args)
                    } else {
                        FeatureState::Disabled
                    }
                } else if let Some(args) = def {
                    FeatureState::Enabled(args)
                } else if let Some(v) = legacy_v {
                    if v == "1" || v.is_empty() {
                        FeatureState::Enabled("".to_string())
                    } else {
                        FeatureState::Enabled(v)
                    }
                } else {
                    FeatureState::Disabled
                }
            } else if in_added_list(&WrapperToken::GameScope, "gamescope") {
                let args = def.unwrap_or_else(|| match legacy_v {
                    Some(s) if s != "1" && !s.trim().is_empty() => s,
                    _ => String::new(),
                });
                FeatureState::Enabled(args)
            } else if let Some(args) = def {
                FeatureState::Enabled(args)
            } else if let Some(v) = legacy_v {
                if v == "1" || v.is_empty() {
                    FeatureState::Enabled("".to_string())
                } else {
                    FeatureState::Enabled(v)
                }
            } else {
                FeatureState::Inherit
            }
        };

        let mangohud = {
            let legacy_v = get("MANGOHUD");
            let cfg_opt = get("MANGOHUD_CONFIG");
            if in_disabled_list(&WrapperToken::MangoHud) || legacy_v.as_deref() == Some("0") {
                FeatureState::Disabled
            } else if is_global {
                if has_wrappers || has_legacy_order {
                    if in_added_list(&WrapperToken::MangoHud, "mangohud") {
                        FeatureState::Enabled(cfg_opt.unwrap_or_default())
                    } else {
                        FeatureState::Disabled
                    }
                } else if legacy_v.is_some() {
                    FeatureState::Enabled(cfg_opt.unwrap_or_default())
                } else {
                    FeatureState::Disabled
                }
            } else if in_added_list(&WrapperToken::MangoHud, "mangohud") || legacy_v.is_some() {
                FeatureState::Enabled(cfg_opt.unwrap_or_default())
            } else if let Some(cfg) = cfg_opt {
                FeatureState::Enabled(cfg)
            } else {
                FeatureState::Inherit
            }
        };

        let disable_smt = {
            let legacy_v = get("NEUTRON_DISABLE_SMT");
            if in_disabled_list(&WrapperToken::DisableSmt) || legacy_v.as_deref() == Some("0") {
                FeatureState::Disabled
            } else if is_global {
                if has_wrappers || has_legacy_order {
                    if in_added_list(&WrapperToken::DisableSmt, "disable_smt") {
                        FeatureState::Enabled(String::new())
                    } else {
                        FeatureState::Disabled
                    }
                } else if legacy_v.is_some() {
                    FeatureState::Enabled(String::new())
                } else if let Some(v) = get("NEUTRON_SMT") {
                    if v == "0" {
                        FeatureState::Enabled(String::new())
                    } else {
                        FeatureState::Disabled
                    }
                } else if let Some(v) = get("WINE_CPU_TOPOLOGY") {
                    let trimmed = v.trim();
                    if trimmed.is_empty() || trimmed == "0" {
                        FeatureState::Disabled
                    } else {
                        FeatureState::Enabled(String::new())
                    }
                } else {
                    FeatureState::Disabled
                }
            } else if in_added_list(&WrapperToken::DisableSmt, "disable_smt") || legacy_v.is_some() {
                FeatureState::Enabled(String::new())
            } else if let Some(v) = get("NEUTRON_SMT") {
                if v == "0" {
                    FeatureState::Enabled(String::new())
                } else {
                    FeatureState::Disabled
                }
            } else if let Some(v) = get("WINE_CPU_TOPOLOGY") {
                let trimmed = v.trim();
                if trimmed.is_empty() || trimmed == "0" {
                    FeatureState::Disabled
                } else {
                    FeatureState::Enabled(String::new())
                }
            } else {
                FeatureState::Inherit
            }
        };

        let reserve_vram = if let Some(v) = get("NEUTRON_RESERVE_VRAM") {
            if v == "0" {
                FeatureState::Disabled
            } else {
                FeatureState::Enabled(v)
            }
        } else if is_global {
            FeatureState::Disabled
        } else {
            FeatureState::Inherit
        };

        let shader_cache_size = if let Some(v) = get("NEUTRON_SHADER_CACHE_SIZE") {
            if v == "0" {
                FeatureState::Disabled
            } else {
                FeatureState::Enabled(v)
            }
        } else if let Some(gl_size) = get("__GL_SHADER_DISK_CACHE_SIZE") {
            if get("__GL_SHADER_DISK_CACHE").as_deref() == Some("0") {
                FeatureState::Disabled
            } else if let Ok(bytes) = gl_size.parse::<u64>() {
                let mib = bytes / (1024 * 1024);
                FeatureState::Enabled(mib.to_string())
            } else {
                FeatureState::Enabled("10240".to_string())
            }
        } else if let Some(mesa_size) = get("MESA_SHADER_CACHE_MAX_SIZE") {
            if get("MESA_SHADER_CACHE_DISABLE").as_deref() == Some("true") {
                FeatureState::Disabled
            } else if let Some(stripped) = mesa_size.strip_suffix(['g', 'G']) {
                if let Ok(gib) = stripped.parse::<u64>() {
                    FeatureState::Enabled((gib * 1024).to_string())
                } else {
                    FeatureState::Enabled("10240".to_string())
                }
            } else if let Some(stripped) = mesa_size.strip_suffix(['m', 'M']) {
                FeatureState::Enabled(stripped.to_string())
            } else if let Ok(val) = mesa_size.parse::<u64>() {
                FeatureState::Enabled((val / (1024 * 1024)).to_string())
            } else {
                FeatureState::Enabled("10240".to_string())
            }
        } else if is_global {
            FeatureState::Enabled("10240".to_string())
        } else {
            FeatureState::Inherit
        };

        let launcher_timeout = if is_global {
            get("NEUTRON_LAUNCHER_TIMEOUT").or_else(|| Some("2".to_string()))
        } else {
            None
        };

        let has_any_dlss_key = entries.iter().any(|e| {
            !e.is_custom
                && e.enabled
                && matches!(
                    e.key.as_str(),
                    "PROTON_DLSS_UPGRADE"
                        | "PROTON_ENABLE_NGX_UPDATER"
                        | "PROTON_STREAMLINE_UPGRADE"
                        | "DXVK_NVAPI_SET_NGX_DEBUG_OPTIONS"
                        | "DXVK_NVAPI_DRS_NGX_DLSS_SR_OVERRIDE"
                        | "DXVK_NVAPI_DRS_NGX_DLSS_SR_OVERRIDE_RENDER_PRESET_SELECTION"
                        | "DXVK_NVAPI_DRS_NGX_DLSS_RR_OVERRIDE"
                        | "DXVK_NVAPI_DRS_NGX_DLSS_RR_OVERRIDE_RENDER_PRESET_SELECTION"
                        | "DXVK_NVAPI_DRS_NGX_DLSS_FG_OVERRIDE"
                        | "DXVK_NVAPI_DRS_NGX_DLSS_FG_OVERRIDE_RENDER_PRESET_SELECTION"
                        | "DXVK_NVAPI_DRS_NGX_DLSSG_MULTI_FRAME_COUNT"
                )
        });

        let dlss = if is_global || has_any_dlss_key {
            let proton_dlss = get("PROTON_DLSS_UPGRADE");
            let ngx_updater = get("PROTON_ENABLE_NGX_UPDATER");
            let upgrade = if proton_dlss.as_deref() == Some("1") {
                Some(DlssUpgradeMode::ProtonUpgrade)
            } else if ngx_updater.as_deref() == Some("1") {
                Some(DlssUpgradeMode::NgxUpdater)
            } else if !is_global
                && (matches!(proton_dlss.as_deref(), Some("0") | Some("off"))
                    || matches!(ngx_updater.as_deref(), Some("0") | Some("off")))
            {
                Some(DlssUpgradeMode::Off)
            } else {
                None
            };
            let streamline_upgrade = match get("PROTON_STREAMLINE_UPGRADE").as_deref() {
                Some("1") => Some(true),
                Some("0") | Some("off") if !is_global => Some(false),
                _ => None,
            };
            let indicator = match get("DXVK_NVAPI_SET_NGX_DEBUG_OPTIONS") {
                Some(s) if s.contains("DLSSIndicator=1024") => Some(true),
                Some(s) if (s == "0" || s.eq_ignore_ascii_case("off")) && !is_global => Some(false),
                _ => None,
            };
            let extract_model = |override_key: &str, preset_key: &str| -> Option<String> {
                if let Some(p) = get(preset_key) {
                    if !p.trim().is_empty() {
                        return Some(p);
                    }
                }
                if !is_global {
                    if let Some(o) = get(override_key) {
                        if o.eq_ignore_ascii_case("off") || o == "0" {
                            return Some(String::new());
                        }
                    }
                }
                None
            };
            let super_resolution = extract_model(
                "DXVK_NVAPI_DRS_NGX_DLSS_SR_OVERRIDE",
                "DXVK_NVAPI_DRS_NGX_DLSS_SR_OVERRIDE_RENDER_PRESET_SELECTION",
            );
            let ray_reconstruction = extract_model(
                "DXVK_NVAPI_DRS_NGX_DLSS_RR_OVERRIDE",
                "DXVK_NVAPI_DRS_NGX_DLSS_RR_OVERRIDE_RENDER_PRESET_SELECTION",
            );
            let frame_generation = extract_model(
                "DXVK_NVAPI_DRS_NGX_DLSS_FG_OVERRIDE",
                "DXVK_NVAPI_DRS_NGX_DLSS_FG_OVERRIDE_RENDER_PRESET_SELECTION",
            );
            let multi_frame_generation = match get("DXVK_NVAPI_DRS_NGX_DLSSG_MULTI_FRAME_COUNT").as_deref() {
                Some("0") | Some("off") if !is_global => Some(String::new()),
                Some(v) if !v.trim().is_empty() && v != "0" && !v.eq_ignore_ascii_case("off") => {
                    Some(v.trim().to_string())
                }
                _ => None,
            };
            Some(DlssSettings {
                upgrade,
                streamline_upgrade,
                indicator,
                super_resolution,
                ray_reconstruction,
                frame_generation,
                multi_frame_generation,
            })
        } else {
            None
        };

        let mut custom_wrappers: Vec<CustomWrapper> = Vec::new();
        let mut wrapper_order: Vec<WrapperToken> = Vec::new();
        let mut repositioned_wrappers: Vec<WrapperToken> = Vec::new();
        let mut added_wrappers: Vec<WrapperToken> = Vec::new();
        let mut disabled_custom_wrappers: Vec<String> = Vec::new();

        if let Some(p) = parsed_wrappers {
            for tok in p.placed {
                let is_repo = !is_global && p.repositioned.contains(&tok);
                let is_add = is_global || p.added.contains(&tok);
                match &tok {
                    WrapperToken::Custom(name) => {
                        if let Some(template) = custom_defs.get(name) {
                            if !template.trim().is_empty() || !is_global {
                                custom_wrappers.push(CustomWrapper {
                                    name: name.clone(),
                                    template: template.clone(),
                                });
                                wrapper_order.push(tok.clone());
                                if is_repo {
                                    repositioned_wrappers.push(tok.clone());
                                }
                                if is_add {
                                    added_wrappers.push(tok.clone());
                                }
                            }
                        } else if is_repo {
                            // Inherited custom wrapper repositioned with +name without overriding its template
                            wrapper_order.push(tok.clone());
                            repositioned_wrappers.push(tok.clone());
                        }
                    }
                    _ => {
                        wrapper_order.push(tok.clone());
                        if is_repo {
                            repositioned_wrappers.push(tok.clone());
                        }
                        if is_add {
                            added_wrappers.push(tok.clone());
                        }
                    }
                }
            }
            if !is_global {
                for tok in p.disabled {
                    if let WrapperToken::Custom(name) = tok {
                        if !disabled_custom_wrappers.contains(&name) {
                            disabled_custom_wrappers.push(name);
                        }
                    }
                }
                // Config-only overrides for inherited custom wrappers not listed in NEUTRON_WRAPPERS
                for (name, template) in &custom_defs_ordered {
                    if !custom_wrappers.iter().any(|c| c.name == *name)
                        && !disabled_custom_wrappers.iter().any(|d| d == name)
                    {
                        custom_wrappers.push(CustomWrapper {
                            name: name.clone(),
                            template: template.clone(),
                        });
                    }
                }
            }
        } else {
            // Legacy NEUTRON_CUSTOM_WRAPPER_N & NEUTRON_DISABLED_WRAPPER_N & NEUTRON_WRAPPER_ORDER support
            let legacy_custom = extract_indexed_values(entries, "NEUTRON_CUSTOM_WRAPPER_");
            let mut derived_names: Vec<String> = Vec::new();
            for template in &legacy_custom {
                let base = derive_wrapper_name_from_command(template);
                let mut candidate = base.clone();
                let mut suffix_num = 2usize;
                while derived_names.contains(&candidate) || custom_defs.contains_key(&candidate) {
                    candidate = format!("{base}_{suffix_num}");
                    suffix_num += 1;
                }
                derived_names.push(candidate.clone());
                let tok = WrapperToken::Custom(candidate.clone());
                custom_wrappers.push(CustomWrapper {
                    name: candidate,
                    template: template.clone(),
                });
                added_wrappers.push(tok);
            }
            for (name, template) in &custom_defs_ordered {
                if !is_global {
                    custom_wrappers.push(CustomWrapper {
                        name: name.clone(),
                        template: template.clone(),
                    });
                }
            }
            for s in &legacy_order {
                if let Some(rest) = s.strip_prefix("custom:").and_then(|n| n.parse::<usize>().ok()) {
                    if let Some(name) = derived_names.get(rest) {
                        wrapper_order.push(WrapperToken::Custom(name.clone()));
                    }
                } else if let Some(tok) = WrapperToken::parse(s) {
                    wrapper_order.push(tok);
                }
            }
            if !is_global {
                for raw_disabled in extract_indexed_values(entries, "NEUTRON_DISABLED_WRAPPER_") {
                    let name = derive_wrapper_name_from_command(&raw_disabled);
                    if !disabled_custom_wrappers.contains(&name) {
                        disabled_custom_wrappers.push(name);
                    }
                }
            }
        }

        ManagedFeatures {
            proton_version,
            gamemode,
            gamescope,
            mangohud,
            disable_smt,
            custom_wrappers,
            disabled_custom_wrappers,
            wrapper_order,
            repositioned_wrappers,
            added_wrappers,
            reserve_vram,
            shader_cache_size,
            launcher_timeout,
            dlss,
        }
    }

    pub fn is_token_disabled(&self, token: &WrapperToken) -> bool {
        match token {
            WrapperToken::GameMode => matches!(self.gamemode, FeatureState::Disabled),
            WrapperToken::MangoHud => matches!(self.mangohud, FeatureState::Disabled),
            WrapperToken::GameScope => matches!(self.gamescope, FeatureState::Disabled),
            WrapperToken::DisableSmt => matches!(self.disable_smt, FeatureState::Disabled),
            WrapperToken::Custom(name) => self
                .disabled_custom_wrappers
                .iter()
                .any(|d| d.eq_ignore_ascii_case(name)),
        }
    }

    pub fn is_token_active(&self, token: &WrapperToken) -> bool {
        match token {
            WrapperToken::GameMode => self.gamemode.is_enabled(),
            WrapperToken::MangoHud => self.mangohud.is_enabled(),
            WrapperToken::GameScope => self.gamescope.is_enabled(),
            WrapperToken::DisableSmt => self.disable_smt.is_enabled(),
            WrapperToken::Custom(name) => self.custom_wrappers.iter().any(|w| w.name.eq_ignore_ascii_case(name)),
        }
    }

    pub fn default_wrapper_order(&self) -> Vec<WrapperToken> {
        let mut out = Vec::new();
        for tok in [
            WrapperToken::GameMode,
            WrapperToken::MangoHud,
            WrapperToken::GameScope,
            WrapperToken::DisableSmt,
        ] {
            if self.is_token_active(&tok) {
                out.push(tok);
            }
        }
        for cw in &self.custom_wrappers {
            out.push(WrapperToken::Custom(cw.name.clone()));
        }
        out
    }

    pub fn normalized_wrapper_order(&self) -> Vec<WrapperToken> {
        let mut out = Vec::new();
        for tok in &self.wrapper_order {
            if self.is_token_active(tok) && !out.contains(tok) {
                out.push(tok.clone());
            }
        }
        for tok in self.default_wrapper_order() {
            if !out.contains(&tok) {
                out.push(tok);
            }
        }
        out
    }

    pub fn move_wrapper(&mut self, from: &WrapperToken, to: &WrapperToken) {
        if from == to {
            return;
        }
        let mut order = self.normalized_wrapper_order();
        let Some(from_idx) = order.iter().position(|t| t == from) else {
            return;
        };
        let Some(to_idx) = order.iter().position(|t| t == to) else {
            return;
        };
        let item = order.remove(from_idx);
        order.insert(to_idx, item);
        self.wrapper_order = order;
    }

    pub fn apply_reordered_game_wrappers(
        &mut self,
        global_mf: Option<&ManagedFeatures>,
        desired_active: &[WrapperToken],
    ) {
        let global_order = global_mf.map(|g| g.normalized_wrapper_order()).unwrap_or_default();
        let remaining_inherited: Vec<WrapperToken> = global_order
            .into_iter()
            .filter(|t| !self.is_token_disabled(t) && !self.added_wrappers.contains(t))
            .collect();

        for k in (0..=desired_active.len()).rev() {
            let prefix = &desired_active[..k];
            let suffix = &desired_active[k..];
            if prefix.iter().any(|t| !remaining_inherited.contains(t)) {
                continue;
            }
            let filtered_inherited: Vec<&WrapperToken> =
                remaining_inherited.iter().filter(|t| !suffix.contains(t)).collect();
            let prefix_refs: Vec<&WrapperToken> = prefix.iter().collect();
            if filtered_inherited == prefix_refs {
                self.wrapper_order = suffix.to_vec();
                self.repositioned_wrappers = suffix
                    .iter()
                    .filter(|t| !self.added_wrappers.contains(t))
                    .cloned()
                    .collect();
                return;
            }
        }

        // Fallback: place all active items explicitly
        self.wrapper_order = desired_active.to_vec();
        self.repositioned_wrappers = desired_active
            .iter()
            .filter(|t| !self.added_wrappers.contains(t))
            .cloned()
            .collect();
    }

    pub fn add_custom_wrapper(&mut self, name: &str, template: &str) -> Option<String> {
        let norm = sanitize_wrapper_name(name);
        if norm.is_empty() || is_reserved_wrapper_name(&norm) {
            return None;
        }
        if self.custom_wrappers.iter().any(|w| w.name.eq_ignore_ascii_case(&norm)) {
            return None;
        }
        let mut seeded_order = self.normalized_wrapper_order();
        self.custom_wrappers.push(CustomWrapper {
            name: norm.clone(),
            template: template.trim().to_string(),
        });
        let tok = WrapperToken::Custom(norm.clone());
        if !self.added_wrappers.contains(&tok) {
            self.added_wrappers.push(tok.clone());
        }
        if !seeded_order.contains(&tok) {
            seeded_order.push(tok);
        }
        self.wrapper_order = seeded_order;
        Some(norm)
    }

    pub fn set_inherited_custom_wrapper_override(&mut self, name: &str, template: &str) {
        let norm = sanitize_wrapper_name(name);
        if let Some(existing) = self
            .custom_wrappers
            .iter_mut()
            .find(|w| w.name.eq_ignore_ascii_case(&norm))
        {
            existing.template = template.to_string();
        } else {
            self.custom_wrappers.push(CustomWrapper {
                name: norm,
                template: template.to_string(),
            });
        }
    }

    pub fn remove_custom_wrapper(&mut self, name: &str) {
        let norm = sanitize_wrapper_name(name);
        self.custom_wrappers.retain(|w| !w.name.eq_ignore_ascii_case(&norm));
        let matches = |tok: &WrapperToken| match tok {
            WrapperToken::Custom(n) => n.eq_ignore_ascii_case(&norm),
            _ => false,
        };
        self.wrapper_order.retain(|tok| !matches(tok));
        self.repositioned_wrappers.retain(|tok| !matches(tok));
        self.added_wrappers.retain(|tok| !matches(tok));
    }

    pub fn is_managed_key(key: &str) -> bool {
        let upper = key.trim().to_ascii_uppercase();
        matches!(
            upper.as_str(),
            "NEUTRON_USE_PROTON"
                | "PROTON_VERSION"
                | "NEUTRON_WRAPPERS"
                | "NEUTRON_USE_GAMEMODE"
                | "NEUTRON_GAMEMODE"
                | "GAMEMODERUN"
                | "NEUTRON_USE_GAMESCOPE"
                | "NEUTRON_GAMESCOPE"
                | "MANGOHUD"
                | "MANGOHUD_CONFIG"
                | "NEUTRON_DISABLE_SMT"
                | "NEUTRON_SMT"
                | "WINE_CPU_TOPOLOGY"
                | "NEUTRON_RESERVE_VRAM"
                | "NEUTRON_SHADER_CACHE_SIZE"
                | "NEUTRON_LAUNCHER_TIMEOUT"
                | "__GL_SHADER_DISK_CACHE"
                | "__GL_SHADER_DISK_CACHE_SKIP_CLEANUP"
                | "__GL_SHADER_DISK_CACHE_SIZE"
                | "MESA_SHADER_CACHE_MAX_SIZE"
                | "MESA_SHADER_CACHE_DISABLE"
                | "PROTON_DLSS_UPGRADE"
                | "PROTON_DLSS_INDICATOR"
                | "PROTON_ENABLE_NGX_UPDATER"
                | "PROTON_STREAMLINE_UPGRADE"
                | "DXVK_NVAPI_SET_NGX_DEBUG_OPTIONS"
                | "DXVK_NVAPI_DRS_NGX_DLSS_SR_OVERRIDE"
                | "DXVK_NVAPI_DRS_NGX_DLSS_SR_OVERRIDE_RENDER_PRESET_SELECTION"
                | "DXVK_NVAPI_DRS_NGX_DLSS_RR_OVERRIDE"
                | "DXVK_NVAPI_DRS_NGX_DLSS_RR_OVERRIDE_RENDER_PRESET_SELECTION"
                | "DXVK_NVAPI_DRS_NGX_DLSS_FG_OVERRIDE"
                | "DXVK_NVAPI_DRS_NGX_DLSS_FG_OVERRIDE_RENDER_PRESET_SELECTION"
                | "DXVK_NVAPI_DRS_NGX_DLSSG_MULTI_FRAME_COUNT"
        ) || upper.starts_with("NEUTRON_")
    }

    #[cfg(test)]
    pub fn sync_from_entries(&mut self, entries: &[EnvEntry]) {
        for entry in entries {
            if !entry.enabled || entry.is_custom {
                continue;
            }
            let key = entry.key.trim();
            let val = entry.value.trim();
            if key.is_empty() {
                continue;
            }

            match key {
                "PROTON_DLSS_UPGRADE" => {
                    let dlss = self.dlss.get_or_insert_with(DlssSettings::default);
                    dlss.upgrade = match val {
                        "1" => Some(DlssUpgradeMode::ProtonUpgrade),
                        "0" | "off" => Some(DlssUpgradeMode::Off),
                        _ => None,
                    };
                }
                "PROTON_ENABLE_NGX_UPDATER" => {
                    let dlss = self.dlss.get_or_insert_with(DlssSettings::default);
                    dlss.upgrade = match val {
                        "1" => Some(DlssUpgradeMode::NgxUpdater),
                        "0" | "off" => Some(DlssUpgradeMode::Off),
                        _ => None,
                    };
                }
                "PROTON_STREAMLINE_UPGRADE" => {
                    let dlss = self.dlss.get_or_insert_with(DlssSettings::default);
                    dlss.streamline_upgrade = match val {
                        "1" => Some(true),
                        "0" | "off" => Some(false),
                        _ => None,
                    };
                }
                "DXVK_NVAPI_SET_NGX_DEBUG_OPTIONS" => {
                    let dlss = self.dlss.get_or_insert_with(DlssSettings::default);
                    dlss.indicator = if val.contains("DLSSIndicator=1024") {
                        Some(true)
                    } else if val == "0" || val.eq_ignore_ascii_case("off") {
                        Some(false)
                    } else {
                        None
                    };
                }
                "PROTON_DLSS_INDICATOR" => {
                    let dlss = self.dlss.get_or_insert_with(DlssSettings::default);
                    dlss.indicator = Some(val == "1");
                }
                "DXVK_NVAPI_DRS_NGX_DLSS_SR_OVERRIDE_RENDER_PRESET_SELECTION" => {
                    let dlss = self.dlss.get_or_insert_with(DlssSettings::default);
                    dlss.super_resolution = Some(val.to_string());
                }
                "DXVK_NVAPI_DRS_NGX_DLSS_SR_OVERRIDE" => {
                    if val == "off" || val == "0" {
                        let dlss = self.dlss.get_or_insert_with(DlssSettings::default);
                        dlss.super_resolution = Some(String::new());
                    }
                }
                "DXVK_NVAPI_DRS_NGX_DLSS_RR_OVERRIDE_RENDER_PRESET_SELECTION" => {
                    let dlss = self.dlss.get_or_insert_with(DlssSettings::default);
                    dlss.ray_reconstruction = Some(val.to_string());
                }
                "DXVK_NVAPI_DRS_NGX_DLSS_RR_OVERRIDE" => {
                    if val == "off" || val == "0" {
                        let dlss = self.dlss.get_or_insert_with(DlssSettings::default);
                        dlss.ray_reconstruction = Some(String::new());
                    }
                }
                "DXVK_NVAPI_DRS_NGX_DLSS_FG_OVERRIDE_RENDER_PRESET_SELECTION" => {
                    let dlss = self.dlss.get_or_insert_with(DlssSettings::default);
                    dlss.frame_generation = Some(val.to_string());
                }
                "DXVK_NVAPI_DRS_NGX_DLSS_FG_OVERRIDE" => {
                    if val == "off" || val == "0" {
                        let dlss = self.dlss.get_or_insert_with(DlssSettings::default);
                        dlss.frame_generation = Some(String::new());
                    }
                }
                "DXVK_NVAPI_DRS_NGX_DLSSG_MULTI_FRAME_COUNT" => {
                    let dlss = self.dlss.get_or_insert_with(DlssSettings::default);
                    dlss.multi_frame_generation = if val == "0" || val.eq_ignore_ascii_case("off") {
                        Some(String::new())
                    } else if !val.is_empty() {
                        Some(val.to_string())
                    } else {
                        None
                    };
                }
                "MANGOHUD" => {
                    let extra = self.mangohud.extra_args().to_string();
                    self.mangohud = if val == "1" {
                        FeatureState::Enabled(extra)
                    } else {
                        FeatureState::Disabled
                    };
                }
                "MANGOHUD_CONFIG" => {
                    self.mangohud = FeatureState::Enabled(val.to_string());
                }
                "GAMEMODERUN" | "NEUTRON_USE_GAMEMODE" => {
                    let extra = self.gamemode.extra_args().to_string();
                    self.gamemode = if val == "1" {
                        FeatureState::Enabled(extra)
                    } else {
                        FeatureState::Disabled
                    };
                }
                "NEUTRON_WRAPPER_GAMEMODE" => {
                    self.gamemode = FeatureState::Enabled(extract_builtin_wrapper_args(val, "gamemoderun"));
                }
                "NEUTRON_WRAPPER_GAMESCOPE" => {
                    self.gamescope = FeatureState::Enabled(extract_builtin_wrapper_args(val, "gamescope"));
                }
                "NEUTRON_USE_PROTON" | "PROTON_VERSION" => {
                    self.proton_version = Some(val.to_string());
                }
                "NEUTRON_RESERVE_VRAM" => {
                    let digits: String = val.chars().filter(|c| c.is_ascii_digit()).collect();
                    self.reserve_vram = if digits.is_empty() || digits == "0" {
                        FeatureState::Disabled
                    } else {
                        FeatureState::Enabled(digits)
                    };
                }
                "NEUTRON_SHADER_CACHE_SIZE" => {
                    let digits: String = val.chars().filter(|c| c.is_ascii_digit()).collect();
                    self.shader_cache_size = if digits.is_empty() || digits == "0" {
                        FeatureState::Disabled
                    } else {
                        FeatureState::Enabled(digits)
                    };
                }
                "NEUTRON_LAUNCHER_TIMEOUT" => {
                    self.launcher_timeout = Some(val.to_string());
                }
                "NEUTRON_DISABLE_SMT" => {
                    self.disable_smt = if val == "0" {
                        FeatureState::Disabled
                    } else {
                        FeatureState::Enabled(String::new())
                    };
                }
                "NEUTRON_SMT" => {
                    self.disable_smt = if val == "0" {
                        FeatureState::Enabled(String::new())
                    } else {
                        FeatureState::Disabled
                    };
                }
                "WINE_CPU_TOPOLOGY" => {
                    let trimmed = val.trim();
                    self.disable_smt = if trimmed.is_empty() || trimmed == "0" {
                        FeatureState::Disabled
                    } else {
                        FeatureState::Enabled(String::new())
                    };
                }
                _ => {}
            }
        }
    }

    pub fn apply_to_entries(&self, entries: &mut Vec<EnvEntry>, is_global: bool) {
        let remove_keys = |entries: &mut Vec<EnvEntry>, keys: &[&str]| {
            entries.retain(|e| e.is_custom || !keys.contains(&e.key.as_str()));
        };

        let upsert = |entries: &mut Vec<EnvEntry>, key: &str, value: &str| {
            if let Some(existing) = entries.iter_mut().find(|e| !e.is_custom && e.key == key) {
                existing.value = value.to_string();
                existing.enabled = true;
            } else {
                entries.push(EnvEntry {
                    key: key.to_string(),
                    value: value.to_string(),
                    enabled: true,
                    is_custom: false,
                    comment_above: None,
                });
            }
        };

        // 0. Launcher timeout (global only)
        if is_global {
            remove_keys(entries, &["NEUTRON_LAUNCHER_TIMEOUT"]);
            let val = self.launcher_timeout.as_deref().unwrap_or("2").trim();
            let val = if val.is_empty() { "2" } else { val };
            upsert(entries, "NEUTRON_LAUNCHER_TIMEOUT", val);
        }

        // 1. Proton version
        remove_keys(entries, &["NEUTRON_USE_PROTON", "PROTON_VERSION"]);
        if is_global {
            let ver = self.proton_version.as_deref().unwrap_or("proton-cachyos-slr");
            upsert(entries, "NEUTRON_USE_PROTON", ver);
        } else if let Some(ver) = &self.proton_version {
            upsert(entries, "NEUTRON_USE_PROTON", ver);
        }

        // Remove all wrapper-related managed keys (case-insensitive)
        entries.retain(|e| {
            if e.is_custom {
                return true;
            }
            let upper = e.key.trim().to_ascii_uppercase();
            !matches!(
                upper.as_str(),
                "NEUTRON_WRAPPERS"
                    | "NEUTRON_WRAPPER_ORDER"
                    | "NEUTRON_USE_GAMEMODE"
                    | "NEUTRON_GAMEMODE"
                    | "GAMEMODERUN"
                    | "NEUTRON_USE_GAMESCOPE"
                    | "NEUTRON_GAMESCOPE"
                    | "MANGOHUD"
                    | "MANGOHUD_CONFIG"
                    | "NEUTRON_DISABLE_SMT"
                    | "NEUTRON_SMT"
                    | "WINE_CPU_TOPOLOGY"
            ) && !upper.starts_with("NEUTRON_WRAPPER_")
                && !upper.starts_with("NEUTRON_CUSTOM_WRAPPER_")
                && !upper.starts_with("NEUTRON_DISABLED_WRAPPER_")
        });

        // Write wrapper config / definition keys when active (or explicitly cleared in game override)
        let write_builtin_arg_key = |entries: &mut Vec<EnvEntry>,
                                     tok: WrapperToken,
                                     state: &FeatureState,
                                     key: &str,
                                     bin: &str,
                                     ddash: bool| {
            if let FeatureState::Enabled(args) = state {
                if !args.trim().is_empty() {
                    let templ = format_builtin_wrapper_template(args, bin, ddash);
                    upsert(entries, key, &templ);
                } else if !is_global && !self.added_wrappers.contains(&tok) {
                    upsert(entries, key, "");
                }
            }
        };
        write_builtin_arg_key(
            entries,
            WrapperToken::GameMode,
            &self.gamemode,
            "NEUTRON_WRAPPER_GAMEMODE",
            "gamemoderun",
            false,
        );
        write_builtin_arg_key(
            entries,
            WrapperToken::GameScope,
            &self.gamescope,
            "NEUTRON_WRAPPER_GAMESCOPE",
            "gamescope",
            true,
        );
        if let FeatureState::Enabled(cfg) = &self.mangohud {
            if !cfg.trim().is_empty() {
                upsert(entries, "MANGOHUD_CONFIG", cfg.trim());
            } else if !is_global && !self.added_wrappers.contains(&WrapperToken::MangoHud) {
                upsert(entries, "MANGOHUD_CONFIG", "");
            }
        }

        let mut active_custom_names: Vec<String> = Vec::new();
        for cw in &self.custom_wrappers {
            let norm = sanitize_wrapper_name(&cw.name);
            let templ = cw.template.trim();
            if !norm.is_empty() && !is_reserved_wrapper_name(&norm) && !templ.is_empty() {
                upsert(
                    entries,
                    &format!("NEUTRON_WRAPPER_{}", norm.to_ascii_uppercase()),
                    templ,
                );
                active_custom_names.push(norm);
            }
        }

        // Build NEUTRON_WRAPPERS list:
        // Global: active tokens in order (empty string "" if zero wrappers enabled).
        // Game override: `-<name>` for disabled inherited wrappers, `+<name>` for repositioned inherited
        // wrappers, and bare `<name>` for newly game-added wrappers.
        let mut wrapper_tokens: Vec<String> = Vec::new();
        if is_global {
            for tok in self.normalized_wrapper_order() {
                match &tok {
                    WrapperToken::Custom(name) => {
                        let norm = sanitize_wrapper_name(name);
                        if active_custom_names.contains(&norm) && !wrapper_tokens.contains(&norm) {
                            wrapper_tokens.push(norm);
                        }
                    }
                    _ => {
                        let s = tok.as_str();
                        if !wrapper_tokens.contains(&s) {
                            wrapper_tokens.push(s);
                        }
                    }
                }
            }
            upsert(entries, "NEUTRON_WRAPPERS", &wrapper_tokens.join(","));
        } else {
            for (tok, state) in [
                ("gamemode", &self.gamemode),
                ("mangohud", &self.mangohud),
                ("gamescope", &self.gamescope),
                ("disable_smt", &self.disable_smt),
            ] {
                if matches!(state, FeatureState::Disabled) {
                    wrapper_tokens.push(format!("-{}", tok));
                }
            }
            for name in &self.disabled_custom_wrappers {
                let norm = sanitize_wrapper_name(name);
                if !norm.is_empty() && !is_reserved_wrapper_name(&norm) {
                    let entry = format!("-{}", norm);
                    if !wrapper_tokens.contains(&entry) {
                        wrapper_tokens.push(entry);
                    }
                }
            }

            let mut placed_order: Vec<WrapperToken> = Vec::new();
            for tok in &self.wrapper_order {
                if self.is_token_disabled(tok) || placed_order.contains(tok) {
                    continue;
                }
                let is_added = self.added_wrappers.contains(tok);
                let is_repo = self.repositioned_wrappers.contains(tok);
                if (is_added && self.is_token_active(tok)) || is_repo {
                    placed_order.push(tok.clone());
                }
            }
            for tok in &self.added_wrappers {
                if self.is_token_active(tok) && !self.is_token_disabled(tok) && !placed_order.contains(tok) {
                    placed_order.push(tok.clone());
                }
            }

            for tok in placed_order {
                let s = tok.as_str();
                let formatted = if self.added_wrappers.contains(&tok) {
                    s
                } else {
                    format!("+{}", s)
                };
                if !wrapper_tokens.contains(&formatted) {
                    wrapper_tokens.push(formatted);
                }
            }

            if !wrapper_tokens.is_empty() {
                upsert(entries, "NEUTRON_WRAPPERS", &wrapper_tokens.join(","));
            }
        }

        // 4. Reserve VRAM
        remove_keys(entries, &["NEUTRON_RESERVE_VRAM"]);
        match &self.reserve_vram {
            FeatureState::Inherit => {}
            FeatureState::Disabled => {
                if is_global {
                    upsert(entries, "NEUTRON_RESERVE_VRAM", "0");
                }
            }
            FeatureState::Enabled(mb) => {
                let val = if mb.trim().is_empty() { "256" } else { mb.trim() };
                upsert(entries, "NEUTRON_RESERVE_VRAM", val);
            }
        }

        // 5. Shader cache size
        remove_keys(
            entries,
            &[
                "NEUTRON_SHADER_CACHE_SIZE",
                "__GL_SHADER_DISK_CACHE",
                "__GL_SHADER_DISK_CACHE_SKIP_CLEANUP",
                "__GL_SHADER_DISK_CACHE_SIZE",
                "MESA_SHADER_CACHE_MAX_SIZE",
                "MESA_SHADER_CACHE_DISABLE",
            ],
        );
        match &self.shader_cache_size {
            FeatureState::Inherit => {}
            FeatureState::Disabled => {
                if is_global {
                    upsert(entries, "NEUTRON_SHADER_CACHE_SIZE", "0");
                }
            }
            FeatureState::Enabled(mb) => {
                let val = if mb.trim().is_empty() { "10240" } else { mb.trim() };
                upsert(entries, "NEUTRON_SHADER_CACHE_SIZE", val);
            }
        }

        // 6. DLSS
        remove_keys(
            entries,
            &[
                "PROTON_DLSS_UPGRADE",
                "PROTON_ENABLE_NGX_UPDATER",
                "PROTON_STREAMLINE_UPGRADE",
                "DXVK_NVAPI_SET_NGX_DEBUG_OPTIONS",
                "DXVK_NVAPI_DRS_NGX_DLSS_SR_OVERRIDE",
                "DXVK_NVAPI_DRS_NGX_DLSS_SR_OVERRIDE_RENDER_PRESET_SELECTION",
                "DXVK_NVAPI_DRS_NGX_DLSS_RR_OVERRIDE",
                "DXVK_NVAPI_DRS_NGX_DLSS_RR_OVERRIDE_RENDER_PRESET_SELECTION",
                "DXVK_NVAPI_DRS_NGX_DLSS_FG_OVERRIDE",
                "DXVK_NVAPI_DRS_NGX_DLSS_FG_OVERRIDE_RENDER_PRESET_SELECTION",
                "DXVK_NVAPI_DRS_NGX_DLSSG_MULTI_FRAME_COUNT",
            ],
        );
        if let Some(dlss) = &self.dlss {
            match dlss.upgrade {
                Some(DlssUpgradeMode::NgxUpdater) => upsert(entries, "PROTON_ENABLE_NGX_UPDATER", "1"),
                Some(DlssUpgradeMode::ProtonUpgrade) => upsert(entries, "PROTON_DLSS_UPGRADE", "1"),
                Some(DlssUpgradeMode::Off) if !is_global => upsert(entries, "PROTON_DLSS_UPGRADE", "0"),
                _ => {}
            }
            match dlss.streamline_upgrade {
                Some(true) => upsert(entries, "PROTON_STREAMLINE_UPGRADE", "1"),
                Some(false) if !is_global => upsert(entries, "PROTON_STREAMLINE_UPGRADE", "0"),
                _ => {}
            }
            match dlss.indicator {
                Some(true) => upsert(
                    entries,
                    "DXVK_NVAPI_SET_NGX_DEBUG_OPTIONS",
                    "DLSSIndicator=1024,DLSSGIndicator=2",
                ),
                Some(false) if !is_global => upsert(entries, "DXVK_NVAPI_SET_NGX_DEBUG_OPTIONS", "off"),
                _ => {}
            }
            for (opt, override_key, preset_key) in [
                (
                    &dlss.super_resolution,
                    "DXVK_NVAPI_DRS_NGX_DLSS_SR_OVERRIDE",
                    "DXVK_NVAPI_DRS_NGX_DLSS_SR_OVERRIDE_RENDER_PRESET_SELECTION",
                ),
                (
                    &dlss.ray_reconstruction,
                    "DXVK_NVAPI_DRS_NGX_DLSS_RR_OVERRIDE",
                    "DXVK_NVAPI_DRS_NGX_DLSS_RR_OVERRIDE_RENDER_PRESET_SELECTION",
                ),
                (
                    &dlss.frame_generation,
                    "DXVK_NVAPI_DRS_NGX_DLSS_FG_OVERRIDE",
                    "DXVK_NVAPI_DRS_NGX_DLSS_FG_OVERRIDE_RENDER_PRESET_SELECTION",
                ),
            ] {
                if let Some(preset) = opt {
                    if !preset.is_empty() {
                        upsert(entries, override_key, "on");
                        upsert(entries, preset_key, preset);
                    } else if !is_global {
                        upsert(entries, override_key, "off");
                    }
                }
            }
            if let Some(ref mfg) = dlss.multi_frame_generation {
                if !mfg.is_empty() {
                    upsert(entries, "DXVK_NVAPI_DRS_NGX_DLSS_FG_OVERRIDE", "on");
                    upsert(entries, "DXVK_NVAPI_DRS_NGX_DLSSG_MULTI_FRAME_COUNT", mfg);
                } else if !is_global {
                    upsert(entries, "DXVK_NVAPI_DRS_NGX_DLSSG_MULTI_FRAME_COUNT", "0");
                }
            }
        }
    }
}

pub fn compute_default_gamescope_args() -> String {
    let mut args = Vec::new();

    let mut mode: Option<(i32, i32, Option<i32>)> = None;

    if let Some(display) = gtk4::gdk::Display::default() {
        let monitors = display.monitors();
        if let Some(first_monitor) = monitors
            .item(0)
            .and_then(|obj| obj.downcast::<gtk4::gdk::Monitor>().ok())
        {
            let geom = first_monitor.geometry();
            let rate = first_monitor.refresh_rate();
            let hz = if rate > 0 {
                Some(((rate as f64) / 1000.0).round() as i32)
            } else {
                None
            };
            mode = Some((geom.width(), geom.height(), hz));
        }
    }

    if mode.is_none() {
        mode = detect_display_mode_fallback();
    }

    if let Some((w, h, r)) = mode {
        args.push(format!("-W {}", w));
        args.push(format!("-H {}", h));
        args.push(format!("-w {}", w));
        args.push(format!("-h {}", h));
        if let Some(rate) = r {
            if rate > 0 {
                args.push(format!("-r {}", rate));
            }
        }
    }

    args.push("-f".to_string());

    if std::env::var("WAYLAND_DISPLAY").is_ok() {
        args.push("--backend wayland".to_string());
    }

    if std::env::var("DXVK_HDR").map(|v| v == "1").unwrap_or(false) {
        args.push("--hdr-enabled".to_string());
    }

    args.push("--adaptive-sync".to_string());

    args.join(" ")
}

fn detect_display_mode_fallback() -> Option<(i32, i32, Option<i32>)> {
    if let Ok(entries) = std::fs::read_dir("/sys/class/drm") {
        for entry in entries.flatten() {
            let path = entry.path();
            let status = path.join("status");
            let modes = path.join("modes");
            if status.is_file() && modes.is_file() {
                if let Ok(status_str) = std::fs::read_to_string(&status) {
                    if status_str.trim() == "connected" {
                        if let Ok(modes_str) = std::fs::read_to_string(&modes) {
                            if let Some(first_mode) = modes_str.lines().next() {
                                let parts: Vec<&str> = first_mode.trim().split('x').collect();
                                if parts.len() == 2 {
                                    if let (Ok(w), Ok(h)) = (parts[0].parse::<i32>(), parts[1].parse::<i32>()) {
                                        return Some((w, h, None));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    None
}

#[derive(Debug, Clone)]
pub struct GameConfig {
    pub id: String, // "global" or Steam App ID
    pub title: String,
    pub path: PathBuf,
    pub icon_path: Option<PathBuf>,
    pub entries: Vec<EnvEntry>,
}

impl GameConfig {
    pub fn load_from_file(path: &Path) -> Result<Self, std::io::Error> {
        let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        let id = file_name.strip_suffix(".env").unwrap_or(file_name).to_string();

        let content = fs::read_to_string(path)?;
        let mut title = if id == "global" {
            "Global".to_string()
        } else {
            format!("Game {}", id)
        };

        let mut entries = Vec::new();
        let mut in_custom_section = false;

        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if trimmed.starts_with('#') {
                let comment_text = trimmed.trim_start_matches('#').trim();
                if comment_text.starts_with("Custom envvars") {
                    in_custom_section = true;
                    continue;
                }
                if comment_text.starts_with("Neutron configs")
                    || comment_text.starts_with("Reserve VRAM headroom")
                    || comment_text.starts_with("Shader cache size")
                    || comment_text.starts_with("DLSS overrides")
                {
                    in_custom_section = false;
                    continue;
                }
                // 1. Standard format: "# <Game Title> overrides ======"
                let clean = comment_text.trim_end_matches('=').trim();
                if let Some(t) = clean.strip_suffix(" overrides") {
                    if id != "global" && title == format!("Game {}", id) {
                        let t_trim = t.trim();
                        if !t_trim.is_empty() {
                            title = t_trim.to_string();
                        }
                    }
                    continue;
                }
                // 2. Legacy format: "# Game-specific overrides for <Game Title> (App ID: ...)"
                if comment_text.starts_with("Game-specific overrides for ") {
                    if let Some(rest) = comment_text.strip_prefix("Game-specific overrides for ") {
                        if let Some((name, _)) = rest.split_once(" (App ID:") {
                            title = name.trim().to_string();
                        }
                    }
                    continue;
                }
                // 3. Disabled custom envvar: "#<key>=<value>"
                if let Some(disabled_entry) = parse_disabled_env_line(trimmed, in_custom_section) {
                    entries.push(disabled_entry);
                }
                continue;
            }

            let var_line = trimmed.strip_prefix("export ").unwrap_or(trimmed).trim();
            if let Some((key, val)) = var_line.split_once('=') {
                let key = key.trim().to_string();
                if key.is_empty() {
                    continue;
                }
                let value = parse_env_value(val);
                let is_custom = if key.to_ascii_uppercase().starts_with("NEUTRON_") {
                    false
                } else if in_custom_section {
                    true
                } else {
                    !ManagedFeatures::is_managed_key(&key)
                };

                entries.push(EnvEntry {
                    key,
                    value,
                    enabled: true,
                    is_custom,
                    comment_above: None,
                });
            }
        }

        if id != "global" && title == format!("Game {}", id) {
            if let Some(steam_name) = find_steam_game_name(&id) {
                title = steam_name;
            }
        }

        let icon_path = if id != "global" {
            find_steam_game_icon(&id)
        } else {
            None
        };

        Ok(GameConfig {
            id,
            title,
            path: path.to_path_buf(),
            icon_path,
            entries,
        })
    }

    pub fn format_content(&self) -> String {
        let mut out = String::new();

        // 1. Comment with game name, padded with '=' up to column 60
        let top_prefix = if self.id == "global" {
            "# Global configuration".to_string()
        } else {
            format!("# {} overrides", self.title)
        };
        let top_len = top_prefix.chars().count();
        if top_len + 1 < 60 {
            out.push_str(&format!("{} {}\n", top_prefix, "=".repeat(60 - top_len - 1)));
        } else {
            out.push_str(&format!("{} ======\n", top_prefix));
        }

        let get_val = |keys: &[&str]| -> Option<String> {
            self.entries
                .iter()
                .rev()
                .find(|e| !e.is_custom && e.enabled && keys.iter().any(|k| e.key.eq_ignore_ascii_case(k)))
                .map(|e| e.value.clone())
        };

        let format_section_header = |name: &str| -> String {
            let prefix = format!("# {}", name);
            let cur_len = prefix.chars().count();
            if cur_len + 1 < 40 {
                format!("{} {}\n", prefix, "-".repeat(40 - cur_len - 1))
            } else {
                format!("{} ---\n", prefix)
            }
        };

        let format_env_line = |key: &str, val: &str| -> String {
            if val.is_empty() {
                format!("{}=\"\"\n", key)
            } else if val.contains(' ') || val.contains('\t') || val.contains('=') || val.contains('#') {
                if !val.contains('"') {
                    format!("{}=\"{}\"\n", key, val)
                } else if !val.contains('\'') {
                    format!("{}='{}'\n", key, val)
                } else {
                    format!("{}=\"{}\"\n", key, val.replace('"', "\\\""))
                }
            } else {
                format!("{}={}\n", key, val)
            }
        };

        let mut sections: Vec<(String, Vec<String>)> = Vec::new();

        // Section 1: Neutron configs (Timeout, Proton, Wrapper configs, NEUTRON_WRAPPERS)
        let mut neutron_lines = Vec::new();
        if let Some(v) = get_val(&["NEUTRON_LAUNCHER_TIMEOUT"]) {
            neutron_lines.push(format_env_line("NEUTRON_LAUNCHER_TIMEOUT", &v));
        }
        if let Some(v) = get_val(&["NEUTRON_USE_PROTON", "PROTON_VERSION"]) {
            neutron_lines.push(format_env_line("NEUTRON_USE_PROTON", &v));
        }
        if let Some(cfg) = get_val(&["MANGOHUD_CONFIG"]) {
            if self.id != "global" || !cfg.trim().is_empty() {
                neutron_lines.push(format_env_line("MANGOHUD_CONFIG", &cfg));
            }
        }
        let mut wrapper_defs: Vec<(String, String)> = self
            .entries
            .iter()
            .filter(|e| !e.is_custom && e.enabled)
            .filter_map(|e| {
                let upper = e.key.trim().to_ascii_uppercase();
                upper
                    .strip_prefix("NEUTRON_WRAPPER_")
                    .filter(|suf| !suf.is_empty() && *suf != "ORDER")
                    .map(|suf| (format!("NEUTRON_WRAPPER_{}", suf), e.value.clone()))
            })
            .collect();
        wrapper_defs.sort_by(|a, b| a.0.cmp(&b.0));
        wrapper_defs.dedup_by(|a, b| a.0 == b.0);
        for (k, v) in wrapper_defs {
            if self.id != "global" || !v.trim().is_empty() {
                neutron_lines.push(format_env_line(&k, &v));
            }
        }
        if let Some(v) = get_val(&["NEUTRON_WRAPPERS"]) {
            neutron_lines.push(format_env_line("NEUTRON_WRAPPERS", &v));
        }
        if !neutron_lines.is_empty() {
            sections.push(("Neutron configs".to_string(), neutron_lines));
        }

        // Section 2: Managed config: Reserve VRAM headroom
        if let Some(v) = get_val(&["NEUTRON_RESERVE_VRAM"]) {
            sections.push((
                "Reserve VRAM headroom".to_string(),
                vec![format_env_line("NEUTRON_RESERVE_VRAM", &v)],
            ));
        }

        // Section 3: Managed config: Shader cache size
        if let Some(v) = get_val(&[
            "NEUTRON_SHADER_CACHE_SIZE",
            "__GL_SHADER_DISK_CACHE_SIZE",
            "MESA_SHADER_CACHE_MAX_SIZE",
        ]) {
            sections.push((
                "Shader cache size".to_string(),
                vec![format_env_line("NEUTRON_SHADER_CACHE_SIZE", &v)],
            ));
        }

        // Section: Managed config: DLSS overrides
        let mut dlss_lines = Vec::new();
        if get_val(&["PROTON_DLSS_UPGRADE"]).as_deref() == Some("1") {
            dlss_lines.push(format_env_line("PROTON_DLSS_UPGRADE", "1"));
        } else if get_val(&["PROTON_ENABLE_NGX_UPDATER"]).as_deref() == Some("1") {
            dlss_lines.push(format_env_line("PROTON_ENABLE_NGX_UPDATER", "1"));
        } else if get_val(&["PROTON_DLSS_UPGRADE"]).as_deref() == Some("0")
            || get_val(&["PROTON_ENABLE_NGX_UPDATER"]).as_deref() == Some("0")
        {
            dlss_lines.push(format_env_line("PROTON_DLSS_UPGRADE", "0"));
        }
        if let Some(v) = get_val(&["PROTON_STREAMLINE_UPGRADE"]) {
            if v == "1" || v == "0" {
                dlss_lines.push(format_env_line("PROTON_STREAMLINE_UPGRADE", &v));
            }
        }
        if let Some(v) = get_val(&["DXVK_NVAPI_SET_NGX_DEBUG_OPTIONS"]) {
            if !v.trim().is_empty() {
                dlss_lines.push(format_env_line("DXVK_NVAPI_SET_NGX_DEBUG_OPTIONS", &v));
            }
        }
        let mfg_val = get_val(&["DXVK_NVAPI_DRS_NGX_DLSSG_MULTI_FRAME_COUNT"]);
        let has_active_mfg = mfg_val
            .as_deref()
            .is_some_and(|v| !v.trim().is_empty() && v != "0" && !v.eq_ignore_ascii_case("off"));
        for (override_key, preset_key) in [
            (
                "DXVK_NVAPI_DRS_NGX_DLSS_SR_OVERRIDE",
                "DXVK_NVAPI_DRS_NGX_DLSS_SR_OVERRIDE_RENDER_PRESET_SELECTION",
            ),
            (
                "DXVK_NVAPI_DRS_NGX_DLSS_RR_OVERRIDE",
                "DXVK_NVAPI_DRS_NGX_DLSS_RR_OVERRIDE_RENDER_PRESET_SELECTION",
            ),
            (
                "DXVK_NVAPI_DRS_NGX_DLSS_FG_OVERRIDE",
                "DXVK_NVAPI_DRS_NGX_DLSS_FG_OVERRIDE_RENDER_PRESET_SELECTION",
            ),
        ] {
            let is_fg = override_key == "DXVK_NVAPI_DRS_NGX_DLSS_FG_OVERRIDE";
            if let Some(v) = get_val(&[preset_key]) {
                if !v.trim().is_empty() {
                    dlss_lines.push(format_env_line(override_key, "on"));
                    dlss_lines.push(format_env_line(preset_key, &v));
                }
            } else if is_fg && has_active_mfg {
                dlss_lines.push(format_env_line(override_key, "on"));
            } else if let Some(o) = get_val(&[override_key]) {
                if o.eq_ignore_ascii_case("off") || o == "0" {
                    dlss_lines.push(format_env_line(override_key, "off"));
                }
            }
        }
        if let Some(v) = mfg_val {
            if !v.trim().is_empty() {
                dlss_lines.push(format_env_line("DXVK_NVAPI_DRS_NGX_DLSSG_MULTI_FRAME_COUNT", &v));
            }
        }
        if !dlss_lines.is_empty() {
            sections.push(("DLSS overrides".to_string(), dlss_lines));
        }

        // Section 4: Custom envvars
        let mut custom_lines = Vec::new();
        for entry in &self.entries {
            let key = entry.key.trim();
            if key.is_empty() || !entry.is_custom_entry() {
                continue;
            }
            let line = format_env_line(key, &entry.value);
            if entry.enabled {
                custom_lines.push(line);
            } else {
                custom_lines.push(format!("#{}", line));
            }
        }
        if !custom_lines.is_empty() {
            sections.push(("Custom envvars".to_string(), custom_lines));
        }

        for (section_name, lines) in sections {
            out.push('\n');
            out.push_str(&format_section_header(&section_name));
            for line in lines {
                out.push_str(&line);
            }
        }

        out
    }

    pub fn save(&self) -> Result<(), std::io::Error> {
        let out = self.format_content();
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&self.path, out)
    }
}

pub fn get_config_dir() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return PathBuf::from(xdg).join("neutron");
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(".config").join("neutron");
    }
    PathBuf::from(".config/neutron")
}

pub fn load_all_configs() -> Vec<GameConfig> {
    let config_dir = get_config_dir();
    let mut configs = Vec::new();

    let global_path = config_dir.join("global.env");
    if global_path.is_file() {
        if let Ok(cfg) = GameConfig::load_from_file(&global_path) {
            configs.push(cfg);
        }
    } else {
        configs.push(GameConfig {
            id: "global".to_string(),
            title: "Global".to_string(),
            path: global_path,
            icon_path: None,
            entries: Vec::new(),
        });
    }

    if let Ok(read_dir) = fs::read_dir(&config_dir) {
        let mut game_paths = Vec::new();
        for entry in read_dir.flatten() {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) == Some("env") {
                let file_name = path.file_name().and_then(|s| s.to_str()).unwrap_or_default();
                if file_name != "global.env" {
                    game_paths.push(path);
                }
            }
        }
        game_paths.sort();
        for path in game_paths {
            if let Ok(cfg) = GameConfig::load_from_file(&path) {
                configs.push(cfg);
            }
        }
    }

    configs
}

pub fn find_steam_game_icon(app_id: &str) -> Option<PathBuf> {
    let trimmed = app_id.trim();
    if trimmed.is_empty() || trimmed == "global" {
        return None;
    }

    let home = std::env::var("HOME").ok()?;
    let mut roots = vec![
        PathBuf::from(&home).join(".local/share/Steam"),
        PathBuf::from(&home).join(".steam/steam"),
        PathBuf::from(&home).join(".steam/root"),
    ];

    if let Ok(client_path) = std::env::var("STEAM_COMPAT_CLIENT_INSTALL_PATH") {
        if !client_path.is_empty() {
            roots.insert(0, PathBuf::from(client_path));
        }
    }
    if let Ok(xdg_data) = std::env::var("XDG_DATA_HOME") {
        if !xdg_data.is_empty() {
            roots.push(PathBuf::from(xdg_data).join("Steam"));
        }
    }

    for root in roots {
        if !root.is_dir() {
            continue;
        }

        let cache_dir = root.join("appcache/librarycache").join(app_id);
        if cache_dir.is_dir() {
            if let Ok(entries) = fs::read_dir(&cache_dir) {
                let mut candidates = Vec::new();
                for entry in entries.flatten() {
                    let path = entry.path();
                    if !path.is_file() {
                        continue;
                    }
                    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
                    let ext = path
                        .extension()
                        .and_then(|e| e.to_str())
                        .unwrap_or_default()
                        .to_lowercase();
                    if ext != "jpg" && ext != "jpeg" && ext != "png" {
                        continue;
                    }

                    if name.starts_with("header")
                        || name.starts_with("library_hero")
                        || name.starts_with("library_600x900")
                        || name.starts_with("library_header")
                    {
                        continue;
                    }

                    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
                    let is_hex_hash = stem.len() >= 32 && stem.chars().all(|c| c.is_ascii_hexdigit());
                    let has_icon_keyword = stem.to_lowercase().contains("icon") || stem.to_lowercase().contains("logo");

                    if is_hex_hash || has_icon_keyword {
                        candidates.insert(0, path);
                    } else {
                        candidates.push(path);
                    }
                }

                if let Some(best) = candidates.into_iter().next() {
                    return Some(best);
                }
            }
        }
    }

    None
}

pub fn find_steam_game_header(app_id: &str) -> Option<PathBuf> {
    let trimmed = app_id.trim();
    if trimmed.is_empty() || trimmed == "global" {
        return None;
    }

    let home = std::env::var("HOME").ok()?;
    let mut roots = vec![
        PathBuf::from(&home).join(".local/share/Steam"),
        PathBuf::from(&home).join(".steam/steam"),
        PathBuf::from(&home).join(".steam/root"),
    ];

    if let Ok(client_path) = std::env::var("STEAM_COMPAT_CLIENT_INSTALL_PATH") {
        if !client_path.is_empty() {
            roots.insert(0, PathBuf::from(client_path));
        }
    }
    if let Ok(xdg_data) = std::env::var("XDG_DATA_HOME") {
        if !xdg_data.is_empty() {
            roots.push(PathBuf::from(xdg_data).join("Steam"));
        }
    }

    let target_names = ["library_header.jpg", "library_header.png", "header.jpg", "header.png"];

    for root in roots {
        if !root.is_dir() {
            continue;
        }

        let cache_dir = root.join("appcache/librarycache").join(app_id);
        if !cache_dir.is_dir() {
            continue;
        }

        for target in &target_names {
            let direct = cache_dir.join(target);
            if direct.is_file() {
                return Some(direct);
            }

            if let Ok(entries) = fs::read_dir(&cache_dir) {
                for entry in entries.flatten() {
                    let sub = entry.path();
                    if sub.is_dir() {
                        let cand = sub.join(target);
                        if cand.is_file() {
                            return Some(cand);
                        }
                    }
                }
            }
        }
    }

    None
}

pub fn get_launcher_timeout() -> Duration {
    let config_dir = get_config_dir();
    let global_path = config_dir.join("global.env");
    if let Ok(content) = fs::read_to_string(&global_path) {
        for line in content.lines() {
            let trimmed = line.trim();
            if let Some((k, v)) = trimmed.split_once('=') {
                if k.trim() == "NEUTRON_LAUNCHER_TIMEOUT" {
                    let val = v.trim().trim_matches(|c| c == '\'' || c == '"');
                    if let Ok(secs) = val.parse::<u64>() {
                        return Duration::from_secs(secs);
                    }
                    if let Ok(secs_f) = val.parse::<f64>() {
                        return Duration::from_secs_f64(secs_f);
                    }
                }
            }
        }
    }
    Duration::from_secs(2)
}

pub fn discover_proton_versions() -> Vec<String> {
    let mut versions = std::collections::BTreeSet::new();

    let home = std::env::var("HOME").ok().unwrap_or_default();
    let mut roots = vec![
        PathBuf::from(&home).join(".local/share/Steam"),
        PathBuf::from(&home).join(".steam/steam"),
        PathBuf::from(&home).join(".steam/root"),
        PathBuf::from("/usr/share/steam"),
        PathBuf::from("/usr/local/share/steam"),
    ];

    if let Ok(client_path) = std::env::var("STEAM_COMPAT_CLIENT_INSTALL_PATH") {
        if !client_path.is_empty() {
            roots.insert(0, PathBuf::from(client_path));
        }
    }
    if let Ok(xdg_data) = std::env::var("XDG_DATA_HOME") {
        if !xdg_data.is_empty() {
            roots.push(PathBuf::from(xdg_data).join("Steam"));
        }
    }

    for root in roots {
        // 1. compatibilitytools.d
        let comp_dir = root.join("compatibilitytools.d");
        if comp_dir.is_dir() {
            if let Ok(entries) = fs::read_dir(&comp_dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_dir() && path.join("proton").is_file() {
                        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                            versions.insert(name.to_string());
                        }
                    }
                }
            }
        }

        // 2. steamapps/common/
        let common_dir = root.join("steamapps/common");
        if common_dir.is_dir() {
            if let Ok(entries) = fs::read_dir(&common_dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_dir() && path.join("proton").is_file() {
                        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                            if name.to_lowercase().contains("proton") {
                                versions.insert(name.to_string());
                            }
                        }
                    }
                }
            }
        }
    }

    if versions.is_empty() {
        versions.insert("proton-cachyos-slr".to_string());
        versions.insert("Proton - Experimental".to_string());
    }

    let mut list: Vec<String> = versions.into_iter().collect();
    list.sort_by(|a, b| {
        let score = |s: &str| {
            if s == "proton-cachyos-slr" {
                0
            } else if s == "proton-cachyos-native" {
                1
            } else if s == "Proton - Experimental" {
                2
            } else if s.starts_with("GE-Proton") {
                3
            } else {
                4
            }
        };
        score(a).cmp(&score(b)).then_with(|| a.cmp(b))
    });

    list
}

pub fn find_steam_game_name(app_id: &str) -> Option<String> {
    let trimmed = app_id.trim();
    if trimmed.is_empty() || trimmed == "global" {
        return None;
    }
    let home = std::env::var("HOME").ok()?;
    let roots = [
        PathBuf::from(&home).join(".local/share/Steam"),
        PathBuf::from(&home).join(".steam/steam"),
        PathBuf::from(&home).join(".steam/root"),
    ];

    let manifest_name = format!("appmanifest_{}.acf", app_id);

    for root in roots {
        let candidate = root.join("steamapps").join(&manifest_name);
        if candidate.is_file() {
            if let Ok(content) = fs::read_to_string(&candidate) {
                if let Some(name) = parse_vdf_key(&content, "name") {
                    return Some(name);
                }
            }
        }

        let lib_vdf = root.join("steamapps/libraryfolders.vdf");
        if lib_vdf.is_file() {
            if let Ok(content) = fs::read_to_string(&lib_vdf) {
                for line in content.lines() {
                    let trimmed = line.trim();
                    if trimmed.starts_with("\"path\"") {
                        if let Some((_, path_val)) = trimmed.split_once("\"path\"") {
                            let p = path_val.trim().trim_matches('"');
                            let lib_manifest = PathBuf::from(p).join("steamapps").join(&manifest_name);
                            if lib_manifest.is_file() {
                                if let Ok(mc) = fs::read_to_string(&lib_manifest) {
                                    if let Some(name) = parse_vdf_key(&mc, "name") {
                                        return Some(name);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    None
}

pub fn parse_vdf_key(vdf: &str, key: &str) -> Option<String> {
    let search = format!("\"{}\"", key);
    for line in vdf.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with(&search) {
            let rest = trimmed.strip_prefix(&search)?.trim();
            let val = rest.trim_matches('"');
            return Some(val.to_string());
        }
    }
    None
}

pub fn is_command_available(cmd: &str) -> bool {
    if let Ok(path) = std::env::var("PATH") {
        for p in path.split(':') {
            let full = Path::new(p).join(cmd);
            if full.is_file() {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    if let Ok(meta) = full.metadata() {
                        if meta.permissions().mode() & 0o111 != 0 {
                            return true;
                        }
                    }
                }
                #[cfg(not(unix))]
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_vdf_key() {
        let vdf = r#"
"AppState"
{
    "appid" "3669870"
    "name" "CONTROL Resonant"
}
"#;
        assert_eq!(parse_vdf_key(vdf, "name"), Some("CONTROL Resonant".to_string()));
        assert_eq!(parse_vdf_key(vdf, "appid"), Some("3669870".to_string()));
        assert_eq!(parse_vdf_key(vdf, "missing"), None);
    }

    fn mk_entry(key: &str, value: &str, enabled: bool, is_custom: bool) -> EnvEntry {
        EnvEntry {
            key: key.to_string(),
            value: value.to_string(),
            enabled,
            is_custom,
            comment_above: None,
        }
    }

    #[test]
    fn test_managed_features_extract_and_apply() {
        let mut entries = vec![
            mk_entry("NEUTRON_USE_PROTON", "proton-cachyos-slr", true, false),
            mk_entry("MANGOHUD", "1", true, false),
            mk_entry("NEUTRON_RESERVE_VRAM", "512", true, false),
            mk_entry("NEUTRON_SHADER_CACHE_SIZE", "10240", true, false),
            mk_entry("NEUTRON_LAUNCHER_TIMEOUT", "3", true, false),
            mk_entry("DXVK_HDR", "1", true, true),
        ];

        let mut mf = ManagedFeatures::extract(&entries, true);
        assert_eq!(mf.proton_version, Some("proton-cachyos-slr".into()));
        assert_eq!(mf.mangohud, FeatureState::Enabled("".into()));
        assert_eq!(mf.reserve_vram, FeatureState::Enabled("512".into()));
        assert_eq!(mf.shader_cache_size, FeatureState::Enabled("10240".into()));
        assert_eq!(mf.launcher_timeout, Some("3".into()));
        assert_eq!(mf.gamescope, FeatureState::Disabled);
        assert_eq!(mf.disable_smt, FeatureState::Disabled);

        mf.proton_version = Some("Proton - Experimental".into());
        mf.gamescope = FeatureState::Enabled("-F fsr".into());
        mf.mangohud = FeatureState::Disabled;
        mf.disable_smt = FeatureState::Enabled("".into());
        mf.shader_cache_size = FeatureState::Disabled;
        mf.launcher_timeout = Some("5".into());
        mf.apply_to_entries(&mut entries, true);

        let re_extracted = ManagedFeatures::extract(&entries, true);
        assert_eq!(re_extracted.proton_version, Some("Proton - Experimental".into()));
        assert_eq!(re_extracted.gamescope, FeatureState::Enabled("-F fsr".into()));
        assert_eq!(re_extracted.mangohud, FeatureState::Disabled);
        assert_eq!(re_extracted.disable_smt, FeatureState::Enabled("".into()));
        assert_eq!(re_extracted.reserve_vram, FeatureState::Enabled("512".into()));
        assert_eq!(re_extracted.shader_cache_size, FeatureState::Disabled);
        assert_eq!(re_extracted.launcher_timeout, Some("5".into()));

        assert!(
            entries
                .iter()
                .any(|e| e.key == "NEUTRON_WRAPPERS" && e.value == "gamemode,gamescope,disable_smt")
        );
        assert!(
            entries
                .iter()
                .any(|e| e.key == "NEUTRON_WRAPPER_GAMESCOPE" && e.value == "gamescope -F fsr -- %command%")
        );
        assert!(!entries.iter().any(|e| e.key == "MANGOHUD"));
        assert!(!entries.iter().any(|e| e.key == "NEUTRON_DISABLE_SMT"));
        assert!(!entries.iter().any(|e| e.key == "NEUTRON_USE_GAMEMODE"));
        assert!(!entries.iter().any(|e| e.key == "NEUTRON_USE_GAMESCOPE"));
        assert!(entries.iter().any(|e| e.key == "DXVK_HDR" && e.value == "1"));

        // Global with all wrappers removed writes empty NEUTRON_WRAPPERS="" so gamemode stays disabled on reload.
        mf.gamemode = FeatureState::Disabled;
        mf.gamescope = FeatureState::Disabled;
        mf.disable_smt = FeatureState::Disabled;
        mf.wrapper_order.clear();
        mf.apply_to_entries(&mut entries, true);
        let reloaded_none = ManagedFeatures::extract(&entries, true);
        assert_eq!(reloaded_none.gamemode, FeatureState::Disabled);
        assert!(
            entries
                .iter()
                .any(|e| e.key == "NEUTRON_WRAPPERS" && e.value.is_empty())
        );
    }

    #[test]
    fn test_is_command_available() {
        assert!(is_command_available("sh"));
        assert!(!is_command_available("definitely_nonexistent_binary_xyz_123"));
    }

    #[test]
    fn test_compute_default_gamescope_args() {
        let args = compute_default_gamescope_args();
        assert!(args.contains("-f"));
        assert!(args.contains("--adaptive-sync"));
    }

    #[test]
    fn test_compute_effective_envvars() {
        let temp_dir = std::env::temp_dir().join(format!("neutron_test_effective_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();

        std::fs::write(
            temp_dir.join("global.env"),
            "NEUTRON_USE_GAMEMODE=1\nPROTON_ENABLE_WAYLAND=1\n",
        )
        .unwrap();
        std::fs::write(
            temp_dir.join("3669870.env"),
            "NEUTRON_USE_PROTON=Proton - Experimental\nDXVK_HDR=1\nVKD3D_CONFIG=descriptor_heap\n",
        )
        .unwrap();

        let envs = compute_effective_envvars_from_dir(&temp_dir, "3669870");
        // Should contain custom overrides from global.env and 3669870.env
        assert!(envs.iter().any(|(k, v)| k == "PROTON_ENABLE_WAYLAND" && v == "1"));
        assert!(envs.iter().any(|(k, v)| k == "DXVK_HDR" && v == "1"));
        assert!(envs.iter().any(|(k, v)| k == "VKD3D_CONFIG" && v == "descriptor_heap"));
        // Should NOT contain NEUTRON_* internal keys
        assert!(!envs.iter().any(|(k, _)| k.starts_with("NEUTRON_")));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_config_format_content_global() {
        let cfg = GameConfig {
            id: "global".to_string(),
            title: "Global".to_string(),
            path: PathBuf::from("/dummy/global.env"),
            icon_path: None,
            entries: vec![
                mk_entry("NEUTRON_LAUNCHER_TIMEOUT", "2", true, false),
                mk_entry("NEUTRON_USE_PROTON", "proton-cachyos-slr", true, false),
                mk_entry("NEUTRON_WRAPPER_FOOBAR", "foobar %command%", true, false),
                mk_entry("NEUTRON_WRAPPERS", "gamemode,foobar", true, false),
                mk_entry("NEUTRON_RESERVE_VRAM", "256", true, false),
                mk_entry("NEUTRON_SHADER_CACHE_SIZE", "10240", true, false),
            ],
        };

        let formatted = cfg.format_content();
        let lines: Vec<&str> = formatted.lines().collect();

        // 1. Top comment padded to column 60
        assert_eq!(lines[0].len(), 60);
        assert!(lines[0].starts_with("# Global configuration ==="));
        assert!(lines[0].ends_with('='));

        // 2. Empty line between sections
        assert_eq!(lines[1], "");

        // 3. Neutron configs section header padded to column 40
        assert_eq!(lines[2].len(), 40);
        assert!(lines[2].starts_with("# Neutron configs ---"));
        assert!(lines[2].ends_with('-'));

        // Check ordering of neutron configs
        assert_eq!(lines[3], "NEUTRON_LAUNCHER_TIMEOUT=2");
        assert_eq!(lines[4], "NEUTRON_USE_PROTON=proton-cachyos-slr");
        assert_eq!(lines[5], "NEUTRON_WRAPPER_FOOBAR=\"foobar %command%\"");
        assert_eq!(lines[6], "NEUTRON_WRAPPERS=gamemode,foobar");

        // 4. Reserve VRAM headroom section
        assert_eq!(lines[7], "");
        assert_eq!(lines[8].len(), 40);
        assert!(lines[8].starts_with("# Reserve VRAM headroom ---"));
        assert_eq!(lines[9], "NEUTRON_RESERVE_VRAM=256");

        // 5. Shader cache size section
        assert_eq!(lines[10], "");
        assert_eq!(lines[11].len(), 40);
        assert!(lines[11].starts_with("# Shader cache size ---"));
        assert_eq!(lines[12], "NEUTRON_SHADER_CACHE_SIZE=10240");
    }

    #[test]
    fn test_config_format_content_game() {
        let cfg = GameConfig {
            id: "3669870".to_string(),
            title: "CONTROL Resonant".to_string(),
            path: PathBuf::from("/dummy/3669870.env"),
            icon_path: None,
            entries: vec![
                mk_entry("MANGOHUD_CONFIG", "cpu_temp,gpu_temp", true, false),
                mk_entry("NEUTRON_WRAPPERS", "-gamemode,+mangohud", true, false),
                mk_entry("DXVK_HDR", "1", true, true),
                mk_entry("VKD3D_CONFIG", "descriptor_heap", true, true),
            ],
        };

        let formatted = cfg.format_content();
        let lines: Vec<&str> = formatted.lines().collect();

        // 1. Top comment padded to column 60
        assert_eq!(lines[0].len(), 60);
        assert!(lines[0].starts_with("# CONTROL Resonant overrides ==="));
        assert!(lines[0].ends_with('='));

        // 2. Empty line
        assert_eq!(lines[1], "");

        // 3. Neutron configs section (contains mangohud config + wrappers)
        assert_eq!(lines[2].len(), 40);
        assert!(lines[2].starts_with("# Neutron configs ---"));
        assert_eq!(lines[3], "MANGOHUD_CONFIG=cpu_temp,gpu_temp");
        assert_eq!(lines[4], "NEUTRON_WRAPPERS=-gamemode,+mangohud");

        // 4. Custom envvars section
        assert_eq!(lines[5], "");
        assert_eq!(lines[6].len(), 40);
        assert!(lines[6].starts_with("# Custom envvars ---"));
        assert_eq!(lines[7], "DXVK_HDR=1");
        assert_eq!(lines[8], "VKD3D_CONFIG=descriptor_heap");
    }

    #[test]
    fn test_no_duplicate_comments_and_clean_reload() {
        let dirty_content = r#"
# Game-specific overrides for ARC Raiders (App ID: 1808500)

# Game-specific overrides for ARC Raiders (App ID: 1808500)
# Random custom comment
PROTON_DLSS_UPGRADE=1
DXVK_NVAPI_DRS_NGX_DLSS_SR_OVERRIDE_RENDER_PRESET_SELECTION=render_preset_k
"#;

        let temp_dir = std::env::temp_dir().join(format!("neutron_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&temp_dir);
        let env_file = temp_dir.join("1808500.env");
        std::fs::write(&env_file, dirty_content).unwrap();

        // Load dirty file
        let cfg = GameConfig::load_from_file(&env_file).unwrap();
        assert_eq!(cfg.title, "ARC Raiders");
        assert_eq!(cfg.entries.len(), 2);

        // Format content
        let formatted = cfg.format_content();
        let occurrences = formatted.matches("ARC Raiders overrides").count();
        assert_eq!(occurrences, 1);
        assert!(!formatted.contains("Game-specific overrides for"));
        assert!(!formatted.contains("Random custom comment"));

        // Save back
        cfg.save().unwrap();
        let saved_content = std::fs::read_to_string(&env_file).unwrap();
        assert_eq!(saved_content, formatted);

        // Load again and save again (Idempotence)
        let reloaded_cfg = GameConfig::load_from_file(&env_file).unwrap();
        assert_eq!(reloaded_cfg.title, "ARC Raiders");
        assert_eq!(reloaded_cfg.entries.len(), 3);
        let re_formatted = reloaded_cfg.format_content();
        assert_eq!(re_formatted, formatted);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_dlss_overrides_extract_and_format() {
        let entries = vec![
            mk_entry("PROTON_DLSS_UPGRADE", "1", true, false),
            mk_entry(
                "DXVK_NVAPI_DRS_NGX_DLSS_SR_OVERRIDE_RENDER_PRESET_SELECTION",
                "render_preset_k",
                true,
                false,
            ),
            mk_entry(
                "DXVK_NVAPI_DRS_NGX_DLSS_RR_OVERRIDE_RENDER_PRESET_SELECTION",
                "render_preset_e",
                true,
                false,
            ),
            mk_entry(
                "DXVK_NVAPI_SET_NGX_DEBUG_OPTIONS",
                "DLSSIndicator=1024,DLSSGIndicator=2",
                true,
                false,
            ),
        ];

        let mf = ManagedFeatures::extract(&entries, false);
        let dlss = mf.dlss.expect("dlss should be Some");
        assert_eq!(dlss.upgrade, Some(DlssUpgradeMode::ProtonUpgrade));
        assert_eq!(dlss.streamline_upgrade, None);
        assert_eq!(dlss.indicator, Some(true));
        assert_eq!(dlss.super_resolution.as_deref(), Some("render_preset_k"));
        assert_eq!(dlss.ray_reconstruction.as_deref(), Some("render_preset_e"));
        assert_eq!(dlss.frame_generation, None);
        assert_eq!(dlss.multi_frame_generation, None);

        let cfg = GameConfig {
            id: "3669870".to_string(),
            title: "CONTROL Resonant".to_string(),
            path: PathBuf::from("/dummy/3669870.env"),
            icon_path: None,
            entries,
        };

        let formatted = cfg.format_content();
        assert!(formatted.contains("# DLSS overrides -----------------------"));
        assert!(formatted.contains("PROTON_DLSS_UPGRADE=1"));
        assert!(formatted.contains("DXVK_NVAPI_SET_NGX_DEBUG_OPTIONS=\"DLSSIndicator=1024,DLSSGIndicator=2\""));
        assert!(formatted.contains("DXVK_NVAPI_DRS_NGX_DLSS_SR_OVERRIDE_RENDER_PRESET_SELECTION=render_preset_k"));
        assert!(formatted.contains("DXVK_NVAPI_DRS_NGX_DLSS_RR_OVERRIDE_RENDER_PRESET_SELECTION=render_preset_e"));

        // Explicit Off / Default game overrides roundtrip cleanly via apply_to_entries -> format -> extract.
        let mut game_mf = ManagedFeatures::extract(&[], false);
        game_mf.dlss = Some(DlssSettings {
            upgrade: Some(DlssUpgradeMode::Off),
            streamline_upgrade: Some(true),
            indicator: Some(false),
            super_resolution: Some(String::new()),
            ray_reconstruction: None,
            frame_generation: Some("render_preset_latest".into()),
            multi_frame_generation: Some("3".into()),
        });
        let mut game_entries = Vec::new();
        game_mf.apply_to_entries(&mut game_entries, false);
        let formatted_game = GameConfig {
            id: "3669870".to_string(),
            title: "CONTROL Resonant".to_string(),
            path: PathBuf::from("/dummy/3669870.env"),
            icon_path: None,
            entries: game_entries,
        }
        .format_content();
        assert!(formatted_game.contains("PROTON_DLSS_UPGRADE=0"));
        assert!(formatted_game.contains("PROTON_STREAMLINE_UPGRADE=1"));
        assert!(formatted_game.contains("DXVK_NVAPI_SET_NGX_DEBUG_OPTIONS=off"));
        assert!(formatted_game.contains("DXVK_NVAPI_DRS_NGX_DLSS_SR_OVERRIDE=off"));
        assert!(
            formatted_game.contains("DXVK_NVAPI_DRS_NGX_DLSS_FG_OVERRIDE_RENDER_PRESET_SELECTION=render_preset_latest")
        );
        assert!(formatted_game.contains("DXVK_NVAPI_DRS_NGX_DLSSG_MULTI_FRAME_COUNT=3"));

        let temp_dir = std::env::temp_dir().join(format!("neutron_dlss_rt_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();
        let game_path = temp_dir.join("3669870.env");
        std::fs::write(&game_path, &formatted_game).unwrap();
        let parsed_back = GameConfig::load_from_file(&game_path).unwrap();
        let parsed_mf = ManagedFeatures::extract(&parsed_back.entries, false);
        assert_eq!(parsed_mf.dlss, game_mf.dlss);
        let _ = std::fs::remove_dir_all(&temp_dir);

        // NGX Updater mode and mutual exclusion when both PROTON_ENABLE_NGX_UPDATER and PROTON_DLSS_UPGRADE exist.
        let mut ngx_mf = ManagedFeatures::extract(&[], true);
        ngx_mf.dlss = Some(DlssSettings {
            upgrade: Some(DlssUpgradeMode::NgxUpdater),
            streamline_upgrade: Some(true),
            multi_frame_generation: Some("2".into()),
            ..Default::default()
        });
        let mut ngx_entries = Vec::new();
        ngx_mf.apply_to_entries(&mut ngx_entries, true);
        assert!(
            ngx_entries
                .iter()
                .any(|e| e.key == "PROTON_ENABLE_NGX_UPDATER" && e.value == "1")
        );
        assert!(!ngx_entries.iter().any(|e| e.key == "PROTON_DLSS_UPGRADE"));
        let env_vars = compute_managed_envvars_with(&ngx_mf, None, GpuVendor::Nvidia, |_, _| Vec::new(), &[]);
        assert!(
            env_vars
                .iter()
                .any(|m| m.key == "PROTON_ENABLE_NGX_UPDATER" && m.value == "1")
        );
        assert!(!env_vars.iter().any(|m| m.key == "PROTON_DLSS_UPGRADE"));
        assert!(
            env_vars
                .iter()
                .any(|m| m.key == "PROTON_STREAMLINE_UPGRADE" && m.value == "1")
        );
        assert!(
            env_vars
                .iter()
                .any(|m| m.key == "DXVK_NVAPI_DRS_NGX_DLSS_FG_OVERRIDE" && m.value == "on")
        );
        assert!(
            env_vars
                .iter()
                .any(|m| m.key == "DXVK_NVAPI_DRS_NGX_DLSSG_MULTI_FRAME_COUNT" && m.value == "2")
        );
    }

    #[test]
    fn test_dlss_model_compatibility() {
        assert!(is_dlss_capable_model("NVIDIA GeForce RTX 3080"));
        assert!(is_dlss_capable_model("NVIDIA GeForce RTX 2080 Ti"));
        assert!(is_dlss_capable_model("NVIDIA GeForce RTX 4090"));
        assert!(is_dlss_capable_model("Quadro RTX 6000"));
        assert!(is_dlss_capable_model("NVIDIA RTX A5000"));
        assert!(is_dlss_capable_model("NVIDIA TITAN RTX"));
        assert!(is_dlss_capable_model("NVIDIA TITAN V"));

        assert!(!is_dlss_capable_model("NVIDIA GeForce GTX 1080 Ti"));
        assert!(!is_dlss_capable_model("NVIDIA GeForce GTX 1660 Super"));
        assert!(!is_dlss_capable_model("NVIDIA GeForce GTX 980"));
        assert!(!is_dlss_capable_model("NVIDIA GeForce GT 1030"));
        assert!(!is_dlss_capable_model("AMD Radeon RX 7900 XTX"));

        assert!(is_frame_generation_capable_model("NVIDIA GeForce RTX 4090"));
        assert!(is_frame_generation_capable_model("NVIDIA GeForce RTX 5080"));
        assert!(is_frame_generation_capable_model("NVIDIA RTX 4000 Ada Generation"));
        assert!(!is_frame_generation_capable_model("NVIDIA GeForce RTX 3080"));
        assert!(!is_frame_generation_capable_model("NVIDIA GeForce RTX 2080"));

        assert!(is_multi_frame_generation_capable_model("NVIDIA GeForce RTX 5090"));
        assert!(is_multi_frame_generation_capable_model("NVIDIA Blackwell"));
        assert!(!is_multi_frame_generation_capable_model("NVIDIA GeForce RTX 4090"));
    }

    #[test]
    fn test_sync_from_custom_entries_and_reformat() {
        let mut mf = ManagedFeatures::extract(&[], false);
        let mut entries = vec![
            mk_entry("CUSTOM_VAR", "hello", true, true),
            mk_entry("MANGOHUD", "1", true, false),
            mk_entry(
                "DXVK_NVAPI_DRS_NGX_DLSS_SR_OVERRIDE_RENDER_PRESET_SELECTION",
                "render_preset_custom_99",
                true,
                false,
            ),
        ];

        mf.sync_from_entries(&entries);
        assert!(mf.mangohud.is_enabled());
        let dlss = mf.dlss.as_ref().expect("dlss should be set");
        assert_eq!(dlss.super_resolution.as_deref(), Some("render_preset_custom_99"));

        mf.apply_to_entries(&mut entries, false);

        let cfg = GameConfig {
            id: "12345".to_string(),
            title: "Test Game".to_string(),
            path: PathBuf::from("/dummy/12345.env"),
            icon_path: None,
            entries,
        };

        let formatted = cfg.format_content();
        assert!(formatted.contains("# DLSS overrides -----------------------"));
        assert!(
            formatted.contains("DXVK_NVAPI_DRS_NGX_DLSS_SR_OVERRIDE_RENDER_PRESET_SELECTION=render_preset_custom_99")
        );
        assert!(formatted.contains("# Custom envvars -----------------------"));
        assert!(formatted.contains("CUSTOM_VAR=hello"));
        assert!(!formatted.contains("# Custom envvars -----------------------\nMANGOHUD=1"));
    }

    #[test]
    fn test_cpu_topology_and_disable_smt() {
        // CPU list parsing
        assert_eq!(parse_cpu_list_string("0,8"), vec![0, 8]);
        assert_eq!(parse_cpu_list_string("0-3,8-11"), vec![0, 1, 2, 3, 8, 9, 10, 11]);
        assert_eq!(parse_cpu_list_string("0-7"), vec![0, 1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(parse_cpu_list_string("8,0,8,1"), vec![0, 1, 8]);
        assert_eq!(parse_cpu_list_string(""), Vec::<usize>::new());

        // CPU range formatting
        assert_eq!(format_cpu_ranges(&[0, 1, 2, 3, 4, 5, 6, 7]), "0-7");
        assert_eq!(format_cpu_ranges(&[0, 2, 4, 6]), "0,2,4,6");
        assert_eq!(format_cpu_ranges(&[0, 1, 4, 5]), "0,1,4,5");
        assert_eq!(format_cpu_ranges(&[0, 1, 2, 5, 6, 7, 9]), "0-2,5-7,9");
        assert_eq!(format_cpu_ranges(&[5]), "5");
        assert_eq!(format_cpu_ranges(&[]), "");

        // SMT Feature extraction variations
        let entries_enabled = vec![mk_entry("NEUTRON_DISABLE_SMT", "1", true, false)];
        let mf = ManagedFeatures::extract(&entries_enabled, false);
        assert_eq!(mf.disable_smt, FeatureState::Enabled("".into()));

        let entries_custom = vec![mk_entry("NEUTRON_DISABLE_SMT", "0-7", true, false)];
        let mf_custom = ManagedFeatures::extract(&entries_custom, false);
        assert_eq!(mf_custom.disable_smt, FeatureState::Enabled("".into()));

        let entries_disabled = vec![mk_entry("NEUTRON_DISABLE_SMT", "0", true, false)];
        let mf_disabled = ManagedFeatures::extract(&entries_disabled, false);
        assert_eq!(mf_disabled.disable_smt, FeatureState::Disabled);

        let entries_smt_zero = vec![mk_entry("NEUTRON_SMT", "0", true, false)];
        let mf_smt_zero = ManagedFeatures::extract(&entries_smt_zero, false);
        assert_eq!(mf_smt_zero.disable_smt, FeatureState::Enabled("".into()));

        let entries_smt_one = vec![mk_entry("NEUTRON_SMT", "1", true, false)];
        let mf_smt_one = ManagedFeatures::extract(&entries_smt_one, false);
        assert_eq!(mf_smt_one.disable_smt, FeatureState::Disabled);

        let entries_topology = vec![mk_entry("WINE_CPU_TOPOLOGY", "8:0,1,2,3,4,5,6,7", true, false)];
        let mf_topo = ManagedFeatures::extract(&entries_topology, false);
        assert_eq!(mf_topo.disable_smt, FeatureState::Enabled("".into()));

        let entries_topology_zero = vec![mk_entry("WINE_CPU_TOPOLOGY", "0", true, false)];
        let mf_topo_zero = ManagedFeatures::extract(&entries_topology_zero, false);
        assert_eq!(mf_topo_zero.disable_smt, FeatureState::Disabled);

        // SMT sync from custom entries
        let mut mf_sync = ManagedFeatures::extract(&[], false);
        let custom_entries = vec![mk_entry("NEUTRON_DISABLE_SMT", "0-7", true, false)];
        mf_sync.sync_from_entries(&custom_entries);
        assert_eq!(mf_sync.disable_smt, FeatureState::Enabled("".into()));

        let custom_topo_entries = vec![mk_entry("WINE_CPU_TOPOLOGY", "8:0,1,2,3,4,5,6,7", true, false)];
        let mut mf_sync_topo = ManagedFeatures::extract(&[], false);
        mf_sync_topo.sync_from_entries(&custom_topo_entries);
        assert_eq!(mf_sync_topo.disable_smt, FeatureState::Enabled("".into()));

        let custom_topo_zero = vec![mk_entry("WINE_CPU_TOPOLOGY", "0", true, false)];
        mf_sync_topo.sync_from_entries(&custom_topo_zero);
        assert_eq!(mf_sync_topo.disable_smt, FeatureState::Disabled);
    }

    #[test]
    fn test_disabled_env_entries_roundtrip() {
        let content = r#"
# Global configuration =====================================
# Random comment
# note = something
##DOUBLE=1
#MANGOHUD=1

# Custom envvars -----------------------
ENABLED_VAR=1
#FOO=bar
#QUOTED="hello world"
#EMPTY=""
# SPACED=42
"#;

        let temp_dir = std::env::temp_dir().join(format!("neutron_disabled_rt_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();
        let env_file = temp_dir.join("999999.env");
        std::fs::write(&env_file, content).unwrap();

        let cfg = GameConfig::load_from_file(&env_file).unwrap();
        assert_eq!(
            cfg.entries,
            vec![
                mk_entry("ENABLED_VAR", "1", true, true),
                mk_entry("FOO", "bar", false, true),
                mk_entry("QUOTED", "hello world", false, true),
                mk_entry("EMPTY", "", false, true),
                mk_entry("SPACED", "42", false, true),
            ]
        );

        let formatted = cfg.format_content();
        assert!(formatted.contains("# Custom envvars -----------------------\nENABLED_VAR=1\n#FOO=bar\n#QUOTED=\"hello world\"\n#EMPTY=\"\"\n#SPACED=42\n"));
        assert!(!formatted.contains("Random comment"));
        assert!(!formatted.contains("DOUBLE"));

        cfg.save().unwrap();
        let reloaded = GameConfig::load_from_file(&env_file).unwrap();
        assert_eq!(reloaded.entries, cfg.entries);
        assert_eq!(reloaded.format_content(), formatted);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_compute_effective_envvars_with_disabled_entries() {
        let temp_dir = std::env::temp_dir().join(format!("neutron_disabled_eff_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();

        std::fs::write(
            temp_dir.join("global.env"),
            "GLOBAL_ACTIVE=yes\n#GLOBAL_DISABLED=no\nSHARED_VAR=from_global\n",
        )
        .unwrap();
        std::fs::write(
            temp_dir.join("123456.env"),
            "OVERRIDE_ACTIVE=1\n#GAME_DISABLED=99\n#SHARED_VAR=disabled_override\n",
        )
        .unwrap();
        std::fs::write(temp_dir.join("123457.env"), "SHARED_VAR=from_game\n").unwrap();

        let envs_disabled_override = compute_effective_envvars_from_dir(&temp_dir, "123456");
        assert!(envs_disabled_override.contains(&("GLOBAL_ACTIVE".into(), "yes".into())));
        assert!(!envs_disabled_override.iter().any(|(k, _)| k == "GLOBAL_DISABLED"));
        assert!(envs_disabled_override.contains(&("OVERRIDE_ACTIVE".into(), "1".into())));
        assert!(!envs_disabled_override.iter().any(|(k, _)| k == "GAME_DISABLED"));
        assert!(envs_disabled_override.contains(&("SHARED_VAR".into(), "from_global".into())));

        let envs_active_override = compute_effective_envvars_from_dir(&temp_dir, "123457");
        assert!(envs_active_override.contains(&("SHARED_VAR".into(), "from_game".into())));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_is_key_overridden_in_entries() {
        let disabled_only = vec![mk_entry("DXVK_HDR", "1", false, true)];
        assert!(!is_key_overridden_in_entries(&disabled_only, "DXVK_HDR"));

        let enabled_with_spaces = vec![mk_entry(" DXVK_HDR ", "0", true, true)];
        assert!(is_key_overridden_in_entries(&enabled_with_spaces, "DXVK_HDR"));

        let disabled_and_enabled = vec![
            mk_entry("DXVK_HDR", "0", false, true),
            mk_entry("DXVK_HDR", "1", true, true),
        ];
        assert!(is_key_overridden_in_entries(&disabled_and_enabled, "DXVK_HDR"));
        assert!(!is_key_overridden_in_entries(
            &disabled_and_enabled,
            "PROTON_ENABLE_WAYLAND"
        ));
        assert!(!is_key_overridden_in_entries(&disabled_and_enabled, "   "));
    }

    #[test]
    fn test_compute_vram_envvars_with() {
        assert_eq!(
            compute_vram_envvars_with("2048", Some(10240), Some("0x10de:0x2206")),
            vec![
                ("VK_LOADER_LAYERS_ENABLE", "VK_LAYER_MESA_vram_report_limit".to_string()),
                ("VK_VRAM_REPORT_LIMIT_HEAP_SIZE", "8192".to_string()),
                ("VK_VRAM_REPORT_LIMIT_DEVICE_ID", "0x10de:0x2206".to_string()),
            ]
        );
        assert!(compute_vram_envvars_with("0", Some(10240), Some("0x10de:0x2206")).is_empty());
        assert!(compute_vram_envvars_with("10240", Some(10240), Some("0x10de:0x2206")).is_empty());
        assert!(compute_vram_envvars_with("12000", Some(10240), Some("0x10de:0x2206")).is_empty());
        assert!(compute_vram_envvars_with("2048", None, Some("0x10de:0x2206")).is_empty());
        assert!(compute_vram_envvars_with("2048", Some(10240), None).is_empty());
    }

    #[test]
    fn test_compute_managed_envvars_and_custom_override_roundtrip() {
        let mut global_mf = ManagedFeatures::extract(&[], true);
        global_mf.mangohud = FeatureState::Enabled("fps".into());
        global_mf.gamescope = FeatureState::Enabled("".into());
        global_mf.disable_smt = FeatureState::Enabled("".into());
        global_mf.reserve_vram = FeatureState::Enabled("2048".into());
        global_mf.shader_cache_size = FeatureState::Enabled("10240".into());
        global_mf.dlss = Some(DlssSettings {
            upgrade: Some(DlssUpgradeMode::NgxUpdater),
            streamline_upgrade: None,
            indicator: None,
            super_resolution: Some("render_preset_k".into()),
            ray_reconstruction: None,
            frame_generation: None,
            multi_frame_generation: None,
        });

        let mut game_mf = ManagedFeatures::extract(&[], false);
        game_mf.shader_cache_size = FeatureState::Enabled("4096".into());
        // Game turns off DLSS upgrade (suppressing global), inherits SR (None -> preset K), and sets FG.
        game_mf.dlss = Some(DlssSettings {
            upgrade: Some(DlssUpgradeMode::Off),
            streamline_upgrade: None,
            indicator: None,
            super_resolution: None,
            ray_reconstruction: None,
            frame_generation: Some("render_preset_latest".into()),
            multi_frame_generation: None,
        });

        let managed_vars = compute_managed_envvars_with(
            &global_mf,
            Some(&game_mf),
            GpuVendor::Amd,
            |mb, _v| compute_vram_envvars_with(mb, Some(10240), Some("0x1002:0x744c")),
            &[0, 1, 2, 3],
        );

        assert!(!managed_vars.iter().any(|m| m.key == "MANGOHUD"));
        assert!(managed_vars.contains(&ManagedEnvVar {
            key: "MANGOHUD_CONFIG".into(),
            value: "fps".into(),
            source: "MangoHud (Global)".into(),
            category: ManagedCategory::Wrapper,
            from_game_override: false,
        }));
        assert!(managed_vars.contains(&ManagedEnvVar {
            key: "ENABLE_GAMESCOPE_WSI".into(),
            value: "1".into(),
            source: "GameScope (Global)".into(),
            category: ManagedCategory::Wrapper,
            from_game_override: false,
        }));
        assert!(managed_vars.contains(&ManagedEnvVar {
            key: "WINE_CPU_TOPOLOGY".into(),
            value: "4:0,1,2,3".into(),
            source: "Disable SMT (Global)".into(),
            category: ManagedCategory::Wrapper,
            from_game_override: false,
        }));
        assert!(managed_vars.contains(&ManagedEnvVar {
            key: "VK_VRAM_REPORT_LIMIT_HEAP_SIZE".into(),
            value: "8192".into(),
            source: "Reserve VRAM headroom (Global)".into(),
            category: ManagedCategory::ManagedConfig,
            from_game_override: false,
        }));
        assert!(managed_vars.contains(&ManagedEnvVar {
            key: "MESA_SHADER_CACHE_MAX_SIZE".into(),
            value: "4096M".into(),
            source: "Shader cache size (Game override)".into(),
            category: ManagedCategory::ManagedConfig,
            from_game_override: true,
        }));
        assert!(!managed_vars.iter().any(|m| m.key == "PROTON_DLSS_UPGRADE"));
        assert!(!managed_vars.iter().any(|m| m.key == "PROTON_ENABLE_NGX_UPDATER"));
        assert!(managed_vars.contains(&ManagedEnvVar {
            key: "DXVK_NVAPI_DRS_NGX_DLSS_SR_OVERRIDE_RENDER_PRESET_SELECTION".into(),
            value: "render_preset_k".into(),
            source: "DLSS overrides (Super Resolution) (Global)".into(),
            category: ManagedCategory::ManagedConfig,
            from_game_override: false,
        }));
        assert!(managed_vars.contains(&ManagedEnvVar {
            key: "DXVK_NVAPI_DRS_NGX_DLSS_FG_OVERRIDE_RENDER_PRESET_SELECTION".into(),
            value: "render_preset_latest".into(),
            source: "DLSS overrides (Frame Generation) (Game override)".into(),
            category: ManagedCategory::ManagedConfig,
            from_game_override: true,
        }));

        // Custom override of managed envvar persists cleanly across save/load and wins in effective envvars.
        let temp_dir = std::env::temp_dir().join(format!("neutron_managed_override_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();

        let global_cfg = GameConfig {
            id: "global".into(),
            title: "Global".into(),
            path: temp_dir.join("global.env"),
            icon_path: None,
            entries: vec![
                mk_entry("NEUTRON_WRAPPERS", "mangohud", true, false),
                mk_entry("MANGOHUD_CONFIG", "fps", true, false),
                mk_entry("MANGOHUD_CONFIG", "cpu_temp", true, true),
            ],
        };
        global_cfg.save().unwrap();
        let reloaded = GameConfig::load_from_file(&global_cfg.path).unwrap();
        let reloaded_mf = ManagedFeatures::extract(&reloaded.entries, true);
        assert_eq!(reloaded_mf.mangohud, FeatureState::Enabled("fps".into()));
        assert!(
            reloaded
                .entries
                .iter()
                .any(|e| e.is_custom && e.key == "MANGOHUD_CONFIG" && e.value == "cpu_temp")
        );

        let effective = compute_effective_envvars_from_dir(&temp_dir, "global");
        assert!(!effective.iter().any(|(k, _)| k == "MANGOHUD"));
        assert!(effective.contains(&("MANGOHUD_CONFIG".into(), "cpu_temp".into())));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_custom_wrappers_roundtrip_and_effective_resolution() {
        let temp_dir = std::env::temp_dir().join(format!("neutron_custom_wrappers_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();

        let mut global_mf = ManagedFeatures::extract(&[], true);
        global_mf.add_custom_wrapper("prime_run", "prime-run %command%");
        global_mf.add_custom_wrapper("obs_gamecapture", "obs-gamecapture %command%");
        let mut global_entries = Vec::new();
        global_mf.apply_to_entries(&mut global_entries, true);
        let global_cfg = GameConfig {
            id: "global".into(),
            title: "Global".into(),
            path: temp_dir.join("global.env"),
            icon_path: None,
            entries: global_entries,
        };
        global_cfg.save().unwrap();

        let mut game_mf = ManagedFeatures::extract(&[], false);
        game_mf.disabled_custom_wrappers = vec!["prime_run".into()];
        game_mf.add_custom_wrapper("strace", "strace -f %command%");
        let mut game_entries = Vec::new();
        game_mf.apply_to_entries(&mut game_entries, false);
        assert!(
            game_entries
                .iter()
                .any(|e| e.key == "NEUTRON_WRAPPER_STRACE" && e.value == "strace -f %command%")
        );
        assert!(
            game_entries
                .iter()
                .any(|e| e.key == "NEUTRON_WRAPPERS" && e.value == "-prime_run,strace")
        );

        let game_cfg = GameConfig {
            id: "12345".into(),
            title: "Test".into(),
            path: temp_dir.join("12345.env"),
            icon_path: None,
            entries: game_entries,
        };
        game_cfg.save().unwrap();

        let reloaded_global = GameConfig::load_from_file(&global_cfg.path).unwrap();
        let reloaded_game = GameConfig::load_from_file(&game_cfg.path).unwrap();
        let g_mf = ManagedFeatures::extract(&reloaded_global.entries, true);
        let gm_mf = ManagedFeatures::extract(&reloaded_game.entries, false);

        assert_eq!(
            g_mf.custom_wrappers,
            vec![
                CustomWrapper {
                    name: "prime_run".into(),
                    template: "prime-run %command%".into()
                },
                CustomWrapper {
                    name: "obs_gamecapture".into(),
                    template: "obs-gamecapture %command%".into()
                },
            ]
        );
        assert_eq!(gm_mf.disabled_custom_wrappers, vec!["prime_run".to_string()]);
        assert_eq!(
            gm_mf.custom_wrappers,
            vec![CustomWrapper {
                name: "strace".into(),
                template: "strace -f %command%".into()
            }]
        );
        assert_eq!(
            compute_effective_custom_wrappers(Some(&g_mf), Some(&gm_mf)),
            vec!["obs-gamecapture %command%", "strace -f %command%"]
        );

        // Case-insensitive NEUTRON_WRAPPER_FOOBAR & NEUTRON_WRAPPERS matching
        let ci_path = temp_dir.join("99999.env");
        std::fs::write(
            &ci_path,
            "neutron_wrapper_foobar=\"foobar %command%\"\nNEUTRON_WRAPPERS=\"MangoHud,FooBar\"\n",
        )
        .unwrap();
        let ci_cfg = GameConfig::load_from_file(&ci_path).unwrap();
        let ci_mf = ManagedFeatures::extract(&ci_cfg.entries, false);
        assert_eq!(ci_mf.mangohud, FeatureState::Enabled(String::new()));
        assert_eq!(
            ci_mf.custom_wrappers,
            vec![CustomWrapper {
                name: "foobar".into(),
                template: "foobar %command%".into()
            }]
        );
        assert_eq!(
            ci_mf.normalized_wrapper_order(),
            vec![WrapperToken::MangoHud, WrapperToken::Custom("foobar".into())]
        );

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_wrapper_order_move_remove_and_roundtrip() {
        let mut mf = ManagedFeatures::extract(&[], true);
        mf.gamemode = FeatureState::Enabled(String::new());
        mf.mangohud = FeatureState::Enabled("fps".into());
        mf.add_custom_wrapper("prime_run", "prime-run %command%");
        mf.add_custom_wrapper("obs", "obs-gamecapture %command%");

        // Move mangohud before gamemode, and obs before prime_run.
        mf.move_wrapper(&WrapperToken::MangoHud, &WrapperToken::GameMode);
        mf.move_wrapper(
            &WrapperToken::Custom("obs".into()),
            &WrapperToken::Custom("prime_run".into()),
        );

        assert_eq!(
            mf.normalized_wrapper_order(),
            vec![
                WrapperToken::MangoHud,
                WrapperToken::GameMode,
                WrapperToken::Custom("obs".into()),
                WrapperToken::Custom("prime_run".into()),
            ]
        );

        // Removing prime_run removes only prime_run, leaving obs untouched.
        mf.remove_custom_wrapper("prime_run");
        assert_eq!(
            mf.custom_wrappers,
            vec![CustomWrapper {
                name: "obs".into(),
                template: "obs-gamecapture %command%".into()
            }]
        );
        assert_eq!(
            mf.normalized_wrapper_order(),
            vec![
                WrapperToken::MangoHud,
                WrapperToken::GameMode,
                WrapperToken::Custom("obs".into()),
            ]
        );

        // Persist and reload from entries.
        let mut entries = Vec::new();
        mf.apply_to_entries(&mut entries, true);
        let reloaded = ManagedFeatures::extract(&entries, true);
        assert_eq!(
            reloaded.normalized_wrapper_order(),
            vec![
                WrapperToken::MangoHud,
                WrapperToken::GameMode,
                WrapperToken::Custom("obs".into()),
            ]
        );
    }

    #[test]
    fn test_game_wrapper_reordering_plus_minus_and_config_only_override() {
        let mut global_mf = ManagedFeatures::extract(&[], true);
        global_mf.add_custom_wrapper("a", "a %command%");
        global_mf.add_custom_wrapper("b", "b %command%");
        global_mf.add_custom_wrapper("c", "c %command%");
        global_mf.gamemode = FeatureState::Enabled("-r".into());
        global_mf.mangohud = FeatureState::Enabled("fps".into());
        global_mf.wrapper_order = vec![
            WrapperToken::Custom("a".into()),
            WrapperToken::Custom("b".into()),
            WrapperToken::Custom("c".into()),
            WrapperToken::GameMode,
            WrapperToken::MangoHud,
        ];

        // Spec example: global a,b,c with game -a,+b,d -> c,b,d (plus inherited gamemode, mangohud).
        let entries = vec![
            EnvEntry {
                enabled: true,
                key: "NEUTRON_WRAPPERS".into(),
                value: "-a,+b,d".into(),
                comment_above: None,
                is_custom: false,
            },
            EnvEntry {
                enabled: true,
                key: "NEUTRON_WRAPPER_D".into(),
                value: "d %command%".into(),
                comment_above: None,
                is_custom: false,
            },
            // Config-only override of inherited gamemode and mangohud (including explicit empty reset).
            EnvEntry {
                enabled: true,
                key: "NEUTRON_WRAPPER_GAMEMODE".into(),
                value: "gamemoderun -d %command%".into(),
                comment_above: None,
                is_custom: false,
            },
            EnvEntry {
                enabled: true,
                key: "MANGOHUD_CONFIG".into(),
                value: "".into(),
                comment_above: None,
                is_custom: false,
            },
        ];
        let mut game_mf = ManagedFeatures::extract(&entries, false);
        assert_eq!(game_mf.gamemode, FeatureState::Enabled("-d".into()));
        assert_eq!(game_mf.mangohud, FeatureState::Enabled(String::new()));
        assert_eq!(
            resolve_effective_wrapper_order(Some(&global_mf), Some(&game_mf)),
            vec![
                WrapperToken::Custom("c".into()),
                WrapperToken::GameMode,
                WrapperToken::MangoHud,
                WrapperToken::Custom("b".into()),
                WrapperToken::Custom("d".into()),
            ]
        );

        // Reordering active list directly uses minimal `+` suffix operations.
        let desired = vec![
            WrapperToken::Custom("d".into()),
            WrapperToken::Custom("c".into()),
            WrapperToken::GameMode,
            WrapperToken::MangoHud,
            WrapperToken::Custom("b".into()),
        ];
        game_mf.apply_reordered_game_wrappers(Some(&global_mf), &desired);
        assert_eq!(
            resolve_effective_wrapper_order(Some(&global_mf), Some(&game_mf)),
            desired
        );

        let mut out = Vec::new();
        game_mf.apply_to_entries(&mut out, false);
        let cfg = GameConfig {
            id: "12345".into(),
            title: "Test".into(),
            path: std::path::PathBuf::from("12345.env"),
            icon_path: None,
            entries: out.clone(),
        };
        let text = cfg.format_content();
        assert!(text.contains("MANGOHUD_CONFIG=\"\""));
        assert!(text.contains("NEUTRON_WRAPPER_GAMEMODE=\"gamemoderun -d %command%\""));
        let reparsed = ManagedFeatures::extract(&out, false);
        assert_eq!(reparsed.mangohud, FeatureState::Enabled(String::new()));
        assert_eq!(reparsed.gamemode, FeatureState::Enabled("-d".into()));
        assert_eq!(
            resolve_effective_wrapper_order(Some(&global_mf), Some(&reparsed)),
            desired
        );
    }
}
