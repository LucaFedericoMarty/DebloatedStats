# DebloatedStats v1: Linux monitor and stress tests

Date: 2026-12-19
Status: approved 2026-12-19

Items marked **[my call]** were chosen by Claude, not by the project owner.
They are the ones to check most carefully.

## 1. Intent

A small, light program that shows live hardware readings and stress tests the
CPU and GPU, so the owner can tell whether a PC overheats or is unstable. Think
CPU-Z or MSI Afterburner plus stress tests, without the bloat.

It is for the owner's own PCs first. A public release should stay possible.

### Goals for v1

- Run on x86-64 Linux.
- Show live readings, with the user choosing components and individual readings.
- Let the user change colours, fonts and other visual details.
- Stress test the CPU or the GPU, showing live temperature, clock and usage.
- End each test with a health verdict that includes calculation errors.
- Save a report with statistics and a comparison to healthy numbers.
- Keep reusable logic separate from Linux-specific code.

### Not in v1

- Windows, the in-game overlay, and other CPU architectures. These come later.
- RAM and SSD stress tests. Heavy writing wears an SSD.
- Running the CPU and GPU tests together. **[my call]** It also loads the power
  supply heavily, so it should wait until the single tests are proven.
- An online database of other people's results.
- NVIDIA and Intel GPU readings. **[my call]** See section 4.

### What would make this a failure

- It damages hardware, or keeps heating it after something goes wrong.
- It changes hardware settings. The program only reads. It never sets clocks,
  voltages, power limits or fan speeds.
- It needs to run as root.
- It is heavy enough to distort what it measures.
- It reports a number or a "healthy" verdict it cannot support.

## 2. Approaches considered

| | Trade-off |
|---|---|
| **A. Rust + egui (chosen)** | Most memory mistakes caught at compile time, one GPU test codebase for Linux and Windows through `wgpu`, small program. Fewer examples for a future overlay. |
| B. C++ + Dear ImGui | Smallest, and the best-trodden route to an overlay. Memory safety depends on us, and direct Vulkan needs much more code. |
| C. Go + Fyne | Simple language, already installed. Larger, weak at heavy CPU instructions, poor fit for an overlay. |

The owner picked A. If Rust proves awkward for the overlay, that piece alone can
be written in C++.

## 3. Structure

One Cargo workspace with four crates:

| Crate | Contains | OS-specific? |
|---|---|---|
| `core` | Reading types, statistics, safety rules, verdicts, baselines, reports | No |
| `platform` | Finds and reads sensors. A `linux` module now, `windows` later | Yes |
| `stress` | CPU and GPU workloads and their error checks | Almost none |
| `app` | Window, themes, settings, starting and supervising tests | Almost none |

Rules:

- `core` never touches the file system layout of an OS, and must compile for
  Windows from day one. A check for this is part of the normal test run.
- `platform` exposes one interface: discover the available sensors, then sample
  them. Everything else works with the results.
- `unsafe` code is allowed only in the CPU instruction kernels and in OS calls
  that need it, each with a comment explaining why it is sound.

### Two processes

The stress test runs in a separate worker process, started from the same
program file. The app and the worker talk through pipes.

```
app process                               worker process
  window                                    compute threads (low priority)
  sampling thread  -- heartbeat, stop -->   control thread
                   <-- progress, errors --
```

## 4. Readings

Each reading has a stable identity, a label, a unit and a state: a value, "needs
permission", "not supported" or "read error". Missing data is never shown as 0.

Identity uses the device and sensor label, not the `hwmon` number, because those
numbers can change between boots.

| Component | Readings | Source |
|---|---|---|
| CPU | Usage (total, per thread), clock per core, package and core temperature, throttle count, power | `/proc/stat`, `cpufreq`, `coretemp` or `k10temp`, `thermal_throttle`, `powercap` |
| GPU (AMD) | Usage, VRAM used, edge/junction/memory temperature, core and memory clock, power, fan, voltage | `amdgpu` files in `/sys` |
| RAM | Used, available, swap | `/proc/meminfo` |
| Storage | Temperature, read and write speed | `nvme` hwmon, `/proc/diskstats` |

