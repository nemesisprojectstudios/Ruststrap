# Linux Player backends: Sober, Mocktail, Nightcap

Ruststrap can run the Roblox Player on Linux through three external launchers.
Sober stays the default; Mocktail and Nightcap are selectable in the first-launch
picker and in Settings → Backend. All three run Roblox's Android client on
Linux and manage the client and its updates themselves — Ruststrap never
downloads player packages. Studio is unaffected: it keeps using Ruststrap's
own Windows packages through Wine on every backend.

| | Sober (default) | Mocktail | Nightcap |
|---|---|---|---|
| Project | [vinegarhq/sober](https://github.com/vinegarhq/sober) | [komaruworld/mocktail](https://github.com/komaruworld/mocktail) | [CoderDayton/nightcap](https://github.com/CoderDayton/nightcap) |
| Flatpak ID | `org.vinegarhq.Sober` | `space.bigrat.mocktail` | `io.github.CoderDayton.nightcap` |
| Install source | Flathub | Flathub | project flatpakref (not on Flathub) |
| Launch URI support | only `roblox://experiences/start?...` (Ruststrap translates) | `roblox-player:` and `roblox://` natively | same as Mocktail |
| Config file | `~/.var/app/org.vinegarhq.Sober/config/sober/config.json` | `~/.var/app/space.bigrat.mocktail/config/mocktail/config.yaml` | `~/.var/app/io.github.CoderDayton.nightcap/config/mocktail/config.yaml` |
| FastFlags | `fflags` key in `config.json` (typed values) | `fflags.json` (string values) | `fflags.json` (string values) |
| Client logs | `data/sober/sober_logs` | `.local/state/mocktail/logs` | `.local/state/mocktail/logs` |

Nightcap is a patched Mocktail fork: it keeps the `mocktail` program and
config paths so upstream fixes apply cleanly, and only the Flatpak app id
differs. Ruststrap therefore drives both with one code path (`src/mocktail.rs`).

## What Ruststrap exposes per backend

| Ruststrap feature | Sober | Mocktail | Nightcap |
|---|---|---|---|
| Install / update / launch | yes | yes | yes |
| Fast Flags editor | yes (config.json) | yes (fflags.json) | yes (fflags.json) |
| Backend options panel | 10 toggles (GameMode, HiDPI, Discord RPC, …) | frame-rate cap, vsync, graphics backend, GameMode, theme, Discord RPC, HiDPI, multithreaded rendering, memory limit | same as Mocktail, plus FPS/ping/server-location overlays, custom assets overlay, system cursor theme, raw mouse input, close on leave |
| Roblox user settings (GlobalBasicSettings XML) | yes (fixed Sober path) | best effort: located by name in the Android data root; saving is refused until the client creates the file | same as Mocktail |
| App storage (theme/background) | yes | best effort: located by name; skipped until present | same as Mocktail |
| Auto-rejoin after disconnect | yes (sober_logs markers) | best effort (mocktail logs) | best effort (mocktail logs) |

Deliberately not exposed, keeping Ruststrap minimal:

- **Mocktail**: proxy/Fleasion settings, audio device picking, window size,
  update source selection, custom CA bundles.
- **Nightcap only**: plugins (sandboxed JavaScript add-ons), the launcher home
  customization, VR (experimental, needs a headset runtime), texture
  compression tuning, Discord rich-presence customization, self-updates.
- Nightcap's FFlag presets (`fflags-presets.json`): Ruststrap has its own
  flag profiles instead.

## Mocktail vs Nightcap (why these options)

Mocktail's `config.yaml` already covers the desktop essentials: FPS cap
override (`graphics.frame_rate_limit: display|unlimited`), vsync, graphics
backend, GameMode, Discord RPC, HiDPI, theme, and a process memory cap.
Nightcap keeps all of those and adds desktop-play features on top. Ruststrap
exposes the shared set for both backends, and only the Nightcap additions that
map to simple, safe config toggles (overlays, asset overlay, cursor/mouse
options, close-on-leave). Features that need their own UI or trust boundaries
(plugins, custom sound/font packs, VR) stay out of Ruststrap by design.
