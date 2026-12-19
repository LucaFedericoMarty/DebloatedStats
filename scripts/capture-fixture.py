#!/usr/bin/env python3
"""Save this PC's sensor files as a test fixture (read-only, no root needed).

Only the files listed here are copied. Serial numbers, host names, user names
and network addresses are never read.

Output is one entry per line, tab separated:
  f <path> <text, with newlines as \\n>
  b <path> <hex bytes>
  l <path> <symlink target>
  d <path>                       a file that exists but cannot be read
"""
import glob
import os
import re
import sys

entries = {}


def record(path):
    """Record every symlink on the way to `path`, then the file itself."""
    todo, at = path.strip("/").split("/"), ""
    while todo:
        step = f"{at}/{todo.pop(0)}"
        if os.path.islink(step):
            target = os.readlink(step)
            entries[step] = ("l", target)
            real = os.path.normpath(os.path.join(at, target))
            todo, at = real.strip("/").split("/") + todo, ""
        else:
            at = step
    return at


def grab(pattern, binary=False, keep=None):
    for path in sorted(glob.glob(pattern)):
        real = record(path)
        if os.path.isdir(real):
            continue
        try:
            raw = open(real, "rb").read()
        except PermissionError:
            entries[real] = ("d", "")
            continue
        except OSError:
            continue
        if binary:
            entries[real] = ("b", raw.hex())
            continue
        text = raw.decode()
        if keep:
            text = "".join(l for l in text.splitlines(True) if re.match(keep, l))
        entries[real] = ("f", text.replace("\n", "\\n").replace("\t", " "))


CPU = "/sys/devices/system/cpu/cpu[0-9]*"
for name in ("topology/core_id", "topology/physical_package_id",
             "cpufreq/scaling_cur_freq",
             "thermal_throttle/core_throttle_count",
             "thermal_throttle/package_throttle_count"):
    grab(f"{CPU}/{name}")
grab("/proc/cpuinfo", keep=r"(processor|vendor_id|model name)\s")
grab("/proc/stat", keep=r"cpu")
grab("/proc/meminfo", keep=r"(Mem|Swap)(Total|Free|Available)")
for name in ("name", "energy_uj", "max_energy_range_uj"):
    grab(f"/sys/class/powercap/*/{name}")

for hwmon in sorted(glob.glob("/sys/class/hwmon/hwmon*")):
    name = open(f"{hwmon}/name").read().strip()
    if name not in ("coretemp", "k10temp", "amdgpu", "nvme"):
        continue
    for file in ("name", "device", "temp*_*", "freq*_*", "in*_*", "fan*_input",
                 "power1_average", "power1_input"):
        grab(f"{hwmon}/{file}")

for card in sorted(glob.glob("/sys/class/drm/card[0-9]")):
    for file in ("vendor", "device", "class", "driver", "gpu_busy_percent",
                 "mem_info_vram_used", "mem_info_vram_total"):
        grab(f"{card}/device/{file}")
    grab(f"{card}/device/gpu_metrics", binary=True)

for file in ("model", "address"):
    grab(f"/sys/class/nvme/nvme*/{file}")
grab("/sys/block/*/size")
grab("/proc/diskstats", keep=r"\s*\d+\s+\d+\s+(nvme\d+n\d+|sd[a-z]+)\s")

for path, (kind, payload) in sorted(entries.items()):
    sys.stdout.write(f"{kind}\t{path.lstrip('/')}\t{payload}\n")
