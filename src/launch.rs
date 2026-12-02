use std::env;
use std::ffi::OsString;
use std::fs;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

static ORIGINAL_RENDERER_ENV: OnceLock<(Option<OsString>, Option<OsString>)> = OnceLock::new();

/// Forces GTK4 to render with Cairo in software so Steam's preloaded overlay
/// hooks (OpenGL/Vulkan) do not paint Steam's performance monitor onto
/// Neutron's pre-launch windows. Must be called before GTK initializes.
pub fn enable_software_renderer_for_ui() {
    ORIGINAL_RENDERER_ENV.get_or_init(|| (env::var_os("GSK_RENDERER"), env::var_os("GDK_DISABLE")));
    unsafe {
        env::set_var("GSK_RENDERER", "cairo");
        env::set_var("GDK_DISABLE", "gl:vulkan");
    }
}

fn apply_restored_renderer_env(
    cmd: &mut Command,
    original: &(Option<OsString>, Option<OsString>),
    effective: &[(String, String)],
) {
    let vars = [("GSK_RENDERER", &original.0), ("GDK_DISABLE", &original.1)];
    for (key, orig_val) in vars {
        if effective.iter().any(|(k, _)| k == key) {
            continue;
        }
        match orig_val {
            Some(val) => {
                cmd.env(key, val);
            }
            None => {
                cmd.env_remove(key);
            }
        }
    }
}

const APPIMAGE_RESTORE_VARS: &[&str] = &[
    "PATH",
    "LD_LIBRARY_PATH",
    "XDG_DATA_DIRS",
    "GDK_BACKEND",
    "GDK_PIXBUF_MODULE_FILE",
    "GDK_PIXBUF_MODULEDIR",
    "GTK_PATH",
    "GTK_EXE_PREFIX",
    "GTK_DATA_PREFIX",
    "GTK_IM_MODULE_FILE",
    "GTK_THEME",
    "GSETTINGS_SCHEMA_DIR",
    "GI_TYPELIB_PATH",
    "GIO_EXTRA_MODULES",
];

fn restore_appimage_env_for_child(cmd: &mut Command, effective: &[(String, String)]) {
    if env::var_os("NEUTRON_APPIMAGE_ENV").is_none() {
        return;
    }

    cmd.env_remove("NEUTRON_APPIMAGE_ENV");
    for var in APPIMAGE_RESTORE_VARS {
        let orig_key = format!("NEUTRON_ORIG_{}", var);
        let unset_key = format!("NEUTRON_UNSET_{}", var);
        cmd.env_remove(&orig_key);
        cmd.env_remove(&unset_key);

        if effective.iter().any(|(k, _)| k == var) {
            continue;
        }

        if let Some(orig_val) = env::var_os(&orig_key) {
            cmd.env(var, orig_val);
        } else if env::var_os(&unset_key).is_some() {
            cmd.env_remove(var);
        }
    }
}

fn restore_renderer_env_for_child(cmd: &mut Command, effective: &[(String, String)]) {
    if let Some(original) = ORIGINAL_RENDERER_ENV.get() {
        apply_restored_renderer_env(cmd, original, effective);
    }
    restore_appimage_env_for_child(cmd, effective);
}

use clap::{Parser, Subcommand};

use crate::config::{
    FeatureState, GameConfig, ManagedFeatures, compute_effective_envvars, get_config_dir, is_command_available,
    parse_vdf_key,
};

pub const PROTON_VERBS: &[&str] = &[
    "waitforexitandrun",
    "run",
    "runinprefix",
    "destroyprefix",
    "getcompatpath",
    "getnativepath",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchMode {
    /// Non-game Proton setup/query verb (getcompatpath, runinprefix, destroyprefix, etc.).
    /// Runs silently without GTK, immediately execs Proton.
    CompatVerb { verb: String, args: Vec<String> },
    /// Silent game/installer execution (verb == "run" or install script like iscriptevaluator.exe).
    /// Runs silently without GTK, immediately execs Proton with game env.
    SilentGame {
        verb: String,
        app_id: String,
        args: Vec<String>,
    },
    /// Interactive game launch via Steam compatibility tool (waitforexitandrun).
    /// Shows pre-launch countdown overlay once before launching the game.
    CompatGame {
        verb: String,
        app_id: String,
        args: Vec<String>,
    },
    /// Interactive game launch via Steam Launch Options (neutron launch %command%).
    /// Shows pre-launch countdown overlay with environment overrides for arbitrary game commands.
    CommandWrap { app_id: String, command: Vec<String> },
    /// Explicit preview/test mode from CLI (--test [app_id]).
    Preview { app_id: String },
    /// Standalone Settings Manager GUI (neutron with no args).
    Manager,
}

pub fn is_helper_binary(args: &[String]) -> bool {
    for arg in args {
        let lower = arg.to_lowercase();
        if lower.contains("iscriptevaluator")
            || lower.contains("legacycompat")
            || lower.contains("dxsetup")
            || lower.contains("vcredist")
            || lower.contains("installscript")
        {
            return true;
        }
    }
    false
}

#[derive(Parser, Debug, Clone, PartialEq, Eq)]
#[command(
    name = "neutron",
    about = "Steam Proton compatibility tool and environment manager UI",
    version,
    disable_version_flag = true,
    disable_help_subcommand = true
)]
pub struct Cli {
    /// Test and preview the pre-launch countdown overlay for a Steam App ID
    #[arg(short = 't', long = "test", num_args = 0..=1, value_name = "APP_ID")]
    pub test: Option<Option<String>>,

    /// Print version
    #[arg(short = 'v', long = "version", action = clap::ArgAction::Version)]
    pub version: (),

    #[command(subcommand)]
    pub command: Option<SteamCommand>,
}

#[derive(Subcommand, Debug, Clone, PartialEq, Eq)]
pub enum SteamCommand {
    /// Run prerequisite install scripts silently without GUI (used by Steam)
    #[command(
        name = "run",
        about = "Run prerequisite install scripts silently without GUI (used by Steam)",
        after_help = "\
\x1b[1m\x1b[4mEnvironment Variables:\x1b[0m
  STEAM_COMPAT_APP_ID               Steam App ID for the game
  STEAM_COMPAT_DATA_PATH            Path to Proton prefix directory (.../compatdata/<appid>)
  STEAM_COMPAT_CLIENT_INSTALL_PATH  Path to Steam client installation
  STEAM_COMPAT_TOOL_PATHS           Colon-separated search paths for Proton tools"
    )]
    Run {
        /// Script evaluator or helper binary and its arguments (e.g. iscriptevaluator.exe)
        #[arg(
            trailing_var_arg = true,
            allow_hyphen_values = true,
            required = true,
            value_name = "COMMAND"
        )]
        command: Vec<String>,
    },
    /// Launch the game executable with the pre-launch countdown overlay (used by Steam)
    #[command(
        name = "waitforexitandrun",
        about = "Launch game executable with pre-launch countdown overlay (used by Steam)",
        after_help = "\
\x1b[1m\x1b[4mEnvironment Variables:\x1b[0m
  STEAM_COMPAT_APP_ID            Steam App ID for the game
  STEAM_COMPAT_DATA_PATH         Path to Proton prefix directory (.../compatdata/<appid>)
  STEAM_COMPAT_INSTALL_PATH      Path to game installation folder (.../steamapps/common/<game>)"
    )]
    Waitforexitandrun {
        /// Game executable to launch and its command-line arguments
        #[arg(
            trailing_var_arg = true,
            allow_hyphen_values = true,
            required = true,
            value_name = "COMMAND"
        )]
        command: Vec<String>,
    },
    /// Launch game via Steam Launch Options (%command%) with environment overrides
    #[command(
        name = "launch",
        about = "Launch game via Steam Launch Options (%command%) with environment overrides",
        after_help = "\
\x1b[1m\x1b[4mEnvironment Variables:\x1b[0m
  SteamAppId, SteamGameId        Steam App ID / Game ID (set by Steam for %command%)
  STEAM_COMPAT_APP_ID            Steam App ID for Proton games (if running via Proton)
  STEAM_COMPAT_DATA_PATH         Path to Proton prefix directory (.../compatdata/<appid>)
  STEAM_COMPAT_INSTALL_PATH      Path to game installation folder (.../steamapps/common/<game>)"
    )]
    Launch {
        /// Game command or executable to launch (e.g. %command%) and its arguments
        #[arg(
            trailing_var_arg = true,
            allow_hyphen_values = true,
            required = true,
            value_name = "COMMAND"
        )]
        command: Vec<String>,
    },
    /// Other Proton compatibility verbs or direct game commands
    #[command(external_subcommand)]
    External(Vec<String>),
}

