# RAM usage guidelines (reusable across projects)

Derived from a v0.3.2 investigation of Ruststrap's Windows RAM usage
(80–120 MB) versus two heavier Rust GUI apps measuring ~60 MB
(`crmne/spotifast`, `VRonGitHub/RustCord`). Everything below is verified
against those codebases and applied in Ruststrap; copy this file into other
sessions and follow the checkpoints.

## Why a GUI Rust app shows 80–120 MB

The working set you see in Task Manager is not "my data structures". It is
roughly, in order of size:

1. **The OpenGL driver's own memory** (ICD, shader compiler, command
   buffers) mapped into your process — typically 20–40 MB, unavoidable with
   any GPU-rendered UI. Never measured by non-GPU Rust apps.
2. **The allocator holding freed pages.** Allocators return memory to the
   OS lazily or never (glibc keeps freed small blocks; mimalloc keeps pages
   in its arenas with a purge delay). A bursty app (start-up parse, one
   big download, a modal dialog) peaks and then *stays* at the peak.
3. **Start-up peak pages that nothing touches again** — font loading,
   config parsing, shader compilation — which the OS never reclaims while
   the process runs.
4. Actual program data: usually only a few MB in a small tool.

So the realistic levers are 2 and 3, plus modest savings from 4. Apps
cannot beat the GPU driver floor (~40 MB with glow).

## Exact checkpoints to measure

Measure with **Task Manager → Details → "Memory (private working set)"**
(Windows) or **`ps -o rss= -p <pid>` / `smem -P ruststrap`** (Linux; RSS on
glibc includes pages other processes share, so prefer `smem`'s USS or
`/proc/<pid>/smaps_rollup` → `Private_Clean + Private_Dirty`). Measure:

1. **Idle, 30 s after launch** — the headline number users compare.
2. **After one full job cycle** (e.g. one download/launch and back to idle,
   1 min after it finished) — shows whether the allocator gave the burst
   memory back.
3. **After minimize + restore, 1 min idle** — shows whether idle trimming
   works (a minimized glow window repaints nothing, so an in-frame release
   never runs; it must run from a background thread).
4. Optional: log the allocator's own view (mimalloc `mi_process_info`
   gives RSS/commit/peaks) to separate heap from driver memory.

Compare across runs with the same GPU driver; driver updates move the
floor by 10–20 MB.

## Exact improvements (do these)

### 1. Tune the allocator before anything allocates (Windows, mimalloc)

Needs `libmimalloc-sys = { version = "0.1", features = ["extended"] }` (the
`mimalloc` crate alone does not expose the C symbols). Call once at the top
of `main()`:

```rust
const PURGE_DELAY: i32 = 15;             // mimalloc v3 option numbers
const PAGE_COMMIT_ON_DEMAND: i32 = 40;
unsafe {
    libmimalloc_sys::mi_option_set(PAGE_COMMIT_ON_DEMAND, 1); // commit pages on first touch
    libmimalloc_sys::mi_option_set(PURGE_DELAY, 0);           // return freed pages at once
}
```

RustCord measured 263 → ~200 MB on a data-heavy screen from these two
options alone. `PAGE_COMMIT_ON_DEMAND` is the big one: start-up touches
many size classes once and mimalloc otherwise commits whole page runs.

On **glibc/Linux, do not use mimalloc** — its arena reservation measured
worse than the system allocator in Ruststrap (120 → 130 MB). Keep the
system allocator there.

### 2. Run an idle releaser thread

A window with nothing to do may never call into the allocator again, so
freed pages sit in RAM. From a background thread (a minimized GPU window
repaints nothing, so it cannot be done in the UI loop):

```rust
loop {
    std::thread::sleep(Duration::from_secs(10));
    unsafe { libmimalloc_sys::mi_collect(false) };   // Windows; cheap no-op when empty
    if busy { continue; }                             // don't trim under an active job
    idle_ticks += 1;
    if idle_ticks % 6 == 0 { release_unused_memory(); }
}
```

where `release_unused_memory()` is:

```rust
unsafe { libmimalloc_sys::mi_collect(true) };          // Windows
#[cfg(windows)]
unsafe { SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX) }; // empty working set
#[cfg(all(target_os = "linux", target_env = "gnu"))]
unsafe { libc::malloc_trim(0) };                       // Linux: glibc keeps C-lib freed pages
```

