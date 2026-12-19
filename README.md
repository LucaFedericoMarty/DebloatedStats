# DebloatedStats

A small, light hardware monitor with stress tests. It shows what your PC is doing
and helps you find out whether it overheats or makes mistakes under load.

Version 1 runs on x86-64 Linux. Windows and an in-game overlay are planned.

## What it does

- **Live readings** for the CPU, graphics card, memory and drives: usage,
  temperature, clock, power, fan, voltage and more. You choose the parts and the
  individual readings, and their order.
- **Your look:** light and dark themes, your own colours, any installed font, text
  size, spacing, and a compact mode for a narrow window.
- **Stress tests** for the CPU or graphics card, from 1 to 60 minutes. Every
  calculation is checked.
- **Reports** with a verdict, statistics, graphs and a comparison with a good run
  that you saved earlier.

It only reads. It never changes clocks, voltages, power limits or fans, never
needs root, and never uses the network.

## Build and run

You need Rust 1.95 or newer and a C compiler.

```sh
cargo build --release
./target/release/debloatedstats          # the window
./target/release/debloatedstats --print  # every reading once, as text
```

Use the release build for stress tests and daily use.

## What works on which hardware

| Part | Status |
|---|---|
| Intel CPUs | Tested on a Core i5-12400F |
| AMD CPUs | Written, but not tested on a real one. Please report problems. |
| AMD graphics cards | Tested on a Radeon RX 6600 |
| NVIDIA and Intel graphics | Listed, but not supported yet. The stress test refuses them. |
| NVMe drives | Temperature and speed |
| SATA and USB drives | Speed only |

## Stress tests

**Save your work first.** A PC that is unstable can freeze or restart under full
load. That is what the test is meant to find out.

A test stops by itself when:

- the time is up,
- a temperature comes within 5 °C of what the hardware calls critical. You can
  choose a lower limit, but not a higher one,
- a temperature cannot be read for two seconds, or never changes,
- a calculation is wrong, or
- the window closes, freezes or crashes. The load runs in a separate process that
  ends itself if the window goes quiet for two seconds.

### What the verdict means

| Verdict | Meaning |
|---|---|
| Pass | No problems were found in this run |
| Warning | Heat slowed the part down, it did clearly worse than your baseline, or it reached a limit you had lowered |
| Fail | A wrong result, a graphics driver reset, or the safe temperature limit was reached |
| Inconclusive | The test was cut short, so it says nothing either way |

**A Pass is not proof that the hardware is perfect.** It means that this part did
this kind of work for this long without a mistake. Faults that need other work,
more time or a warmer day can stay hidden. Memory, drives and the power supply are
not tested.

**A baseline** is the best way to notice slow changes such as dust or old thermal
paste. Save one when the PC is clean and healthy, and note the room temperature.
Later tests of the same length are compared with it.

## Files

- Settings and themes: `~/.config/debloatedstats/`
- Reports and baselines: `~/.local/share/debloatedstats/`

Reports name your hardware and kernel version, but not your user name, computer
name or serial numbers.

## More

- [Permissions](docs/permissions.md): why CPU power is hidden, and how to show it
- [Design](docs/superpowers/specs/2026-12-19-linux-monitor-stress-design.md)

For development, `./scripts/check.sh` runs every check. None of them put a lasting
load on the PC.

## License

MIT
