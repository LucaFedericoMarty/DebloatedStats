# DebloatedStats v1 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task by task.

**Goal:** A light Linux hardware monitor with supervised CPU and GPU stress tests, verdicts and reports.

**Architecture:** Shared logic lives in `core`, Linux sensor code in `platform`, workloads in `stress`, and the window in `app`. Stress tests run in a separate worker that stops unless the app keeps confirming safe temperatures.

**Tech stack:** Rust 1.95+, egui/eframe 0.38, wgpu, serde.

**Spec:** `docs/superpowers/specs/2026-12-19-linux-monitor-stress-design.md`

## Where I stop and ask you

1. **Before Task 1:** installing Rust (`rustup`, plus its Windows target for compile checks).
2. **Task 5:** choosing the window's look from mock-ups.
3. **Task 10:** the first real CPU load: 30 seconds, then 2 minutes, then 10.
4. **Task 11:** the first real GPU load, in the same three stages.
5. **Task 13:** any weight target that was missed.

Work happens on a `v1-linux` branch with one commit per task. Nothing is pushed unless you ask.

## Global constraints

- The program only reads hardware state. It never sets clocks, voltages, power limits or fans.
- It never needs root, never changes permissions and never uses the network.
- `core` has no OS-specific code and must compile for Windows.
- `unsafe` is allowed only in CPU kernels and necessary OS calls, each with a comment saying why it is sound.
- Missing data is never shown as 0.
- Automated tests never create a sustained load.
- Every task ends with `cargo test --workspace`, `cargo clippy --workspace -- -D warnings` and `cargo check -p ds-core --target x86_64-pc-windows-gnu` all passing.

## Review focus

Cases the spec implies but doesn't spell out. Each has a test in the task shown.

- The PC sleeps during a test: it ends as Inconclusive and doesn't resume the load (Task 6).
- A device disappears while being read: that reading shows an error and the app continues (Task 3).
- Settings name a sensor that no longer exists: it is hidden but kept in the file (Task 4).
- A test is stopped in its first second: the report says "no data", never NaN (Task 8).
- The report folder is full or read-only: the test is refused, or the verdict still appears if it happens mid-test (Task 8).

---

## Stage 1: Readings

### Task 1: Workspace, reading types and statistics

**Files:** `Cargo.toml`, `crates/core/src/{lib,reading,stats}.rs`

**Produces:**
- `SensorId(String)`, `Component { Cpu, Gpu, Ram, Storage }`
- `SensorInfo { id, component, device, label, kind: Kind, critical: Option<f64> }`; `Kind` fixes the unit
- `Reading { Value(f64), NeedsPermission, NotSupported, Error(String) }`
- `Sample { at: Duration, readings: Vec<(SensorId, Reading)> }`
- `trait Provider: Send { fn discover(&mut self) -> Vec<SensorInfo>; fn sample(&mut self) -> Vec<(SensorId, Reading)>; }`
- `summarize(&[Sample], &SensorId) -> Option<Summary { min, avg, max, settled_avg }>`

- [ ] Commit the approved spec and copy this plan to `docs/superpowers/plans/2026-12-19-linux-monitor-stress.md`.
- [ ] Write failing tests: values 10, 20, 30, 40 give min 10, avg 25, max 40, settled 35 (second half); non-values are skipped; no values gives `None`.
- [ ] Implement, run the checks and commit.

### Task 2: CPU and RAM sensors

**Files:** `crates/platform/src/linux/{mod,cpu,memory}.rs`, `crates/platform/tests/fixtures/`, `crates/app/src/main.rs`

**Produces:** `LinuxProvider::new(root: PathBuf)`, where `root` is `/` normally and a fixture folder in tests.

- [ ] Save copies of this PC's CPU and RAM sensor files as fixtures, without serial numbers.
- [ ] Write failing tests: package temperature `33000` reads 33.0 °C with critical 100; usage comes from two `/proc/stat` snapshots; an unreadable `energy_uj` gives `NeedsPermission`.
- [ ] Add a test that renumbering `hwmon6` to `hwmon2` keeps the same `SensorId`.
- [ ] Add a hand-written `k10temp` fixture for AMD CPUs: no throttle counter gives `NotSupported`.
- [ ] Implement, plus `debloatedstats --print`, which lists every reading once as text.
- [ ] Compare the output with the raw system files, then commit.

### Task 3: AMD GPU and storage sensors

**Files:** `crates/platform/src/linux/{gpu,gpu_metrics,storage}.rs`

**Produces:** `SensorInfo.device` holds the PCI address for GPUs; Task 11 relies on it.

