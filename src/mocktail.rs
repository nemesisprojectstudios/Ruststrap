// SPDX-FileCopyrightText: 2026 Ruststrap Contributors
//
// SPDX-License-Identifier: MPL-2.0

//! Mocktail-family Linux Player backend (Mocktail and Nightcap).
//!
//! Both launchers run the Android x64 Roblox client on Linux. Nightcap is a
//! patched Mocktail fork that keeps the `mocktail` program and config paths,
//! so one module drives both; only the Flatpak app id and the install source
//! differ. Like Sober, the client and its updates are managed by the backend
//! itself: Ruststrap installs/updates the Flatpak, edits its configuration,
//! and launches it with a Roblox URI.

use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde_json::{Map, Value};

use crate::logger;
use crate::paths::home_dir;
use crate::state::PlayerBackend;

/// Nightcap is not on Flathub; its Flatpak comes from the project's flatpakref.
const NIGHTCAP_FLATPAKREF: &str = "https://coderdayton.github.io/nightcap/nightcap.flatpakref";

/// The backend's Flatpak data root. All of its state lives under here.
pub fn data_dir(backend: PlayerBackend) -> PathBuf {
    home_dir().join(".var/app").join(backend.flatpak_id())
}

/// `config.yaml`, the backend's own configuration file. Nightcap keeps the
/// `mocktail` config path so upstream fixes apply cleanly.
pub fn config_file(backend: PlayerBackend) -> PathBuf {
    data_dir(backend).join("config/mocktail/config.yaml")
}

/// FastFlag overrides: a flat JSON object of flag name to string value.
pub fn fflags_file(backend: PlayerBackend) -> PathBuf {
    data_dir(backend).join("config/mocktail/fflags.json")
}

/// Root of the Android client's app data, where GlobalBasicSettings and the
/// app storage live. The exact layout is the Android client's own, so files
/// are located by name (see `find_in_android_data`).
pub fn android_data_dir(backend: PlayerBackend) -> PathBuf {
    data_dir(backend).join(".local/share/mocktail/android/data")
}

/// Backend logs (latest.log and rotated files).
pub fn logs_dir(backend: PlayerBackend) -> PathBuf {
    data_dir(backend).join(".local/state/mocktail/logs")
}

fn flatpak_ok(args: &[&str]) -> Result<bool, String> {
    match Command::new("flatpak").args(args).output() {
        Ok(output) => Ok(output.status.success()),
        Err(e) => Err(format!("cannot run flatpak: {e}")),
    }
}

pub fn is_installed(backend: PlayerBackend) -> bool {
    flatpak_ok(&["info", backend.flatpak_id()]).unwrap_or(false)
}

/// Verifies Flatpak works and the backend is installed, installing it when
/// missing. Mocktail comes from Flathub; Nightcap uses its flatpakref.
pub fn ensure_installed(backend: PlayerBackend) -> Result<(), String> {
    logger::info(&format!(
        "Checking Flatpak installation for {}",
        backend.display_name()
    ));
    match flatpak_ok(&["--version"]) {
        Ok(true) => {}
        Ok(false) => return Err("Flatpak is broken or misconfigured".to_string()),
        Err(_) => {
            return Err("Flatpak is required on Linux; install Flatpak and try again".to_string())
        }
    }

    if is_installed(backend) {
        logger::info(&format!("{} is already installed", backend.display_name()));
        return Ok(());
    }

    logger::info(&format!(
        "Installing {} (may take a while)",
        backend.display_name()
    ));
    let mut command = Command::new("flatpak");
    command.arg("install").arg("--noninteractive");
    match backend {
        PlayerBackend::Nightcap => {
            command.arg("--user").arg(NIGHTCAP_FLATPAKREF);
        }
        _ => {
            command.arg("flathub").arg(backend.flatpak_id());
        }
    }
    let status = command
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .map_err(|e| format!("cannot run flatpak: {e}"))?;
    if !status.success() {
        return Err(format!("flatpak install {} failed", backend.flatpak_id()));
    }
    logger::info(&format!("{} installed", backend.display_name()));
    Ok(())
}