pub fn detect_mode_from_cli(cli: &Cli) -> LaunchMode {
    if let Some(ref opt_app_id) = cli.test {
        let app_id = match opt_app_id {
            Some(id) if !id.trim().is_empty() => id.trim().to_string(),
            _ => {
                let resolved = resolve_app_id(&[]);
                if !resolved.is_empty() {
                    resolved
                } else {
                    "3669870".to_string()
                }
            }
        };
        return LaunchMode::Preview { app_id };
    }

    if let Some(ref cmd) = cli.command {
        match cmd {
            SteamCommand::Run { command } => {
                let verb = "run".to_string();
                let full_args = command.clone();
                let app_id = resolve_app_id(&full_args);
                return LaunchMode::SilentGame {
                    verb,
                    app_id,
                    args: full_args,
                };
            }
            SteamCommand::Waitforexitandrun { command } => {
                let verb = "waitforexitandrun".to_string();
                let full_args = command.clone();
                let app_id = resolve_app_id(&full_args);

                if is_helper_binary(&full_args) {
                    return LaunchMode::SilentGame {
                        verb,
                        app_id,
                        args: full_args,
                    };
                }

                return LaunchMode::CompatGame {
                    verb,
                    app_id,
                    args: full_args,
                };
            }
            SteamCommand::Launch { command } => {
                let full_args = command.clone();
                let app_id = resolve_app_id(&full_args);
                return LaunchMode::CommandWrap {
                    app_id,
                    command: full_args,
                };
            }
            SteamCommand::External(args) => {
                if !args.is_empty() {
                    let first_arg = &args[0];
                    if PROTON_VERBS.contains(&first_arg.as_str()) {
                        let verb = first_arg.clone();
                        let game_args = args[1..].to_vec();
                        return LaunchMode::CompatVerb { verb, args: game_args };
                    }
                }
            }
        }
    }

    // No command arguments provided:
    // If running in a Steam environment with App ID, show countdown preview for that game.
    // Otherwise open the Standalone Settings Manager.
    let resolved_id = resolve_app_id(&[]);
    if !resolved_id.is_empty() {
        LaunchMode::Preview { app_id: resolved_id }
    } else {
        LaunchMode::Manager
    }
}

pub fn detect_mode(args: &[String]) -> LaunchMode {
    match Cli::try_parse_from(args) {
        Ok(cli) => detect_mode_from_cli(&cli),
        Err(err) => err.exit(),
    }
}