* `SetProcessWorkingSetSize(-1, -1)` is the documented "empty the working
  set" request; it changes no limits, and pages still in use come straight
  back from the standby list via soft faults (microseconds). It is what
  makes Task Manager show a small number after a burst.
* `malloc_trim(0)` matters on Linux because the GPU driver, fontconfig and
  GTK-adjacent libs allocate with glibc malloc, which hoards.
* Declare the two Windows functions with a minimal `#[link(name =
  "kernel32")] extern "system"` block; no `windows-sys` dependency needed.
* Log the before/after working set at each full release so the effect is
  verifiable in the app's own log.

### 3. Trim once after graphics set-up

Right after starting the event loop (`run_native`), spawn a thread that
sleeps ~1.5 s and calls `release_unused_memory()`. The graphics driver's
set-up/shader-compile peak is handed back before anything else is
measured; RustCord measured 92 → 72 MB start-up (145 → 95 MB first run).
A working-set trim takes ~15 ms; keep it off the first frame.

### 4. One HTTP agent for the whole process

Each `ureq::Agent` (or reqwest client) owns a connection pool: idle
sockets plus TLS session buffers. Build one `static`/`OnceLock` agent and
pass `&'static` references everywhere instead of constructing one per job.

### 5. Right-size worker threads

Default threads reserve a 2 MB stack (commit grows on demand, but the
reserve inflates commit charge and fragmentation). For bounded worker
jobs:

```rust
std::thread::Builder::new().name(title.into()).stack_size(512 * 1024)
```

and 64 KiB for trivial housekeeping threads (idle releaser, trims).

### 6. Keep the eframe/egui feature set minimal

`eframe = { default-features = false, features = ["default_fonts", "glow",
"x11", "wayland"] }` — **glow, never wgpu** (wgpu doubles the GPU stack).
Both reference apps do the same. Skip `persistence` unless actually used;
do not enable `web_screen_reader`/color-emoji fonts you don't render.

### 7. Repaint reactively, never continuously

egui repaints on input by default; only call
`ctx.request_repaint_after(...)` when something actually changes (job
progress, animations), at the lowest rate that looks right (300 ms is
plenty for progress bars). Never use `request_repaint()` in a loop or a
viewport-level continuous mode: continuous repaints keep per-frame
allocation churn (and the allocator arenas) warm at all times. Both
reference apps drive every repaint with an explicit `request_repaint_after`
tied to real work.

### 8. Stream, don't buffer

Download to disk in fixed chunks (128 KiB) with a running hasher; never
`read_to_end` a package into a `Vec`. Read HTTP JSON bodies once into a
`String` and parse; avoid `to_string()`/`clone()` of large buffers per
frame in the UI (keep an edit model, save on click — not per frame).

### 9. Release profile

```toml
[profile.release]
opt-level = "s"      # smallest code; performance difference is negligible for UI apps
lto = true
codegen-units = 1
strip = true
```

Do **not** set `panic = "abort"` if worker threads use `catch_unwind` for
graceful crash reporting.

### 10. Logs and caches with hard caps

Ring-buffered in-memory logs (a few hundred lines), time-based rotation
for files, prune old files. Uncapped buffers grow with session length and
are invisible until someone leaves the app open for days.

## Exact things that do NOT help (verified)

* **wgpu instead of glow** — much larger GPU stack, more RAM, slower start.
* **mimalloc on Linux/glibc** — arena reservation regressed 120 → 130 MB in
  Ruststrap; keep the system allocator and use `malloc_trim`.
* **`panic = "abort"`** — saves ~nothing with `strip`+LTO, breaks
  `catch_unwind` recovery.
* **Chasing the last 10–20 MB** — below the glow driver floor you are
  mostly measuring the GPU driver, not your app. If you must show a small
  number, `SetProcessWorkingSetSize(-1, -1)` after idle is the honest tool
  (pages return via soft faults when needed).

## Linux specifics (glibc)

Linux adds its own set of traps; Ruststrap v0.3.3 added all of these after
v0.3.2's `malloc_trim` alone changed nothing there.

### 1. Cap the glibc per-thread arenas