- [ ] Write failing tests: junction 58.0 °C with critical 110; power `20000000` reads 20 W; VRAM total 8573157376 bytes.
- [ ] Add tests: `gpu_metrics` format 1.3 gives thermal throttle status and ignores power limiting; an unknown format gives `NotSupported`.
- [ ] Add a test that deleting a fixture file between samples gives `Error` for that reading only.
- [ ] Add a test that an NVIDIA or Intel GPU is listed as "not supported yet".
- [ ] Implement, check with `--print`, and commit.

## Stage 2: Window

### Task 4: Settings and themes

**Files:** `crates/core/src/{settings,theme}.rs`

**Produces:** `Settings { refresh, shown: Vec<SensorId>, theme, user_limits }`, `Theme { text, background, accent, warning, font, text_size, spacing, graphs }`, `load(&Path) -> (Settings, Option<Notice>)`, `save(&Path)`.

- [ ] Write failing tests: settings survive a save and reload; refresh is held between 0.5 and 10 seconds, with 1 as the default.
- [ ] Add tests: a damaged file is renamed to `.bak` and defaults load; unknown sensors stay in the file.
- [ ] Implement with TOML files and atomic saves, include light and dark themes, then commit.

### Task 5: Live window

**Files:** `crates/app/src/{main,sampler,ui/mod,ui/readings,ui/settings}.rs`

**Produces:** `Sampler::spawn(Box<dyn Provider>, refresh) -> Sampler`, running on its own thread so a slow window never delays readings.

- [ ] **Stop for you:** show mock-ups and get your choice.
- [ ] Write failing tests with a fake provider: samples keep arriving while the receiver is slow, and history memory is bounded.
- [ ] Build the readings and settings areas: choose, reorder, graphs, colours and installed fonts.
- [ ] Run the app, take a screenshot and compare it with the chosen mock-up, then commit.

## Stage 3: Safety, before any real load exists

### Task 6: Safety rules

**Files:** `crates/core/src/safety.rs`

**Produces:**
- `hardware_limit(critical: Option<f64>) -> f64` and `effective_limit(critical, user: Option<f64>) -> f64`
- `preflight(&PreflightInput) -> Result<(), Vec<Refusal>>`
- `Watchdog::observe(&mut self, mono: Duration, wall: SystemTime, &[(SensorId, Reading)]) -> Action`
- `Action { Heartbeat, Hold, Stop(StopReason) }`
- `StopReason { Finished, UserStopped, LimitReached { user_lowered: bool }, SensorLost, SensorStuck, CalculationError, DeviceLost, WorkerCrashed, Interrupted }`

- [ ] Write failing limit tests: critical 100 gives 95; 110 gives 105; missing, 50 or 130 gives 90; a user value of 80 gives 80; a user value of 99 still gives 95.
- [ ] Write failing preflight tests: refuse when the sensor is unreadable, the part is under 15 °C from its limit, the PC is on its own battery or another test is running. A mouse battery is ignored.
- [ ] Write failing watchdog tests: at the limit gives `Stop`; one bad reading gives `Hold`; 2 seconds of them gives `SensorLost`; an unchanged value at 30 seconds gives `SensorStuck`.
- [ ] Add a test that a wall-clock jump of 10 seconds (sleep) gives `Interrupted`.
- [ ] Implement and commit.

### Task 7: Worker process and failure drills

**Files:** `crates/stress/src/{lib,protocol,worker,dummy}.rs`, `crates/app/src/supervisor.rs`, `crates/app/tests/drills.rs`

**Produces:**
- `ToWorker { Heartbeat, Stop }` and `FromWorker { Ready, Progress { blocks }, CalcError { detail }, DeviceLost, Done }`, sent as JSON lines over pipes
- `trait Workload { fn run(&mut self, stop: &AtomicBool, events: &Sender<FromWorker>); }`
- `Supervisor::start(TestRequest) -> Supervisor`, finishing with a `StopReason`

- [ ] Write failing drills using the harmless dummy workload:
  - no load starts before the first heartbeat
  - killing the app, or freezing its sampling thread, ends the worker within 2.5 seconds
  - a worker that ignores `Stop` is killed after 1 second
  - killing the worker gives `WorkerCrashed`; an injected wrong result gives `CalculationError`
  - the worker ends at its own timer and refuses anything over 60 minutes
- [ ] Implement. The worker's control thread ends the whole process itself, so hung compute threads can't keep it alive.
- [ ] Sample four times per second during tests, and allow one test at a time with a lock file.
- [ ] Run the drills 20 times in a row with no failures, then commit.

## Stage 4: Results and the CPU test

### Task 8: Verdicts, reports and crash recovery

**Files:** `crates/core/src/{verdict,report,recorder}.rs`