pub fn resolve_app_id(game_args: &[String]) -> String {
    // 1. STEAM_COMPAT_APP_ID (set by Steam for compatibility tools)
    if let Ok(id) = env::var("STEAM_COMPAT_APP_ID") {
        let trimmed = id.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }

    // 2. SteamAppId / SteamGameId (set by Steam for %command% Launch Options)
    if let Ok(id) = env::var("SteamAppId") {
        let trimmed = id.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    if let Ok(id) = env::var("SteamGameId") {
        let trimmed = id.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }

    // 3. STEAM_COMPAT_DATA_PATH (e.g. .../compatdata/3669870)
    if let Ok(data_path) = env::var("STEAM_COMPAT_DATA_PATH") {
        if let Some(folder_name) = Path::new(&data_path).file_name().and_then(|n| n.to_str()) {
            let trimmed = folder_name.trim();
            if !trimmed.is_empty() && trimmed.chars().all(|c| c.is_ascii_digit()) {
                return trimmed.to_string();
            }
        }
    }

    // 4. STEAM_COMPAT_INSTALL_PATH (e.g. .../common/CONTROL Resonant)
    if let Ok(install_path) = env::var("STEAM_COMPAT_INSTALL_PATH") {
        if let Some(deduced) = deduce_app_id_from_path(Path::new(&install_path)) {
            return deduced;
        }
    }

    // 5. Scan game_args for executable or folder path
    for arg in game_args {
        if arg.contains("steamapps") || arg.ends_with(".exe") || arg.starts_with('/') {
            if let Some(deduced) = deduce_app_id_from_path(Path::new(arg)) {
                return deduced;
            }
        }
    }

    String::new()
}

pub fn deduce_app_id_from_path(path: &Path) -> Option<String> {
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let mut current = canonical.as_path();
    while let Some(parent) = current.parent() {
        if let Some(name) = parent.file_name().and_then(|n| n.to_str()) {
            if name == "common" {
                if let Some(game_dir) = current.file_name().and_then(|n| n.to_str()) {
                    if let Some(steamapps) = parent.parent() {
                        if let Ok(entries) = fs::read_dir(steamapps) {
                            for entry in entries.flatten() {
                                let p = entry.path();
                                if let Some(fname) = p.file_name().and_then(|n| n.to_str()) {
                                    if fname.starts_with("appmanifest_") && fname.ends_with(".acf") {
                                        if let Ok(content) = fs::read_to_string(&p) {
                                            if let Some(idir) = parse_vdf_key(&content, "installdir") {
                                                if idir.eq_ignore_ascii_case(game_dir) {
                                                    let appid = fname
                                                        .trim_start_matches("appmanifest_")
                                                        .trim_end_matches(".acf");
                                                    return Some(appid.to_string());
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        current = parent;
    }
    None
}

pub fn split_args(input: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        match ch {
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            '\\' if !in_single => {
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            }
            c if c.is_whitespace() && !in_single && !in_double => {
                if !current.is_empty() {
                    args.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() {
        args.push(current);
    }
    args
}

pub fn get_steam_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let home = env::var("HOME").ok().unwrap_or_default();

    if let Ok(client_path) = env::var("STEAM_COMPAT_CLIENT_INSTALL_PATH") {
        if !client_path.is_empty() {
            let p = PathBuf::from(client_path);
            if p.is_dir() {
                roots.push(p);
            }
        }
    }

    if let Ok(xdg_data) = env::var("XDG_DATA_HOME") {
        if !xdg_data.is_empty() {
            let p = PathBuf::from(xdg_data).join("Steam");
            if p.is_dir() && !roots.contains(&p) {
                roots.push(p);
            }
        }
    }

    let default_candidates = [
        PathBuf::from(&home).join(".local/share/Steam"),
        PathBuf::from(&home).join(".steam/steam"),
        PathBuf::from(&home).join(".steam/root"),
        PathBuf::from("/usr/share/steam"),
        PathBuf::from("/usr/local/share/steam"),
    ];
    for p in default_candidates {
        if p.is_dir() && !roots.contains(&p) {
            roots.push(p);
        }
    }
    roots
}

pub fn get_compat_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for root in get_steam_roots() {
        let cd = root.join("compatibilitytools.d");
        if cd.is_dir() && !dirs.contains(&cd) {
            dirs.push(cd);
        }
    }
    for sys in [
        PathBuf::from("/usr/share/steam/compatibilitytools.d"),
        PathBuf::from("/usr/local/share/steam/compatibilitytools.d"),
    ] {
        if sys.is_dir() && !dirs.contains(&sys) {
            dirs.push(sys);
        }
    }
    dirs
}

pub fn get_steamapps_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(compat_install) = env::var("STEAM_COMPAT_INSTALL_PATH") {
        if let Some(parent2) = Path::new(&compat_install).parent().and_then(|p| p.parent()) {
            if parent2.is_dir() {
                dirs.push(parent2.to_path_buf());
            }
        }
    }

    for root in get_steam_roots() {
        let sa = root.join("steamapps");
        if sa.is_dir() && !dirs.contains(&sa) {
            dirs.push(sa.clone());
        }
        let vdf = sa.join("libraryfolders.vdf");
        if vdf.is_file() {
            if let Ok(content) = fs::read_to_string(&vdf) {
                for line in content.lines() {
                    let trimmed = line.trim();
                    if trimmed.starts_with("\"path\"") {
                        if let Some((_, p_val)) = trimmed.split_once("\"path\"") {
                            let p = p_val.trim().trim_matches('"');
                            let lib_sa = PathBuf::from(p).join("steamapps");
                            if lib_sa.is_dir() && !dirs.contains(&lib_sa) {
                                dirs.push(lib_sa);
                            }
                        }
                    }
                }
            }
        }
    }
    dirs
}

pub fn get_app_install_dir(app_id: &str) -> Option<PathBuf> {
    let manifest_name = format!("appmanifest_{}.acf", app_id);
    for sa in get_steamapps_dirs() {
        let manifest_path = sa.join(&manifest_name);
        if manifest_path.is_file() {
            if let Ok(content) = fs::read_to_string(&manifest_path) {
                if let Some(idir) = parse_vdf_key(&content, "installdir") {
                    let candidate = sa.join("common").join(&idir);
                    if candidate.is_dir() {
                        return Some(candidate);
                    }
                }
            }
        }
    }
    None
}

pub fn find_proton_dir(preferred_version: Option<&str>) -> Option<PathBuf> {
    if let Ok(p) = env::var("PROTON_PATH") {
        let pb = PathBuf::from(p);
        if is_executable(&pb.join("proton")) {
            return Some(pb);
        }
    }

    let cdirs = get_compat_dirs();
    let sdirs = get_steamapps_dirs();

    if let Some(version) = preferred_version {
        if !version.trim().is_empty() {
            let ver = version.trim();
            for base in &cdirs {
                let candidate = base.join(ver);
                if is_executable(&candidate.join("proton")) {
                    return Some(candidate);
                }
            }
            for base in &sdirs {
                let candidate = base.join("common").join(ver);
                if is_executable(&candidate.join("proton")) {
                    return Some(candidate);
                }
            }
        }
    }

    for base in &cdirs {
        for name in &["proton-cachyos-slr", "proton-cachyos-native"] {
            let candidate = base.join(name);
            if is_executable(&candidate.join("proton")) {
                return Some(candidate);
            }
        }
    }

    for base in &sdirs {
        for name in &["Proton - Experimental", "Proton Hotfix"] {
            let candidate = base.join("common").join(name);
            if is_executable(&candidate.join("proton")) {
                return Some(candidate);
            }
        }
    }

    for base in &cdirs {
        if let Ok(entries) = fs::read_dir(base) {
            let mut ge_candidates = Vec::new();
            for entry in entries.flatten() {
                let path = entry.path();
                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    if name.starts_with("GE-Proton") && is_executable(&path.join("proton")) {
                        ge_candidates.push(path);
                    }
                }
            }
            ge_candidates.sort();
            ge_candidates.reverse();
            if let Some(best) = ge_candidates.into_iter().next() {
                return Some(best);
            }
        }
    }

    for base in &sdirs {
        let common = base.join("common");
        if let Ok(entries) = fs::read_dir(&common) {
            let mut proton_candidates = Vec::new();
            for entry in entries.flatten() {
                let path = entry.path();
                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    if name.starts_with("Proton ") && is_executable(&path.join("proton")) {
                        proton_candidates.push(path);
                    }
                }
            }
            proton_candidates.sort();
            proton_candidates.reverse();
            if let Some(best) = proton_candidates.into_iter().next() {
                return Some(best);
            }
        }
    }

    None
}

pub fn find_slr_dir(proton_dir: &Path) -> Option<PathBuf> {
    let manifest_path = proton_dir.join("toolmanifest.vdf");
    if manifest_path.is_file() {
        if let Ok(content) = fs::read_to_string(&manifest_path) {
            if let Some(appid) = parse_vdf_key(&content, "require_tool_appid") {
                return get_app_install_dir(&appid);
            }
        }
    }
    None
}

pub fn ensure_app_id_envvars(app_id: &str) {
    let trimmed = app_id.trim();
    if trimmed.is_empty() {
        return;
    }

    for var in ["STEAM_COMPAT_APP_ID", "SteamAppId", "SteamGameId"] {
        let missing = match env::var(var) {
            Ok(val) => val.trim().is_empty(),
            Err(_) => true,
        };
        if missing {
            unsafe {
                env::set_var(var, trimmed);
            }
        }
    }
}

fn steamapps_parent_dir(path: &Path) -> Option<String> {
    let mut current = path;
    while let Some(parent) = current.parent() {
        if parent.file_name().and_then(|n| n.to_str()) == Some("common") {
            if let Some(steamapps) = parent.parent() {
                if steamapps.file_name().and_then(|n| n.to_str()) == Some("steamapps") {
                    return Some(steamapps.to_string_lossy().to_string());
                }
            }
        }
        current = parent;
    }
    None
}

pub fn setup_tool_paths(proton_dir: &Path, slr_dir: Option<&Path>) {
    let mut paths = vec![proton_dir.to_string_lossy().to_string()];
    if let Some(slr) = slr_dir {
        paths.push(slr.to_string_lossy().to_string());
    }
    if let Ok(existing) = env::var("STEAM_COMPAT_TOOL_PATHS") {
        if !existing.trim().is_empty() {
            paths.push(existing);
        }
    }
    unsafe {
        env::set_var("STEAM_COMPAT_TOOL_PATHS", paths.join(":"));
    }

    let mut lib_paths: Vec<String> = Vec::new();
    if let Ok(existing_libs) = env::var("STEAM_COMPAT_LIBRARY_PATHS") {
        for entry in existing_libs.split(':') {
            let trimmed = entry.trim();
            if !trimmed.is_empty() && !lib_paths.iter().any(|p| p == trimmed) {
                lib_paths.push(trimmed.to_string());
            }
        }
    }

    let install_path = env::var("STEAM_COMPAT_INSTALL_PATH").ok();
    let candidate_dirs = [install_path.as_deref().map(Path::new), Some(proton_dir), slr_dir];
    for candidate in candidate_dirs.into_iter().flatten() {
        if let Some(sa) = steamapps_parent_dir(candidate) {
            if !lib_paths.iter().any(|p| p == &sa) {
                lib_paths.push(sa);
            }
        }
    }

    if !lib_paths.is_empty() {
        unsafe {
            env::set_var("STEAM_COMPAT_LIBRARY_PATHS", lib_paths.join(":"));
        }
    }

    if let Ok(service) = env::var("STEAM_COMPAT_LAUNCHER_SERVICE") {
        if service.trim() == "auto" {
            unsafe {
                env::set_var("STEAM_COMPAT_LAUNCHER_SERVICE", "proton");
            }
        }
    }
}

pub fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(meta) = fs::metadata(path) {
        meta.is_file() && (meta.permissions().mode() & 0o111) != 0
    } else {
        false
    }
}

fn load_managed_features_from_dir(
    config_dir: &Path,
    app_id: &str,
) -> (Option<ManagedFeatures>, Option<ManagedFeatures>) {
    let global_cfg = GameConfig::load_from_file(&config_dir.join("global.env")).ok();
    let game_cfg = if !app_id.is_empty() {
        GameConfig::load_from_file(&config_dir.join(format!("{}.env", app_id))).ok()
    } else {
        None
    };

    let global_mf = global_cfg.as_ref().map(|c| ManagedFeatures::extract(&c.entries, true));
    let game_mf = game_cfg.as_ref().map(|c| ManagedFeatures::extract(&c.entries, false));
    (global_mf, game_mf)
}

fn load_managed_features(app_id: &str) -> (Option<ManagedFeatures>, Option<ManagedFeatures>) {
    load_managed_features_from_dir(&get_config_dir(), app_id)
}

fn preferred_proton_version<'a>(
    global_mf: &'a Option<ManagedFeatures>,
    game_mf: &'a Option<ManagedFeatures>,
) -> Option<&'a str> {
    game_mf
        .as_ref()
        .and_then(|g| g.proton_version.as_deref())
        .or_else(|| global_mf.as_ref().and_then(|g| g.proton_version.as_deref()))
}

fn build_proton_command(proton_dir: &Path, slr_dir: Option<&Path>, verb: &str, args: &[String]) -> Vec<String> {
    let proton_bin = proton_dir.join("proton");
    let mut proton_full_args = vec![proton_bin.to_string_lossy().to_string(), verb.to_string()];
    proton_full_args.extend(args.iter().cloned());

    let slr_entry = slr_dir.map(|d| d.join("_v2-entry-point"));
    let use_slr =
        env::var("PRESSURE_VESSEL_RUNTIME").is_err() && slr_entry.as_ref().map(|e| is_executable(e)).unwrap_or(false);

    if use_slr {
        if let Some(entry) = slr_entry {
            let mut full_cmd = vec![
                entry.to_string_lossy().to_string(),
                format!("--verb={}", verb),
                "--".to_string(),
            ];
            full_cmd.extend(proton_full_args);
            return full_cmd;
        }
    }

    proton_full_args
}

pub fn exec_compat_verb(verb: &str, args: &[String]) -> ! {
    let app_id = resolve_app_id(args);
    ensure_app_id_envvars(&app_id);

    let effective = compute_effective_envvars(&app_id);
    for (k, v) in &effective {
        unsafe {
            env::set_var(k, v);
        }
    }

    let (global_mf, game_mf) = load_managed_features(&app_id);
    let preferred_proton = preferred_proton_version(&global_mf, &game_mf);

    let proton_dir = find_proton_dir(preferred_proton).unwrap_or_else(|| {
        eprintln!(
            "neutron: could not find a Proton installation for verb '{}' (preferred: {:?})",
            verb, preferred_proton
        );
        std::process::exit(1);
    });

    let slr_dir = find_slr_dir(&proton_dir);
    setup_tool_paths(&proton_dir, slr_dir.as_deref());

    let full_cmd = build_proton_command(&proton_dir, slr_dir.as_deref(), verb, args);
    let mut cmd = Command::new(&full_cmd[0]);
    cmd.args(&full_cmd[1..]);
    restore_renderer_env_for_child(&mut cmd, &effective);

    let err = cmd.exec();
    eprintln!("neutron: failed to execute {:?}: {}", full_cmd, err);
    std::process::exit(1);
}

fn resolve_feature<'a, F>(
    global_mf: Option<&'a ManagedFeatures>,
    game_mf: Option<&'a ManagedFeatures>,
    select: F,
) -> Option<&'a FeatureState>
where
    F: Fn(&ManagedFeatures) -> &FeatureState,
{
    game_mf
        .map(&select)
        .filter(|m| !matches!(m, FeatureState::Inherit))
        .or_else(|| global_mf.map(select))
}

fn is_valid_env_assignment_key(key: &str) -> bool {
    let mut chars = key.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() || first == '_' => {
            chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        }
        _ => false,
    }
}

fn apply_custom_wrapper(full_cmd: &mut Vec<String>, template: &str) {
    let tokens = split_args(template);
    if tokens.is_empty() {
        return;
    }

    let mut result = Vec::new();
    let mut replaced = false;
    for tok in tokens {
        if tok == "%command%" {
            result.extend(full_cmd.iter().cloned());
            replaced = true;
        } else {
            result.push(tok);
        }
    }
    if !replaced {
        result.extend(full_cmd.iter().cloned());
    }

    if let Some(first) = result.first() {
        if let Some((k, _)) = first.split_once('=') {
            if is_valid_env_assignment_key(k) {
                result.insert(0, "env".to_string());
            }
        }
    }

    *full_cmd = result;
}

fn apply_single_wrapper_step<C, T, G>(
    full_cmd: &mut Vec<String>,
    token: &crate::config::WrapperToken,
    global_mf: Option<&ManagedFeatures>,
    game_mf: Option<&ManagedFeatures>,
    has_cmd: &C,
    physical_cores: &T,
    default_gamescope_args: &G,
) where
    C: Fn(&str) -> bool,
    T: Fn() -> String,
    G: Fn() -> String,
{
    use crate::config::WrapperToken;

    match token {
        WrapperToken::MangoHud => {
            if matches!(
                resolve_feature(global_mf, game_mf, |m| &m.mangohud),
                Some(FeatureState::Enabled(_))
            ) && has_cmd("mangohud")
            {
                full_cmd.insert(0, "mangohud".to_string());
            }
        }
        WrapperToken::DisableSmt => {
            if matches!(
                resolve_feature(global_mf, game_mf, |m| &m.disable_smt),
                Some(FeatureState::Enabled(_))
            ) && has_cmd("taskset")
            {
                let cores_to_use = physical_cores();
                if !cores_to_use.is_empty() {
                    full_cmd.insert(0, cores_to_use);
                    full_cmd.insert(0, "-c".to_string());
                    full_cmd.insert(0, "taskset".to_string());
                }
            }
        }
        WrapperToken::GameScope => {
            if let Some(FeatureState::Enabled(custom_args)) = resolve_feature(global_mf, game_mf, |m| &m.gamescope) {
                if has_cmd("gamescope") {
                    if custom_args.contains("%command%") {
                        apply_custom_wrapper(full_cmd, custom_args.trim());
                    } else {
                        let mut gs_cmd = vec!["gamescope".to_string()];
                        let args_to_use = if custom_args.trim().is_empty() {
                            default_gamescope_args()
                        } else {
                            custom_args.clone()
                        };
                        gs_cmd.extend(split_args(&args_to_use));
                        gs_cmd.push("--".to_string());
                        gs_cmd.append(full_cmd);
                        *full_cmd = gs_cmd;
                    }
                }
            }
        }
        WrapperToken::GameMode => {
            if let Some(FeatureState::Enabled(args)) = resolve_feature(global_mf, game_mf, |m| &m.gamemode) {
                if has_cmd("gamemoderun") {
                    let trimmed = args.trim();
                    if trimmed.contains("%command%") {
                        apply_custom_wrapper(full_cmd, trimmed);
                    } else if !trimmed.is_empty() {
                        let mut gm_cmd = vec!["gamemoderun".to_string()];
                        gm_cmd.extend(split_args(trimmed));
                        gm_cmd.append(full_cmd);
                        *full_cmd = gm_cmd;
                    } else {
                        full_cmd.insert(0, "gamemoderun".to_string());
                    }
                }
            }
        }
        WrapperToken::Custom(name) => {
            let cw = game_mf
                .and_then(|g| g.custom_wrappers.iter().find(|w| w.name.eq_ignore_ascii_case(name)))
                .or_else(|| {
                    global_mf.and_then(|g| g.custom_wrappers.iter().find(|w| w.name.eq_ignore_ascii_case(name)))
                });
            if let Some(cw) = cw {
                let trimmed = cw.template.trim();
                if !trimmed.is_empty() {
                    apply_custom_wrapper(full_cmd, trimmed);
                }
            }
        }
    }
}

fn apply_wrappers_with<C, T, G>(
    full_cmd: &mut Vec<String>,
    global_mf: Option<&ManagedFeatures>,
    game_mf: Option<&ManagedFeatures>,
    has_cmd: C,
    physical_cores: T,
    default_gamescope_args: G,
) where
    C: Fn(&str) -> bool,
    T: Fn() -> String,
    G: Fn() -> String,
{
    use crate::config::WrapperToken;

    let has_custom_order =
        global_mf.is_some_and(|m| !m.wrapper_order.is_empty()) || game_mf.is_some_and(|m| !m.wrapper_order.is_empty());

    if has_custom_order {
        let steps = crate::config::resolve_effective_wrapper_order(global_mf, game_mf);
        for tok in steps.iter().rev() {
            apply_single_wrapper_step(
                full_cmd,
                tok,
                global_mf,
                game_mf,
                &has_cmd,
                &physical_cores,
                &default_gamescope_args,
            );
        }
        return;
    }

    // Default safe order: mangohud (innermost) -> custom -> taskset -> gamescope -> gamemode (outermost)
    apply_single_wrapper_step(
        full_cmd,
        &WrapperToken::MangoHud,
        global_mf,
        game_mf,
        &has_cmd,
        &physical_cores,
        &default_gamescope_args,
    );

    let custom_wrappers = crate::config::compute_effective_custom_wrappers(global_mf, game_mf);
    for wrapper in custom_wrappers.iter().rev() {
        apply_custom_wrapper(full_cmd, wrapper);
    }

    for tok in [
        WrapperToken::DisableSmt,
        WrapperToken::GameScope,
        WrapperToken::GameMode,
    ] {
        apply_single_wrapper_step(
            full_cmd,
            &tok,
            global_mf,
            game_mf,
            &has_cmd,
            &physical_cores,
            &default_gamescope_args,
        );
    }
}

fn apply_wrappers(full_cmd: &mut Vec<String>, global_mf: Option<&ManagedFeatures>, game_mf: Option<&ManagedFeatures>) {
    apply_wrappers_with(
        full_cmd,
        global_mf,
        game_mf,
        is_command_available,
        crate::config::get_physical_cpu_cores_arg,
        crate::config::compute_default_gamescope_args,
    );
}

pub fn exec_compat_game(verb: &str, app_id: &str, game_args: &[String]) -> ! {
    ensure_app_id_envvars(app_id);

    let effective = compute_effective_envvars(app_id);
    for (k, v) in &effective {
        unsafe {
            env::set_var(k, v);
        }
    }

    let (global_mf, game_mf) = load_managed_features(app_id);
    let preferred_proton = preferred_proton_version(&global_mf, &game_mf);

    let proton_dir = find_proton_dir(preferred_proton).unwrap_or_else(|| {
        eprintln!("neutron: could not find Proton (preferred: {:?})", preferred_proton);
        std::process::exit(1);
    });

    let slr_dir = find_slr_dir(&proton_dir);
    setup_tool_paths(&proton_dir, slr_dir.as_deref());

    let mut full_cmd = build_proton_command(&proton_dir, slr_dir.as_deref(), verb, game_args);
    apply_wrappers(&mut full_cmd, global_mf.as_ref(), game_mf.as_ref());

    let mut cmd = Command::new(&full_cmd[0]);
    cmd.args(&full_cmd[1..]);
    restore_renderer_env_for_child(&mut cmd, &effective);

    let err = cmd.exec();
    eprintln!("neutron: failed to exec {:?}: {}", full_cmd, err);
    std::process::exit(1);
}

pub fn exec_command_wrap(app_id: &str, command: &[String]) -> ! {
    if command.is_empty() {
        eprintln!("neutron: no command specified to launch");
        std::process::exit(1);
    }

    ensure_app_id_envvars(app_id);

    let effective = compute_effective_envvars(app_id);
    for (k, v) in &effective {
        unsafe {
            env::set_var(k, v);
        }
    }

    let (global_mf, game_mf) = load_managed_features(app_id);

    let mut full_cmd = command.to_vec();
    apply_wrappers(&mut full_cmd, global_mf.as_ref(), game_mf.as_ref());

    let mut cmd = Command::new(&full_cmd[0]);
    cmd.args(&full_cmd[1..]);
    restore_renderer_env_for_child(&mut cmd, &effective);

    let err = cmd.exec();
    eprintln!("neutron: failed to exec {:?}: {}", full_cmd, err);
    std::process::exit(1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_detect_mode_preview_flag() {
        let args = vec!["neutron".to_string(), "--test".to_string(), "12345".to_string()];
        assert_eq!(
            detect_mode(&args),
            LaunchMode::Preview {
                app_id: "12345".to_string()
            }
        );

        let args_short = vec!["neutron".to_string(), "-t".to_string(), "12345".to_string()];
        assert_eq!(
            detect_mode(&args_short),
            LaunchMode::Preview {
                app_id: "12345".to_string()
            }
        );
    }

    #[test]
    fn test_detect_mode_compat_verb() {
        let args = vec![
            "neutron".to_string(),
            "getcompatpath".to_string(),
            "/path/to/game".to_string(),
        ];
        assert_eq!(
            detect_mode(&args),
            LaunchMode::CompatVerb {
                verb: "getcompatpath".to_string(),
                args: vec!["/path/to/game".to_string()],
            }
        );
    }

    #[test]
    fn test_is_helper_binary() {
        assert!(is_helper_binary(&[
            "/home/romulo/.local/share/Steam/legacycompat/iscriptevaluator.exe".to_string()
        ]));
        assert!(is_helper_binary(&[
            "C:\\_CommonRedist\\DirectX\\Jun2010\\DXSETUP.exe".to_string()
        ]));
        assert!(is_helper_binary(&["/path/to/vcredist_x64.exe".to_string()]));
        assert!(is_helper_binary(&["installscript.vdf".to_string()]));
        assert!(!is_helper_binary(&["/path/to/CONTROLResonant.exe".to_string()]));
    }

    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn test_detect_mode_silent_game_run() {
        let _lock = ENV_LOCK.lock().unwrap();
        unsafe {
            env::set_var("STEAM_COMPAT_APP_ID", "3669870");
        }
        let args = vec![
            "neutron".to_string(),
            "run".to_string(),
            "/home/romulo/.local/share/Steam/legacycompat/iscriptevaluator.exe".to_string(),
            "legacycompat/evaluatorscript_3669870.vdf".to_string(),
        ];
        assert_eq!(
            detect_mode(&args),
            LaunchMode::SilentGame {
                verb: "run".to_string(),
                app_id: "3669870".to_string(),
                args: vec![
                    "/home/romulo/.local/share/Steam/legacycompat/iscriptevaluator.exe".to_string(),
                    "legacycompat/evaluatorscript_3669870.vdf".to_string(),
                ],
            }
        );
        unsafe {
            env::remove_var("STEAM_COMPAT_APP_ID");
        }
    }

    #[test]
    fn test_detect_mode_silent_game_helper_waitforexitandrun() {
        let _lock = ENV_LOCK.lock().unwrap();
        unsafe {
            env::set_var("STEAM_COMPAT_APP_ID", "3669870");
        }
        let args = vec![
            "neutron".to_string(),
            "waitforexitandrun".to_string(),
            "/home/romulo/.local/share/Steam/legacycompat/iscriptevaluator.exe".to_string(),
        ];
        assert_eq!(
            detect_mode(&args),
            LaunchMode::SilentGame {
                verb: "waitforexitandrun".to_string(),
                app_id: "3669870".to_string(),
                args: vec!["/home/romulo/.local/share/Steam/legacycompat/iscriptevaluator.exe".to_string(),],
            }
        );
        unsafe {
            env::remove_var("STEAM_COMPAT_APP_ID");
        }
    }

    #[test]
    fn test_detect_mode_compat_game() {
        let _lock = ENV_LOCK.lock().unwrap();
        unsafe {
            env::set_var("STEAM_COMPAT_APP_ID", "3669870");
        }
        let args = vec![
            "neutron".to_string(),
            "waitforexitandrun".to_string(),
            "/path/to/game.exe".to_string(),
            "-dx12".to_string(),
        ];
        assert_eq!(
            detect_mode(&args),
            LaunchMode::CompatGame {
                verb: "waitforexitandrun".to_string(),
                app_id: "3669870".to_string(),
                args: vec!["/path/to/game.exe".to_string(), "-dx12".to_string()],
            }
        );
        unsafe {
            env::remove_var("STEAM_COMPAT_APP_ID");
        }
    }

    #[test]
    fn test_detect_mode_compat_game_steam_compat_app_id() {
        let _lock = ENV_LOCK.lock().unwrap();
        unsafe {
            env::set_var("STEAM_COMPAT_APP_ID", "3669870");
        }
        let args = vec![
            "neutron".to_string(),
            "waitforexitandrun".to_string(),
            "/path/to/game.exe".to_string(),
        ];
        assert_eq!(
            detect_mode(&args),
            LaunchMode::CompatGame {
                verb: "waitforexitandrun".to_string(),
                app_id: "3669870".to_string(),
                args: vec!["/path/to/game.exe".to_string()],
            }
        );
        unsafe {
            env::remove_var("STEAM_COMPAT_APP_ID");
        }
    }

    #[test]
    fn test_detect_mode_compat_game_data_path() {
        let _lock = ENV_LOCK.lock().unwrap();
        unsafe {
            env::set_var(
                "STEAM_COMPAT_DATA_PATH",
                "/home/romulo/.local/share/Steam/steamapps/compatdata/3669870",
            );
        }
        let args = vec![
            "neutron".to_string(),
            "waitforexitandrun".to_string(),
            "/path/to/game.exe".to_string(),
        ];
        assert_eq!(
            detect_mode(&args),
            LaunchMode::CompatGame {
                verb: "waitforexitandrun".to_string(),
                app_id: "3669870".to_string(),
                args: vec!["/path/to/game.exe".to_string()],
            }
        );
        unsafe {
            env::remove_var("STEAM_COMPAT_DATA_PATH");
        }
    }

    #[test]
    fn test_detect_mode_launch_with_steamappid() {
        let _lock = ENV_LOCK.lock().unwrap();
        unsafe {
            env::set_var("SteamAppId", "3669870");
        }
        let args = vec![
            "neutron".to_string(),
            "launch".to_string(),
            "/path/to/game.exe".to_string(),
            "-dx12".to_string(),
        ];
        assert_eq!(
            detect_mode(&args),
            LaunchMode::CommandWrap {
                app_id: "3669870".to_string(),
                command: vec!["/path/to/game.exe".to_string(), "-dx12".to_string()],
            }
        );
        unsafe {
            env::remove_var("SteamAppId");
        }
    }

    #[test]
    fn test_detect_mode_manager() {
        let _lock = ENV_LOCK.lock().unwrap();
        unsafe {
            env::remove_var("SteamAppId");
            env::remove_var("SteamGameId");
            env::remove_var("STEAM_COMPAT_APP_ID");
            env::remove_var("STEAM_COMPAT_DATA_PATH");
            env::remove_var("STEAM_COMPAT_INSTALL_PATH");
        }
        let args = vec!["neutron".to_string()];
        assert_eq!(detect_mode(&args), LaunchMode::Manager);
    }

    #[test]
    fn test_split_args() {
        assert_eq!(split_args(""), Vec::<String>::new());
        assert_eq!(split_args("-W 2560 -H 1440 -f"), vec!["-W", "2560", "-H", "1440", "-f"]);
        assert_eq!(
            split_args("--filter fsr --upscaler \"FSR 2.0\""),
            vec!["--filter", "fsr", "--upscaler", "FSR 2.0"]
        );
    }

    #[test]
    fn test_clap_cli_parsing() {
        // 1. --test and -t with and without value
        let cli = Cli::try_parse_from(["neutron", "-t", "3669870"]).unwrap();
        assert_eq!(cli.test, Some(Some("3669870".to_string())));
        assert!(cli.command.is_none());

        let cli = Cli::try_parse_from(["neutron", "--test"]).unwrap();
        assert_eq!(cli.test, Some(None));

        assert!(Cli::try_parse_from(["neutron", "--countdown", "3669870"]).is_err());

        // 2. run subcommand
        let cli = Cli::try_parse_from([
            "neutron",
            "run",
            "/home/romulo/.local/share/Steam/legacycompat/iscriptevaluator.exe",
            "script.vdf",
        ])
        .unwrap();
        assert_eq!(
            cli.command,
            Some(SteamCommand::Run {
                command: vec![
                    "/home/romulo/.local/share/Steam/legacycompat/iscriptevaluator.exe".to_string(),
                    "script.vdf".to_string(),
                ]
            })
        );

        // 3. waitforexitandrun subcommand with hyphenated args
        let cli =
            Cli::try_parse_from(["neutron", "waitforexitandrun", "/path/to/game.exe", "-dx12", "--novid"]).unwrap();
        assert_eq!(
            cli.command,
            Some(SteamCommand::Waitforexitandrun {
                command: vec![
                    "/path/to/game.exe".to_string(),
                    "-dx12".to_string(),
                    "--novid".to_string(),
                ]
            })
        );

        // 4. launch subcommand with %command% arguments
        let cli = Cli::try_parse_from(["neutron", "launch", "%command%", "-novid"]).unwrap();
        assert_eq!(
            cli.command,
            Some(SteamCommand::Launch {
                command: vec!["%command%".to_string(), "-novid".to_string()]
            })
        );

        // 5. Help (root and subcommands) and -v / --version flags
        let err_help = Cli::try_parse_from(["neutron", "--help"]).unwrap_err();
        assert_eq!(err_help.kind(), clap::error::ErrorKind::DisplayHelp);

        for subcmd in ["run", "waitforexitandrun", "launch"] {
            let err_sub_help = Cli::try_parse_from(["neutron", subcmd, "--help"]).unwrap_err();
            assert_eq!(err_sub_help.kind(), clap::error::ErrorKind::DisplayHelp);

            let err_sub_short = Cli::try_parse_from(["neutron", subcmd, "-h"]).unwrap_err();
            assert_eq!(err_sub_short.kind(), clap::error::ErrorKind::DisplayHelp);
        }

        let err_ver_short = Cli::try_parse_from(["neutron", "-v"]).unwrap_err();
        assert_eq!(err_ver_short.kind(), clap::error::ErrorKind::DisplayVersion);

        let err_ver_long = Cli::try_parse_from(["neutron", "--version"]).unwrap_err();
        assert_eq!(err_ver_long.kind(), clap::error::ErrorKind::DisplayVersion);
    }

    #[test]
    fn test_preferred_proton_version_resolution() {
        let temp_dir = std::env::temp_dir().join(format!("neutron_launch_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();

        std::fs::write(
            temp_dir.join("global.env"),
            "NEUTRON_USE_PROTON=Proton - Experimental\n",
        )
        .unwrap();
        std::fs::write(
            temp_dir.join("1663850.env"),
            "NEUTRON_USE_PROTON=GE-Proton11-11-x86_64\n",
        )
        .unwrap();
        std::fs::write(temp_dir.join("12345.env"), "MANGOHUD=1\n").unwrap();

        let (global_mf, game_mf) = load_managed_features_from_dir(&temp_dir, "1663850");
        assert_eq!(
            preferred_proton_version(&global_mf, &game_mf),
            Some("GE-Proton11-11-x86_64")
        );

        let (global_mf, game_mf) = load_managed_features_from_dir(&temp_dir, "12345");
        assert_eq!(
            preferred_proton_version(&global_mf, &game_mf),
            Some("Proton - Experimental")
        );

        let (global_mf, game_mf) = load_managed_features_from_dir(&temp_dir, "");
        assert_eq!(
            preferred_proton_version(&global_mf, &game_mf),
            Some("Proton - Experimental")
        );

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_clap_help_flag_passed_to_games() {
        let cli_wait = Cli::try_parse_from([
            "neutron",
            "waitforexitandrun",
            "/path/to/game.exe",
            "-w",
            "2560",
            "-h",
            "1440",
            "--help",
        ])
        .unwrap();
        assert_eq!(
            cli_wait.command,
            Some(SteamCommand::Waitforexitandrun {
                command: vec![
                    "/path/to/game.exe".to_string(),
                    "-w".to_string(),
                    "2560".to_string(),
                    "-h".to_string(),
                    "1440".to_string(),
                    "--help".to_string(),
                ],
            })
        );

        let cli_run = Cli::try_parse_from(["neutron", "run", "/path/to/installer.exe", "-h", "--help"]).unwrap();
        assert_eq!(
            cli_run.command,
            Some(SteamCommand::Run {
                command: vec![
                    "/path/to/installer.exe".to_string(),
                    "-h".to_string(),
                    "--help".to_string(),
                ],
            })
        );

        let cli_launch = Cli::try_parse_from(["neutron", "launch", "%command%", "-h", "1080", "--help"]).unwrap();
        assert_eq!(
            cli_launch.command,
            Some(SteamCommand::Launch {
                command: vec![
                    "%command%".to_string(),
                    "-h".to_string(),
                    "1080".to_string(),
                    "--help".to_string(),
                ],
            })
        );
    }

    #[test]
    fn test_ensure_app_id_envvars() {
        let _lock = ENV_LOCK.lock().unwrap();
        unsafe {
            env::remove_var("STEAM_COMPAT_APP_ID");
            env::remove_var("SteamAppId");
            env::remove_var("SteamGameId");
        }

        ensure_app_id_envvars("   ");
        assert!(env::var("STEAM_COMPAT_APP_ID").is_err());
        assert!(env::var("SteamAppId").is_err());
        assert!(env::var("SteamGameId").is_err());

        ensure_app_id_envvars(" 1663850 ");
        assert_eq!(env::var("STEAM_COMPAT_APP_ID").unwrap(), "1663850");
        assert_eq!(env::var("SteamAppId").unwrap(), "1663850");
        assert_eq!(env::var("SteamGameId").unwrap(), "1663850");

        // Fills empty/unset values while preserving non-empty existing ones
        unsafe {
            env::set_var("STEAM_COMPAT_APP_ID", "");
            env::set_var("SteamAppId", "1663850");
            env::set_var("SteamGameId", "999999");
        }
        ensure_app_id_envvars("1663850");
        assert_eq!(env::var("STEAM_COMPAT_APP_ID").unwrap(), "1663850");
        assert_eq!(env::var("SteamAppId").unwrap(), "1663850");
        assert_eq!(env::var("SteamGameId").unwrap(), "999999");

        unsafe {
            env::remove_var("STEAM_COMPAT_APP_ID");
            env::remove_var("SteamAppId");
            env::remove_var("SteamGameId");
        }
    }

    #[test]
    fn test_setup_tool_paths_library_paths_and_launcher_service() {
        let _lock = ENV_LOCK.lock().unwrap();
        unsafe {
            env::set_var(
                "STEAM_COMPAT_INSTALL_PATH",
                "/mnt/nvme/SteamLibrary/steamapps/common/Replaced",
            );
            env::set_var("STEAM_COMPAT_LIBRARY_PATHS", "/mnt/nvme/SteamLibrary/steamapps");
            env::set_var("STEAM_COMPAT_LAUNCHER_SERVICE", "auto");
            env::set_var(
                "STEAM_COMPAT_TOOL_PATHS",
                "/home/user/.local/share/Steam/compatibilitytools.d/neutron",
            );
        }

        setup_tool_paths(
            Path::new("/home/user/.local/share/Steam/steamapps/common/Proton - Experimental"),
            Some(Path::new(
                "/home/user/.local/share/Steam/steamapps/common/SteamLinuxRuntime_4",
            )),
        );

        assert_eq!(
            env::var("STEAM_COMPAT_TOOL_PATHS").unwrap(),
            "/home/user/.local/share/Steam/steamapps/common/Proton - Experimental:/home/user/.local/share/Steam/steamapps/common/SteamLinuxRuntime_4:/home/user/.local/share/Steam/compatibilitytools.d/neutron"
        );
        assert_eq!(
            env::var("STEAM_COMPAT_LIBRARY_PATHS").unwrap(),
            "/mnt/nvme/SteamLibrary/steamapps:/home/user/.local/share/Steam/steamapps"
        );
        assert_eq!(env::var("STEAM_COMPAT_LAUNCHER_SERVICE").unwrap(), "proton");

        // Existing non-auto service value and non-steamapps tool directory
        unsafe {
            env::set_var("STEAM_COMPAT_LAUNCHER_SERVICE", "container-runtime");
            env::set_var("STEAM_COMPAT_LIBRARY_PATHS", "/mnt/nvme/SteamLibrary/steamapps");
            env::remove_var("STEAM_COMPAT_INSTALL_PATH");
        }
        setup_tool_paths(
            Path::new("/usr/share/steam/compatibilitytools.d/proton-cachyos-slr"),
            None,
        );
        assert_eq!(env::var("STEAM_COMPAT_LAUNCHER_SERVICE").unwrap(), "container-runtime");
        assert_eq!(
            env::var("STEAM_COMPAT_LIBRARY_PATHS").unwrap(),
            "/mnt/nvme/SteamLibrary/steamapps"
        );

        unsafe {
            env::remove_var("STEAM_COMPAT_INSTALL_PATH");
            env::remove_var("STEAM_COMPAT_LIBRARY_PATHS");
            env::remove_var("STEAM_COMPAT_LAUNCHER_SERVICE");
            env::remove_var("STEAM_COMPAT_TOOL_PATHS");
        }
    }

    #[test]
    fn test_apply_restored_renderer_env() {
        use std::collections::HashMap;
        use std::ffi::OsStr;

        // 1. Originally unset vars are removed
        let mut cmd = Command::new("true");
        apply_restored_renderer_env(&mut cmd, &(None, None), &[]);
        let envs: HashMap<&OsStr, Option<&OsStr>> = cmd.get_envs().collect();
        assert_eq!(envs.get(OsStr::new("GSK_RENDERER")), Some(&None));
        assert_eq!(envs.get(OsStr::new("GDK_DISABLE")), Some(&None));

        // 2. Originally set vars are restored
        let mut cmd2 = Command::new("true");
        apply_restored_renderer_env(
            &mut cmd2,
            &(Some(OsString::from("ngl")), Some(OsString::from("offload"))),
            &[],
        );
        let envs2: HashMap<&OsStr, Option<&OsStr>> = cmd2.get_envs().collect();
        assert_eq!(envs2.get(OsStr::new("GSK_RENDERER")), Some(&Some(OsStr::new("ngl"))));
        assert_eq!(envs2.get(OsStr::new("GDK_DISABLE")), Some(&Some(OsStr::new("offload"))));

        // 3. Keys explicitly present in effective env are left untouched on cmd
        let mut cmd3 = Command::new("true");
        let effective = vec![("GSK_RENDERER".to_string(), "vulkan".to_string())];
        apply_restored_renderer_env(&mut cmd3, &(Some(OsString::from("ngl")), None), &effective);
        let envs3: HashMap<&OsStr, Option<&OsStr>> = cmd3.get_envs().collect();
        assert!(!envs3.contains_key(OsStr::new("GSK_RENDERER")));
        assert_eq!(envs3.get(OsStr::new("GDK_DISABLE")), Some(&None));
    }

    #[test]
    fn test_restore_appimage_env_for_child() {
        use std::collections::HashMap;
        use std::ffi::OsStr;

        let _lock = ENV_LOCK.lock().unwrap();
        unsafe {
            env::set_var("NEUTRON_APPIMAGE_ENV", "1");
            env::set_var("NEUTRON_ORIG_LD_LIBRARY_PATH", "/usr/lib");
            env::set_var("NEUTRON_UNSET_GTK_PATH", "1");
            env::set_var("NEUTRON_ORIG_XDG_DATA_DIRS", "/usr/share");
        }

        let effective = vec![("XDG_DATA_DIRS".to_string(), "/custom/share".to_string())];
        let mut cmd = Command::new("true");
        restore_appimage_env_for_child(&mut cmd, &effective);

        let envs: HashMap<&OsStr, Option<&OsStr>> = cmd.get_envs().collect();
        assert_eq!(envs.get(OsStr::new("NEUTRON_APPIMAGE_ENV")), Some(&None));
        assert_eq!(
            envs.get(OsStr::new("LD_LIBRARY_PATH")),
            Some(&Some(OsStr::new("/usr/lib")))
        );
        assert_eq!(envs.get(OsStr::new("GTK_PATH")), Some(&None));
        // Overridden in effective -> untouched
        assert!(!envs.contains_key(OsStr::new("XDG_DATA_DIRS")));

        unsafe {
            env::remove_var("NEUTRON_APPIMAGE_ENV");
            env::remove_var("NEUTRON_ORIG_LD_LIBRARY_PATH");
            env::remove_var("NEUTRON_UNSET_GTK_PATH");
            env::remove_var("NEUTRON_ORIG_XDG_DATA_DIRS");
        }
    }

    #[test]
    fn test_apply_wrappers_with_mangohud_order() {
        let mut global_mf = ManagedFeatures::extract(&[], true);
        global_mf.gamemode = FeatureState::Enabled(String::new());
        global_mf.mangohud = FeatureState::Enabled("fps".into());
        global_mf.gamescope = FeatureState::Enabled("-f".into());
        global_mf.disable_smt = FeatureState::Enabled(String::new());

        let mut cmd = vec!["proton".to_string(), "run".to_string(), "game.exe".to_string()];
        apply_wrappers_with(
            &mut cmd,
            Some(&global_mf),
            None,
            |_| true,
            || "0-3".to_string(),
            || "-f".to_string(),
        );
        assert_eq!(
            cmd,
            vec![
                "gamemoderun",
                "gamescope",
                "-f",
                "--",
                "taskset",
                "-c",
                "0-3",
                "mangohud",
                "proton",
                "run",
                "game.exe",
            ]
        );

        // Game override disabling MangoHud omits mangohud wrapper.
        let mut game_mf = ManagedFeatures::extract(&[], false);
        game_mf.mangohud = FeatureState::Disabled;
        let mut cmd2 = vec!["game.exe".to_string()];
        apply_wrappers_with(
            &mut cmd2,
            Some(&global_mf),
            Some(&game_mf),
            |_| true,
            || "0-3".to_string(),
            || "-f".to_string(),
        );
        assert_eq!(
            cmd2,
            vec![
                "gamemoderun",
                "gamescope",
                "-f",
                "--",
                "taskset",
                "-c",
                "0-3",
                "game.exe"
            ]
        );
    }

    #[test]
    fn test_apply_custom_wrappers_with_command_placeholder() {
        use crate::config::CustomWrapper;

        let mut global_mf = ManagedFeatures::extract(&[], true);
        global_mf.gamemode = FeatureState::Disabled;
        global_mf.custom_wrappers = vec![
            CustomWrapper {
                name: "prime_run".into(),
                template: "prime-run %command%".into(),
            },
            CustomWrapper {
                name: "obs".into(),
                template: "obs-gamecapture %command%".into(),
            },
        ];

        let mut game_mf = ManagedFeatures::extract(&[], false);
        game_mf.disabled_custom_wrappers = vec!["prime_run".to_string()];
        game_mf.custom_wrappers = vec![CustomWrapper {
            name: "my_wrap".into(),
            template: "FOO=1 my-wrap --flag %command% -dx12".into(),
        }];

        let mut cmd = vec!["proton".to_string(), "run".to_string(), "game.exe".to_string()];
        apply_wrappers_with(
            &mut cmd,
            Some(&global_mf),
            Some(&game_mf),
            |_| true,
            || "0-3".to_string(),
            || "-f".to_string(),
        );
        assert_eq!(
            cmd,
            vec![
                "obs-gamecapture",
                "env",
                "FOO=1",
                "my-wrap",
                "--flag",
                "proton",
                "run",
                "game.exe",
                "-dx12",
            ]
        );
    }

    #[test]
    fn test_apply_wrappers_with_custom_wrapper_order() {
        use crate::config::{CustomWrapper, WrapperToken};

        let mut global_mf = ManagedFeatures::extract(&[], true);
        global_mf.gamemode = FeatureState::Enabled(String::new());
        global_mf.mangohud = FeatureState::Enabled(String::new());
        global_mf.custom_wrappers = vec![CustomWrapper {
            name: "prime_run".into(),
            template: "prime-run %command%".into(),
        }];
        // Put custom wrapper outermost, then mangohud, then gamemode innermost.
        global_mf.wrapper_order = vec![
            WrapperToken::Custom("prime_run".into()),
            WrapperToken::MangoHud,
            WrapperToken::GameMode,
        ];

        let mut game_mf = ManagedFeatures::extract(&[], false);
        game_mf.gamescope = FeatureState::Enabled("-f".into());
        game_mf.custom_wrappers = vec![CustomWrapper {
            name: "strace".into(),
            template: "strace -f %command%".into(),
        }];
        game_mf.wrapper_order = vec![WrapperToken::Custom("strace".into()), WrapperToken::GameScope];

        let mut cmd = vec!["game.exe".to_string()];
        apply_wrappers_with(
            &mut cmd,
            Some(&global_mf),
            Some(&game_mf),
            |_| true,
            || "0-3".to_string(),
            || "-f".to_string(),
        );
        assert_eq!(
            cmd,
            vec![
                "prime-run",
                "mangohud",
                "gamemoderun",
                "strace",
                "-f",
                "gamescope",
                "-f",
                "--",
                "game.exe",
            ]
        );
    }

    #[test]
    fn test_apply_wrappers_with_overridden_inherited_wrapper_order() {
        use crate::config::{EnvEntry, ManagedFeatures};

        let mut global_mf = ManagedFeatures::extract(&[], true);
        global_mf.gamemode = FeatureState::Disabled;
        global_mf.add_custom_wrapper("a", "a %command%");
        global_mf.add_custom_wrapper("b", "b %command%");
        global_mf.add_custom_wrapper("c", "c %command%");

        // global: "a,b,c", game: "-a,+b,d" => effective order: "c,b,d"
        let game_entries = vec![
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
        ];
        let game_mf = ManagedFeatures::extract(&game_entries, false);

        let mut cmd = vec!["game.exe".to_string()];
        apply_wrappers_with(
            &mut cmd,
            Some(&global_mf),
            Some(&game_mf),
            |_| true,
            || "0-3".to_string(),
            || "-f".to_string(),
        );
        assert_eq!(cmd, vec!["c", "b", "d", "game.exe"]);
    }
}