Default refresh is once per second, adjustable from 0.5 to 10 seconds.

### Known gaps

- **CPU power is root-only.** Linux restricted it in response to a security
  flaw (CVE-2020-8694) in which power readings could leak secrets. The app shows
  "needs permission" and explains why. The documentation will give an optional
  command for the user to run. The app never changes permissions itself.
- **CPU fan speed** is not exposed on the development PC. The app will not load
  kernel modules to find it.
- **AMD CPUs** are supported through `k10temp` but cannot be tested on the
  development PC, so they are labelled untested. Throttling shows "not reported"
  where the CPU does not provide it.
- **NVIDIA and Intel GPUs** are named but show "not supported yet", and the GPU
  stress test refuses to run on them because it cannot watch their temperature.

## 5. Stress tests

The user picks CPU or GPU and a duration: 2, 10 (default) or 30 minutes, or a
custom time from 1 to 60 minutes. **[my call]**

### CPU workload

- One compute thread per logical CPU.
- Heavy AVX2 and FMA arithmetic when the CPU supports it, otherwise SSE2. Support
  is detected while running.
- Results are compared bit for bit with known answers built into the program.
  They are not calculated at start-up, because a faulty CPU could get them wrong.

### GPU workload

- A compute shader through `wgpu`, using Vulkan on Linux.
- Integer results are compared with known answers. Floating-point work supplies
  most of the heat. It is checked by running identical inputs several times and
  requiring identical outputs, as exact values can differ between GPU models.
- Work is sent in short pieces: about 20 ms each, never planned above 100 ms. It
  starts small and grows. The kernel documentation lists GPU job timeouts from 2
  to 60 seconds depending on version, so this leaves a wide margin.
- VRAM use is limited to the smaller of 1 GiB or 25% of free VRAM.
- The test must run on the same GPU whose temperature is being watched, matched
  by PCI address. Software renderers are refused.
- The desktop may feel slow during the test. The app says so beforehand.

## 6. Safety

### Before a test starts

The test is refused unless all of these are true:

- The main temperature sensor for the part is readable and plausible.
- A temperature limit is known (below).
- The part is at least 15 °C below its limit.
- The PC is not running on its own battery. Batteries in wireless mice and
  similar devices also appear in Linux and must be ignored.
- No other DebloatedStats test is running.

The user then sees what will run, for how long and the limit, and confirms.

### Temperature limit

- The limit is **5 °C below the critical temperature the hardware reports**. On
  the development PC that is 95 °C for the CPU. For the GPU it is 95 °C edge,
  105 °C junction and 95 °C memory.
- The user can lower a limit but never raise it above this.
- If no critical value is reported, or it is outside 60 to 120 °C, the limit is
  90 °C.

### While a test runs

- The sampling thread reads temperatures four times per second.
- It sends a heartbeat **only after a fresh, plausible reading below the limit**.
- The worker stops itself if it gets no heartbeat for 2 seconds, if the pipe to
  the app closes, or when its own timer reaches the chosen duration.

One mechanism therefore covers overheating, a lost sensor, a frozen app and a
crashed app.

The app also sends an explicit stop at the limit. If the worker has not exited
within 1 second, the app kills it.

A sensor counts as stuck if its value has not changed at all 30 seconds into
the test. The test then stops.

The first calculation error also ends the test, as there is no reason to keep
heating hardware that has already failed.

These are extra layers. The CPU and GPU keep their own built-in thermal
protection, which this program never alters.

### If the whole PC freezes or restarts

A "test in progress" marker is written before the test, and readings are flushed
to disk every 2 seconds. On the next start, the app finds the marker, recovers
the readings and says the PC may have crashed during the test.

## 7. Verdict

Checked in this order; the first match wins.

| Verdict | When |
|---|---|
| **Fail** | A calculation error, the GPU driver reset, or the hardware-based temperature limit was reached |
| **Inconclusive** | Stopped early by the user, a sensor was lost or stuck, the worker crashed, or the PC restarted |
| **Warning** | Thermal throttling, clearly worse than the baseline, or a limit the user had lowered was reached |
| **Pass** | None of the above |