**Produces:** `RunRecord`, `judge(&RunRecord, Option<&Baseline>) -> Verdict { level, reasons }`, `Recorder` (writes `samples.csv` during the test), `write_report(&RunRecord, &Verdict, &Path)`, `recover(&Path) -> Option<RunRecord>`. `Baseline` is an empty type until Task 12.

- [ ] Write failing verdict tests, one per rule, in the order Fail, Inconclusive, Warning, Pass. An error followed by a user stop is still Fail. Reaching a limit you lowered is Warning.
- [ ] Write failing report tests: no web links, user name, computer name or serial numbers; zero samples shows "no data"; CSV decimals use a point in every system language.
- [ ] Add tests: an unwritable folder refuses the test; a write failure mid-test still returns a verdict.
- [ ] Add a test that a leftover "in progress" marker recovers the samples as Inconclusive.
- [ ] Implement, flushing to disk every 2 seconds. Include general guidance marked approximate, with no effect on the verdict.
- [ ] Open a sample report in a browser and check it, then commit.

### Task 9: Stress test screen

**Files:** `crates/app/src/ui/stress.rs`

- [ ] Build it against the dummy workload: part, duration (2, 10, 30 or custom 1 to 60), limit and optional room temperature.
- [ ] Add the confirmation, live temperature, clock and usage, a Stop button that is always visible, and the verdict with a link to the report.
- [ ] Test that refusals show their reasons and that closing the window stops the test, then commit.

### Task 10: CPU workload

**Files:** `crates/stress/src/cpu/{mod,avx2,sse2,reference,known_answers}.rs`

**Produces:** `CpuWorkload`, implementing `Workload`.

- [ ] Write failing tests: for each kernel, one short block equals both the simple reference version and the stored answer, bit for bit. One flipped bit is detected.
- [ ] Implement the AVX2+FMA and SSE2 kernels, chosen at run time, with one low-priority thread per logical CPU.
- [ ] Rerun every Task 7 drill.
- [ ] **Stop for you:** ask, then run 30 seconds (debug builds only), 2 minutes and 10 minutes, checking the results after each.
- [ ] Confirm usage near 100% on all threads and a correct report, then commit.

## Stage 5: GPU test

### Task 11: GPU workload

**Files:** `crates/stress/src/gpu/{mod,pacing}.rs`, `crates/stress/src/gpu/stress.wgsl`

**Produces:** `GpuWorkload::new(pci_address: &str)`, `next_size(current: u32, took: Duration) -> u32`.

- [ ] Write failing pacing tests: sizes start small, settle near 20 ms, shrink after a slow piece and never plan above 100 ms.
- [ ] Write failing selection tests: refuse software renderers, and refuse if the PCI address is missing or doesn't match the watched GPU.
- [ ] Write a failing VRAM test: use the smaller of 1 GiB or 25% of free VRAM.
- [ ] Implement integer work checked against stored answers, and floating-point work checked by identical repeats.
- [ ] Report a lost GPU device as `DeviceLost`, and rerun every Task 7 drill.
- [ ] **Stop for you:** ask you to save open work, then run 30 seconds, 2 minutes and 10 minutes, checking the results and kernel log after each.
- [ ] Commit.

## Stage 6: Finish

### Task 12: Baselines

**Files:** `crates/core/src/baseline.rs`, plus small changes in `verdict.rs`, `report.rs` and `ui/stress.rs`

**Produces:** `Baseline::from_run(&RunRecord, &Verdict) -> Result<Baseline, NotAPass>`, `compare(&RunRecord, &Baseline) -> Result<Comparison, Mismatch>`.

- [ ] Write failing tests: only a Pass can be saved; a different part, test type, test version or duration is a mismatch.
- [ ] Add tests on settled averages: 8.0 °C hotter or 5% slower warns; 7.9 °C or 4.9% doesn't.
- [ ] Add tests: two room temperatures compare degrees above room; otherwise the report mentions room temperature as a possible cause.
- [ ] Implement, add the Save button and the comparison to the report, then commit.

### Task 13: Weight, documentation and final check

**Files:** `README.md`, `docs/permissions.md`

- [ ] Measure the release build for 10 minutes: under 1% total CPU, under 150 MB RAM, program file under 30 MB. Use whichever egui renderer needs less memory.
- [ ] Write the README, including what a Pass does and doesn't prove, and the optional CPU power command with its security trade-off.
- [ ] Check every spec section against the finished program and list any gaps honestly.
- [ ] **Stop for you:** show the measurements and gaps, then commit.

## How to run this plan

- **In this session (recommended):** I do the tasks in order, then one fresh reviewer checks the whole branch. The tasks depend closely on each other, and the drills catch the dangerous mistakes before any real load runs.
- **Subagent-driven:** a new agent does each task and another reviews it. More thorough, but uses much more of your plan's allowance.