glibc's malloc gives every thread that allocates its own **arena** — a
64 MiB-aligned region that manages its memory independently and holds its
freed blocks for itself — up to 8 x CPU count of them. Threads then
fragment across arenas (arena 2 cannot borrow arena 1's free 300 MB) and
RSS ratchets up while the heap looks mostly free. This is why v0.3.2's
`malloc_trim` alone did nothing on Linux: `malloc_trim(0)` only reaches the
main arena and mmap'd chunks.

Fix, as early as possible in `main()` **before any thread exists** (later
it has no effect):

```rust
unsafe { libc::mallopt(libc::M_ARENA_MAX, 2) };
```

Real-world reports (Ruby/Sidekiq, JVM containers, Go FFI, a Qt weather
app) consistently save tens to hundreds of MiB on threaded programs. The
cost is lock contention on native allocations; only measurable for hot
multi-threaded allocation loops, not for IO-bound workers. Respect a
user-set `MALLOC_ARENA_MAX` env var (skip the call if set).

### 2. Pin the mmap/trim thresholds

glibc's mmap threshold is **dynamic by default**: whenever a block larger
than the current threshold is freed, the threshold ratchets up to that
block's size (up to 32 MiB), so big one-off buffers get recycled from the
heap instead of returned to the OS. Pinning it disables the adaptation:

```rust
unsafe {
    libc::mallopt(libc::M_MMAP_THRESHOLD, 256 * 1024);
    libc::mallopt(libc::M_TRIM_THRESHOLD, 128 * 1024); // glibc's default
}
```

Do not raise `M_TRIM_THRESHOLD` above its 128 KiB default: a higher value
only retains a bigger free tail at the heap top before auto-trim.

Every allocation over 256 KiB becomes its own `mmap` and disappears on
free — ideal for bursty jobs (downloads, archives). Respect
`MALLOC_MMAP_THRESHOLD_` / `MALLOC_TRIM_THRESHOLD_` env vars too.

### 3. Measure private memory, not RSS

`ps -o rss` counts shared pages: the graphics driver (Mesa/llvmpipe can be
ten of MiB), libc, wayland/X11 client libs, fontconfig are mapped into
every GPU app and counted N times by RSS. That is why heavy peers look
"worse" than their real footprint and why a GPU app "gains" nothing from
allocator work that targets only the heap. Use:

* `smem -P <name>` (USS column = private, the honest number), or
* `/proc/<pid>/smaps_rollup` → `Private_Clean + Private_Dirty`.

### 4. Diagnose with /proc/self/smaps

When a number is still high, break it down instead of guessing: aggregate
`Rss:` per mapping path (`/proc/<pid>/smaps`, one `Rss:` line per mapping,
sum by path) and log the top 8. Ruststrap does this once, 1.5 s after
start-up, so every log file carries the breakdown. Typical result for an
idle glow app: the biggest entries are `libGL`/Mesa/driver DRI files and
shared libs, not the heap.

### 5. Smaller extras

* Transparent huge pages: on THP=always systems, khugepaged collapses
  sparse heap regions (arena mmap areas are 64 MiB-aligned) into fully
  resident 2 MiB pages - a *stable* RSS jump of several MiB that nothing
  else explains. Opt the process out right after the mallopt calls:
  `prctl(PR_SET_THP_DISABLE, 1, 0, 0, 0)`. No-op on THP=madvise systems.
  Ruststrap v0.3.3 rev 2 measured exactly this symptom (+1-9 MB stable
  after the arena cap) and fixed it this way.
* jemalloc (`background_thread`, `dirty_decay_ms=0,muzzy_decay_ms=0`) is
  the heavier alternative to arena capping; it costs a C build dependency
  and was not needed after §1/§2. Keep as a last resort.
* musl (Alpine) has no arenas and no `mallopt`; guard everything with
  `cfg(all(target_os = "linux", target_env = "gnu"))`.

## Copy-paste checklist for new sessions

1. `main()` first line: allocator tuning (Windows) — §1.
2. After event-loop start: `trim_after_graphics_setup()` thread — §3.
3. Idle releaser thread with busy-flag gating + logged before/after — §2.
4. Single shared HTTP agent — §4.
5. Worker threads with explicit `stack_size` — §5.
6. `eframe` default-features off, glow only — §6.
7. Repaint only while something is happening, ≥300 ms apart — §7.
8. Streaming downloads, no per-frame large clones — §8.
9. Release profile `opt-level = "s"`, LTO, strip — §9.
10. Linux/glibc: `mallopt(M_ARENA_MAX, 2)` + pinned mmap/trim thresholds
    before any thread; measure with smem USS, diagnose with smaps — see the
    Linux specifics section.
11. Verify at the four checkpoints above; log working set at each release.