- Pass is worded as "no problems found in this run", not proof of health.
- Every verdict lists its reasons. Likely causes such as dust are suggestions,
  never a diagnosis.
- Running below the maximum clock is not a fault by itself. With all cores loaded
  it is normal.
- Only thermal throttling counts, not normal power limiting. For AMD GPUs it
  comes from `gpu_metrics` when the format is recognised, otherwise it is "not
  reported".

## 8. Healthy numbers

The report compares against three sources, always labelled:

1. **Hardware limits** reported by the part itself.
2. **Your baseline**, a run you saved earlier.
3. **General guidance**, marked approximate. It never affects the verdict.

### Baseline rules **[my call]**

- The user saves a baseline with a button, and only from a Pass.
- It is compared only with runs of the same part, test type, test version and
  duration.
- The comparison uses the second half of each run, when temperatures have
  settled.
- "Clearly worse" means 8 °C or more hotter on average, or average clock 5% or
  more lower.
- Room temperature is an optional field. If both runs have it, the comparison
  uses degrees above room temperature. If not, the report says that a warmer room
  could explain part of the difference.

## 9. Reports

Each test creates a folder containing:

- `report.html`: one self-contained file, with no internet access needed. It has
  the verdict and reasons, minimum, average, maximum and settled average for each
  reading, graphs over time, the healthy-numbers comparison, test settings and
  hardware details.
- `samples.csv`: every raw reading with its time.
- `summary.json`: the same results in a form the app uses for baselines.

Reports include hardware models and the kernel version. They leave out the user
name, computer name and serial numbers, so they are safe to share.

Locations follow the Linux convention:

- Settings and themes: `~/.config/debloatedstats/`
- Reports and baselines: `~/.local/share/debloatedstats/`

## 10. Window and appearance

- Three areas: live readings, stress test, and settings.
- The user chooses components, then individual readings, and their order.
- Adjustable: text, background, accent and warning colours, font (from installed
  fonts), text size, spacing, and whether graphs are shown.
- Light and dark themes are included. Custom themes are saved as small text files.
- A damaged settings file is kept as a backup and replaced with defaults. It never
  stops the app from starting.

The exact look is not decided here. The owner will review mock-ups before the
window is built.

## 11. Privacy and weight

- The app makes no network connections.
- Targets while monitoring at the default refresh: under 1% of total CPU and under
  150 MB of RAM, with a program file under 30 MB. **[my call]** These are measured
  before v1 is called done. If one is missed, the owner decides what to do.

## 12. Testing

- **Without heating anything:** sensor code runs against saved copies of `/sys`
  and `/proc` files. Safety rules run against simulated temperatures, including
  overheating, missing, frozen and nonsensical sensors.
- **Failure drills:** kill the app, kill the worker, freeze the sampling thread
  and inject a wrong calculation. Each must stop the load and give the right
  verdict. These use a harmless dummy workload.
- **Known answers** are checked against a separate, simple implementation.
- **Real hardware comes last,** only after every drill passes. It starts with a
  30-second run available only to developers, then 2 minutes, then 10. Claude asks
  the owner before each first run of a real CPU or GPU load.

## 13. Build order

1. `core` and Linux sensors, printed as plain text to check the numbers.
2. Window with live readings, selection and themes, after mock-ups.
3. Safety system and worker process, using the dummy workload.
4. CPU test, verdict and report.
5. GPU test.
6. Baseline comparison, weight measurements and documentation.

Each step leaves something that works.

Building needs the Rust toolchain. `rustup` is preferred because it can add the
Windows target later. The current egui release (0.38) needs Rust 1.95 or newer.
The owner is asked before it is installed.

## 14. Left to the builder

- Exact crate versions, and which egui renderer uses less memory.
- Message format between the app and the worker.
- Internal names, file formats and graph drawing, within the rules above.
- The exact arithmetic in the workloads, provided the error checks hold.