/// Updates an existing installation to the latest build.
pub fn update(backend: PlayerBackend) -> Result<(), String> {
    logger::info(&format!(
        "Updating {} via flatpak (may take a while)",
        backend.display_name()
    ));
    let status = Command::new("flatpak")
        .args(["update", "--noninteractive", backend.flatpak_id()])
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .map_err(|e| format!("cannot run flatpak: {e}"))?;
    if !status.success() {
        return Err(format!("flatpak update {} failed", backend.flatpak_id()));
    }
    logger::info(&format!("{} updated", backend.display_name()));
    Ok(())
}

pub fn kill(backend: PlayerBackend) {
    logger::info(&format!(
        "Killing any running {} instance",
        backend.display_name()
    ));
    let _ = Command::new("flatpak")
        .args(["kill", backend.flatpak_id()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Resolves the command-line argument for a launch URI. Mocktail parses
/// `roblox-player:` and `roblox://` launch URIs natively, so those pass through
/// untouched (Sober needed a translation because it only understands
/// `roblox://experiences/start`). Other `roblox://` forms go through the
/// shared join-data parser. An empty URI opens the home screen.
fn launch_arg(launch_uri: &str) -> Result<Option<String>, String> {
    if launch_uri.is_empty() {
        return Ok(None);
    }
    if launch_uri.starts_with("roblox-player:")
        || launch_uri.starts_with("roblox://experiences/start")
        || launch_uri.starts_with("roblox://placeid=")
    {
        return Ok(Some(launch_uri.to_string()));
    }
    let data = crate::gamejoin::get_join_data(launch_uri);
    crate::gamejoin::build_sober_uri(&data)
        .map(Some)
        .ok_or_else(|| format!("could not extract a joinable experience from {launch_uri}"))
}

/// Launches the backend with the given launch URI.
pub fn launch(backend: PlayerBackend, launch_uri: &str) -> Result<std::process::Child, String> {
    let uri = launch_arg(launch_uri).map_err(|e| {
        format!("cannot launch {}: {e}", backend.display_name())
    })?;

    logger::info(&format!(
        "Launching {} via flatpak: {}",
        backend.display_name(),
        uri.as_deref().unwrap_or("(home)")
    ));
    let mut command = Command::new("flatpak");
    command.args(["run", backend.flatpak_id()]);
    if let Some(uri) = uri {
        command.arg(uri);
    }
    command
        .spawn()
        .map_err(|e| format!("failed to start {}: {e}", backend.display_name()))
}

// ---------------------------------------------------------------------------
// config.yaml: a minimal line-based scalar editor
// ---------------------------------------------------------------------------
//
// The backend writes config.yaml once and never replaces the user's edits
// (comments and layout included). Ruststrap edits the same way: only the
// targeted `key: value` lines change, everything else round-trips byte for
// byte. No YAML library is needed because the file is a flat set of
// two-space-indented scalar keys.

fn lines_of(text: &str) -> Vec<String> {
    text.split('\n')
        .map(|line| line.trim_end_matches('\r').to_string())
        .collect()
}

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

/// True when the line is a key line at exactly `indent` for `key`:
/// `key:` followed by a value, a comment, or nothing.
fn is_key_line(line: &str, indent: usize, key: &str) -> bool {
    if indent_of(line) != indent {
        return false;
    }
    let trimmed = line.trim_start_matches(' ');
    let Some(rest) = trimmed.strip_prefix(key) else {
        return false;
    };
    rest.starts_with(':')
}

/// End index (exclusive) of the block whose keys sit one level deeper than
/// `parent_indent`: the first key line at or above that indent, or EOF.
/// Comment and blank lines never end a block.
fn block_end(lines: &[String], from: usize, parent_indent: isize) -> usize {
    for (index, line) in lines.iter().enumerate().skip(from) {
        let trimmed = line.trim_start_matches(' ');
        if trimmed.is_empty() || trimmed.starts_with('#') || !trimmed.contains(':') {
            continue;
        }
        if (indent_of(line) as isize) <= parent_indent {
            return index;
        }
    }
    lines.len()
}

fn find_key(
    lines: &[String],
    from: usize,
    to: usize,
    indent: usize,
    key: &str,
) -> Option<usize> {
    (from..to).find(|&index| is_key_line(&lines[index], indent, key))
}

/// Walks a dot-separated path down the indentation levels, returning one
/// `(key line index, key indent)` step per part found. Stops at the first
/// missing part.
fn walk(lines: &[String], parts: &[&str]) -> Vec<(usize, usize)> {
    let mut steps = Vec::new();
    let mut from = 0;
    let mut parent_indent: isize = -1;
    let mut indent = 0usize;
    for part in parts {
        let to = block_end(lines, from, parent_indent);
        match find_key(lines, from, to, indent, part) {
            Some(index) => {
                steps.push((index, indent));
                from = index + 1;
                parent_indent = indent as isize;
                indent += 2;
            }
            None => break,
        }
    }
    steps
}

/// Reads a scalar value at a dot-separated path (`"graphics.vsync"`), or None
/// when the path is absent. Surrounding quotes and trailing comments are
/// stripped.
pub fn config_get(text: &str, path: &str) -> Option<String> {
    let lines = lines_of(text);
    let parts: Vec<&str> = path.split('.').collect();
    let steps = walk(&lines, &parts);
    if steps.len() != parts.len() {
        return None;
    }
    let (index, _) = steps[steps.len() - 1];
    let part = parts[parts.len() - 1];
    let trimmed = lines[index].trim_start_matches(' ');
    let value = trimmed[part.len() + 1..].trim();
    let value = value.split(" #").next().unwrap_or(value).trim();
    let value = value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
        .unwrap_or(value);
    Some(value.to_string())
}

/// Sets a scalar value at a dot-separated path, creating missing sections and
/// keys. Existing comments, key order, and unknown keys are preserved.
pub fn config_set(text: &str, path: &str, value: &str) -> String {
    let mut lines = lines_of(text);
    let parts: Vec<&str> = path.split('.').collect();
    let steps = walk(&lines, &parts);

    if steps.len() == parts.len() {
        // full path exists: replace the value on the last key line
        let (index, _) = steps[steps.len() - 1];
        let part = parts[parts.len() - 1];
        let trimmed = lines[index].trim_start_matches(' ');
        let prefix_len = lines[index].len() - trimmed.len();
        let prefix = &lines[index][..prefix_len];
        let after_colon = &trimmed[part.len() + 1..];
        let comment = after_colon
            .find(" #")
            .map(|at| after_colon[at + 1..].to_string());
        lines[index] = match comment {
            Some(comment) => format!("{prefix}{part}: {value} {comment}"),
            None => format!("{prefix}{part}: {value}"),
        };
        return lines.join("\n");
    }

    // insert the missing tail at the end of the deepest existing block
    let (insert_at, base_indent) = match steps.last() {
        Some(&(index, indent)) => (block_end(&lines, index + 1, indent as isize), indent + 2),
        None => (block_end(&lines, 0, -1), 0),
    };
    let mut insertion: Vec<String> = Vec::new();
    for (offset, part) in parts[steps.len()..].iter().enumerate() {
        let pad = " ".repeat(base_indent + offset * 2);
        if offset + steps.len() + 1 == parts.len() {
            insertion.push(format!("{pad}{part}: {value}"));
        } else {
            insertion.push(format!("{pad}{part}:"));
        }
    }
    for (offset, line) in insertion.into_iter().enumerate() {
        lines.insert(insert_at + offset, line);
    }
    lines.join("\n")
}

/// Removes a scalar key from the config, leaving everything else untouched.
pub fn config_remove(text: &str, path: &str) -> String {
    let mut lines = lines_of(text);
    let parts: Vec<&str> = path.split('.').collect();
    let steps = walk(&lines, &parts);
    if steps.len() == parts.len() {
        let (index, _) = steps[steps.len() - 1];
        lines.remove(index);
    }
    lines.join("\n")
}

pub fn load_config_text(backend: PlayerBackend) -> String {
    let path = config_file(backend);
    std::fs::read_to_string(&path).unwrap_or_default()
}

pub fn save_config_text(backend: PlayerBackend, text: &str) -> Result<(), String> {
    let path = config_file(backend);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    }
    std::fs::write(&path, text).map_err(|e| format!("write {}: {e}", path.display()))
}

// ---------------------------------------------------------------------------
// FastFlag overrides (fflags.json: a flat object of string values)
// ---------------------------------------------------------------------------

pub fn load_fflags(backend: PlayerBackend) -> Map<String, Value> {
    let path = fflags_file(backend);
    match std::fs::read_to_string(&path) {
        Ok(contents) => match crate::sober::parse_config(&contents) {
            Ok(config) => config,
            Err(e) => {
                logger::error(&format!(
                    "{} is not valid JSON ({}); using defaults",
                    path.display(),
                    e
                ));
                Map::new()
            }
        },
        Err(_) => Map::new(),
    }
}

/// Writes the flags as a JSON object. The backend expects string values, so
/// non-string values are serialized to their text form.
pub fn save_fflags(backend: PlayerBackend, flags: &Map<String, Value>) -> Result<(), String> {
    let path = fflags_file(backend);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    }
    let strings: Map<String, Value> = flags
        .iter()
        .map(|(key, value)| {
            let text = match value {
                Value::String(inner) => inner.clone(),
                other => other.to_string(),
            };
            (key.clone(), Value::String(text))
        })
        .collect();
    let contents =
        serde_json::to_string_pretty(&Value::Object(strings)).map_err(|e| e.to_string())?;
    std::fs::write(&path, contents).map_err(|e| format!("write {}: {e}", path.display()))
}

// ---------------------------------------------------------------------------
// Android client files (GlobalBasicSettings, app storage)
// ---------------------------------------------------------------------------

/// Finds a file by name anywhere under the backend's Android data root,
/// shallowest match first. The Android client chooses its own app-data
/// layout, so the name is the stable handle. Returns None when the client has
/// not created the file yet.
pub fn find_in_android_data(backend: PlayerBackend, file_name: &str) -> Option<PathBuf> {
    let root = android_data_dir(backend);
    let mut queue = vec![(root, 0usize)];
    while let Some((dir, depth)) = queue.pop() {
        if depth > 8 {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut subdirs = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                subdirs.push((path, depth + 1));
            } else if path.file_name().is_some_and(|name| name == file_name) {
                return Some(path);
            }
        }
        queue.extend(subdirs);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = "\
# Mocktail configuration.
version: 1
device: pc-windows-11

graphics:
  # String (default: direct-vulkan): graphics backend.
  backend: direct-vulkan
  # Optional string or integer: Mocktail frame-rate override.
  # frame_rate_limit: -1
  vsync: auto

integrations:
  discord_rpc:
    # Boolean (default: false): publish activity to Discord.
    enabled: false
    show_place_name: true

window:
  width: 1280
  high_dpi: false
";

    #[test]
    fn get_reads_nested_scalars() {
        assert_eq!(config_get(EXAMPLE, "version"), Some("1".to_string()));
        assert_eq!(
            config_get(EXAMPLE, "graphics.backend"),
            Some("direct-vulkan".to_string())
        );
        assert_eq!(
            config_get(EXAMPLE, "graphics.vsync"),
            Some("auto".to_string())
        );
        assert_eq!(
            config_get(EXAMPLE, "integrations.discord_rpc.enabled"),
            Some("false".to_string())
        );
        assert_eq!(config_get(EXAMPLE, "graphics.frame_rate_limit"), None);
        assert_eq!(
            config_get(EXAMPLE, "window.high_dpi"),
            Some("false".to_string())
        );
        assert_eq!(config_get(EXAMPLE, "nope"), None);
    }

    #[test]
    fn set_replaces_value_and_keeps_comments() {
        let out = config_set(EXAMPLE, "graphics.backend", "opengl");
        assert!(out.contains("  backend: opengl\n"));
        assert!(out.contains("# String (default: direct-vulkan): graphics backend."));
        assert_eq!(
            config_get(&out, "graphics.backend"),
            Some("opengl".to_string())
        );
        assert_eq!(config_get(&out, "window.width"), Some("1280".to_string()));
    }

    #[test]
    fn set_creates_missing_key_at_end_of_section() {
        let out = config_set(EXAMPLE, "graphics.frame_rate_limit", "display");
        assert_eq!(
            config_get(&out, "graphics.frame_rate_limit"),
            Some("display".to_string())
        );
        // landed inside the graphics section, before the next top-level key
        let graphics_at = out.find("graphics:").unwrap();
        let flag_at = out.find("  frame_rate_limit: display").unwrap();
        let window_at = out.find("window:").unwrap();
        assert!(graphics_at < flag_at && flag_at < window_at);
        // the commented-out example line is preserved
        assert!(out.contains("# frame_rate_limit: -1"));
    }

    #[test]
    fn set_creates_missing_nested_path() {
        let out = config_set(EXAMPLE, "overlay.fps", "true");
        assert_eq!(config_get(&out, "overlay.fps"), Some("true".to_string()));
        assert!(out.contains("overlay:\n  fps: true"));
    }

    #[test]
    fn set_creates_missing_top_level_section() {
        let out = config_set(EXAMPLE, "assets.overlay", "true");
        assert_eq!(config_get(&out, "assets.overlay"), Some("true".to_string()));
        assert!(out.trim_end().ends_with("assets:\n  overlay: true"));
    }

    #[test]
    fn set_deep_path_under_existing_section() {
        let out = config_set(EXAMPLE, "integrations.discord_rpc.enabled", "true");
        assert_eq!(
            config_get(&out, "integrations.discord_rpc.enabled"),
            Some("true".to_string())
        );
        assert!(out.contains("    enabled: true"));
        assert!(out.contains("    show_place_name: true"));
    }

    #[test]
    fn remove_drops_only_the_key() {
        let out = config_remove(EXAMPLE, "graphics.vsync");
        assert_eq!(config_get(&out, "graphics.vsync"), None);
        assert_eq!(
            config_get(&out, "graphics.backend"),
            Some("direct-vulkan".to_string())
        );
        let out = config_remove(&out, "graphics.vsync");
        assert!(!out.contains("vsync"));
    }

    /// A Nightcap-flavored config with the fork's extra sections; the editor
    /// must handle every path Ruststrap exposes for the Nightcap backend.
    const NIGHTCAP: &str = "\
# Modified by vii from komaruworld/mocktail.
version: 1
device: pc-windows-11

launcher:
  server_history: 20
  open_game_directly: false

appearance:
  theme: roblox

assets:
  overlay: true
  texture_overrides: true

graphics:
  backend: direct-vulkan
  vsync: auto

performance:
  multithreaded_rendering: false
  memory_limit_mb: 0
  gamemode: auto

input:
  raw_mouse: false
  system_cursor: false

overlay:
  location: false
  fps: false
  ping: false

integrations:
  discord_rpc:
    enabled: true

window:
  width: 1280
  high_dpi: false
  close_on_leave: false
";

    #[test]
    fn nightcap_paths_roundtrip() {
        let mut out = NIGHTCAP.to_string();
        for (path, value) in [
            ("graphics.frame_rate_limit", "display"),
            ("graphics.vsync", "off"),
            ("graphics.backend", "opengl"),
            ("performance.gamemode", "on"),
            ("performance.memory_limit_mb", "6144"),
            ("appearance.theme", "dark"),
            ("overlay.fps", "true"),
            ("overlay.ping", "true"),
            ("overlay.location", "true"),
            ("assets.overlay", "false"),
            ("input.system_cursor", "true"),
            ("input.raw_mouse", "true"),
            ("window.close_on_leave", "true"),
            ("window.high_dpi", "true"),
            ("integrations.discord_rpc.enabled", "false"),
        ] {
            out = config_set(&out, path, value);
            assert_eq!(config_get(&out, path), Some(value.to_string()), "{path}");
        }
        // pre-existing nightcap keys survive
        assert_eq!(config_get(&out, "launcher.server_history"), Some("20".to_string()));
        assert_eq!(config_get(&out, "assets.texture_overrides"), Some("true".to_string()));
        // removing returns to the backend default
        out = config_remove(&out, "graphics.frame_rate_limit");
        assert_eq!(config_get(&out, "graphics.frame_rate_limit"), None);
        assert_eq!(config_get(&out, "graphics.vsync"), Some("off".to_string()));
    }

    #[test]
    fn launch_arg_passthrough_and_translation() {        assert_eq!(launch_arg("").unwrap(), None);
        let classic = "roblox-player:1+launchmode:play";
        assert_eq!(launch_arg(classic).unwrap(), Some(classic.to_string()));
        let modern = "roblox://experiences/start?placeId=1";
        assert_eq!(launch_arg(modern).unwrap(), Some(modern.to_string()));
        // a roblox:// URI outside the native forms is translated
        let translated = launch_arg("roblox://disconnected?placeId=7").unwrap();
        assert!(translated.is_none() || translated.unwrap().contains("placeId"));
        assert!(launch_arg("roblox://navigation/home").is_err());
    }
}
