# Ruststrap

A native, headless Rust rewrite of [Froststrap](https://github.com/Froststrap/Froststrap) — a bootstrapper that installs, updates, patches, and launches Roblox. Licensed under MPL-2.0 to stay compatible with Froststrap.

## Principles

- **Lightweight**: one small binary, a lock file and a few JSON state files. No tray, no updater daemon.
- **Headless or UI**: protocol-handler and CLI invocations run fully headless; launching with no arguments (or `--ui`) opens a small GUI window.
- **One theme, minimal configuration**: behavior matches Froststrap's defaults; the only choices are the Linux Player backend and per-backend launcher options. No theming or profile options.
- **Targets only x64 Windows and x64 Linux**; nothing else is built or maintained.

## UI

The window (`src/ui.rs`, egui) carries Froststrap's core feature set:

Every page scrolls if the window is too small, and all buttons share one uniform size.

- **Home**: Launch Player / Launch Studio buttons, optional reinstall-on-launch, an optional client version pin, installed vs. latest channel versions, install/update status of the selected Linux backend (Sober / Mocktail / Nightcap), and a live log pane; a progress bar with package counters while downloads run.
- **First launch**: on Linux the window requires picking a Player backend (Sober, Mocktail, or Nightcap) before anything else; existing installs keep Sober automatically. The choice lives in Settings → Backend and can be changed anytime.
- **Fast Flags**: a Froststrap-style editor — "Add flag" dialog (single flag or paste/import a JSON map), delete selected / delete all, copy & export JSON, search, and inline value editing with double-click rename. Non-allowlisted flags are warned about (September 2025 Roblox allowlist) and removable via "Clean non-allowlisted"; a preset toggle disables the screenshots/video capture hotkeys (best-effort); named flag profiles can be saved, loaded, and deleted (Froststrap's `SavedFlagProfiles` format). Flags are stored in `ClientAppSettings.json` on Windows; on Linux they go to the selected backend's own file — Sober's real `config.json` at `~/.var/app/org.vinegarhq.Sober` (typed values), or the Mocktail family's `fflags.json` under `~/.var/app/<app-id>/config/mocktail/`; a "Reload" button re-reads the file (discarding unsaved edits). Import accepts a pasted JSON map or a file picked through the native file dialog; JSON can be copied out or exported to a file.
- **Roblox settings**: a dedicated page editing Roblox's own user settings (`GlobalBasicSettings_13.xml` — framerate cap, start quality, fullscreen/max-quality/vignette, all volume sliders, mouse sensitivity & shift lock, accessibility options), a Modifications tile (screenshot/recording-disable preset, best-effort, and the auto-rejoin toggle), with round-trip-safe editing, import/export via a native file dialog, an "Open file location" button, and the read-only toggle Roblox needs so edited values survive exit.
- **Settings**: a Backend tile (Linux) to switch the Player backend, per-mode release channels (plus a live "Show available channels" probe of every known channel), parallel download count, cleaner age, update/background toggles, an import flow that pulls FastFlags, settings, and saved flag profiles from Froststrap (and Bloxstrap/Fishstrap on Windows), the selected backend's own options on Linux — Sober's toggles, or the Mocktail/Nightcap `config.yaml` options (frame-rate cap, vsync, graphics backend, GameMode, theme, Discord RPC, HiDPI, memory limit, plus Nightcap's overlays, custom assets and input toggles) — with an "Open file location" button, "Clean now", folder shortcuts (data / Roblox / modifications / logs), protocol registration toggles (Windows), and a confirmed "Uninstall Roblox".
- **About**: version, links, license.

Background work runs on worker threads and reports through a shared progress slot and the log ring buffer, so the UI always stays responsive.

## Headless vs GUI

```sh
ruststrap                  # opens the UI
ruststrap --ui             # opens the UI
ruststrap roblox-player:.. # headless protocol flow
ruststrap --player --force # headless reinstall + launch
```

## Platform split (mirroring Froststrap)

| | Windows | Linux |
|---|---|---|
| Player | the **stock install** the official installer/WinGet maintains, launched natively (`RobloxPlayerBeta.exe`) — no packages downloaded | your chosen backend via Flatpak — [Sober](https://vinegarhq.org) (default), [Mocktail](https://github.com/komaruworld/mocktail), or [Nightcap](https://github.com/CoderDayton/nightcap) — no packages downloaded |
| Studio | `WindowsStudio64` packages, launched natively (`RobloxStudioBeta.exe`) | `WindowsStudio64` packages run through **Wine** (system install, dedicated prefix in the data root) |

- **Windows**: installs and updates the player through **winget** (`Roblox.Roblox`) into the stock `%LOCALAPPDATA%/Roblox` location, keeping the exact files the official launcher ships (the stock client is verified to run where Ruststrap's own package drops were rejected); registers the `roblox-player:` / `roblox:` / `roblox-studio:` / `roblox-studio-auth:` protocol handlers and `.rbxl*`/`.rbxm*` file associations under `HKCU`, tracks client locations and channels in a `Ruststrap` registry key; Studio still uses Ruststrap's own packages and can re-use verified packages stocked by the official launcher's `Downloads` cache (same MD5 "FastHash" scheme).
- **Linux Player**: ensures the selected backend is installed (Sober and Mocktail from Flathub, Nightcap from its flatpakref), and launches it with the Roblox URI — Sober needs a translation to `roblox://experiences/start?...`, while Mocktail/Nightcap parse `roblox-player:` URIs natively. Fast flags go to Sober's `config.json` (typed values) or the Mocktail family's `fflags.json` (string values); backend options are edited in Sober's `config.json` or the Mocktail family's `config.yaml` (comment-preserving line edits). See `docs/linux-backends.md` for the feature comparison.
- **Linux Studio**: downloads the same Windows Studio packages, initializes a Wine prefix on first run, and launches `RobloxStudioBeta.exe` through it.
- **Channels**: per-mode channel support, arriving via `--channel`, a `channel:` token in the launch URI, or saved settings; private/unusable channels revert to `production` automatically (HTTP 401/403/404 detection on both the CDN and non-CDN settings endpoints).

## Layout

```
src/
  main.rs          CLI parsing (--player/-p, --studio/-s, --force, --no-launch, --no-wait,
                   --roblox-version, --game-shortcut, --unregister, bare URIs/files)
  bootstrapper.rs  orchestration and launch flows
  deployment.rs    mirror probing + channel handling
  manifest.rs      package manifest parsing / zip extraction
  packages.rs      download (parallel workers), extraction, modifications, cleanup
  gamejoin.rs      launch URI parsing / Sober URI translation
  fastflags.rs     ClientAppSettings.json management, allowlist, profiles,
                   lenient flags-JSON import (BOM/comments/trailing commas)
  rejoin.rs        auto-rejoin after disconnects (client-log evidence)
  memory.rs        allocator tuning + idle memory release (see
                   docs/ram-usage-guidelines.md)
  registry.rs      Windows-only HKCU registration
  sober.rs         Linux Player (Sober) flow
  mocktail.rs      Linux Player (Mocktail/Nightcap) flow: Flatpak lifecycle,
                   config.yaml editing, fflags.json, Android data lookup
  stock.rs         Windows Player stock-install flow (winget-managed Roblox)
  launch.rs        process launching (native / Wine / Sober)
  appstorage.rs    Roblox app-storage settings (single theme)
  http.rs          HTTP + streaming MD5 verification
  state.rs         Settings.json / State.json / per-mode distribution state
  paths.rs         data/config layout per OS
  lock.rs          stale-tolerant single-instance lock
  watcher.rs       child-process wait
  cleaner.rs       log/cache cleanup
  progress.rs      shared progress slot for the UI
  logger.rs        stderr + rolling log file
  ui.rs            egui window (Home / Fast Flags / Settings / About)
```

Dependencies beyond the CLI set: `eframe`/`egui` (glow renderer, no wgpu) for the window, `rfd` (portal backend on Linux, native dialogs on Windows) for file pickers, and — on Windows — `mimalloc` as the global allocator to keep the egui allocation churn out of resident memory (Linux keeps the system allocator, which measured better). `docs/ram-usage-guidelines.md` documents the memory-hygiene setup (idle release, start-up trim) that keeps the working set small on both platforms.

## Building

```sh
cargo build --release          # Linux
cargo build --release --target x86_64-pc-windows-msvc   # Windows
```

Requirements at runtime: Flatpak (Linux Player for Sober), Wine (Linux Studio).

## CLI examples

```sh
ruststrap roblox-player:1+launchtime:0+placelauncherurl:https%3A%2F%2Fwww.roblox.com%2F...
ruststrap --game-shortcut 1234          # plain place join
ruststrap --game-shortcut "1234;jobId"  # 1:1 join A / private server
ruststrap --game-shortcut "1234;;code"  # 1:1 join A with access code
ruststrap --studio --channel alpha --no-launch
ruststrap --backend mocktail --player --force   # Linux: use the Mocktail backend
```

An empty `ruststrap roblox-player:` launches the installed player without a join.
