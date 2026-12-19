# Permissions

DebloatedStats runs as your normal user. It never asks for root, never changes
permissions and never loads kernel modules.

## CPU power shows "needs permission"

Linux lets only root read CPU power. This is on purpose: in 2020, researchers
showed that a program reading it very precisely could work out secrets such as
encryption keys (PLATYPUS, CVE-2020-8694). Newer CPUs and microcode make that
attack harder, but the restriction stayed.

Everything else works without this reading, including the stress tests and their
safety limits. Leaving it off is a perfectly good choice.

### Turning it on until the next restart

This gives your own user read access. **Any program you run can then read CPU
power too**, not only DebloatedStats.

```sh
sudo chgrp "$(id -g)" /sys/class/powercap/intel-rapl:0/energy_uj
sudo chmod g+r /sys/class/powercap/intel-rapl:0/energy_uj
```

To undo it, restart the PC, or run:

```sh
sudo chmod 400 /sys/class/powercap/intel-rapl:0/energy_uj
```

## CPU fan speed is missing

Many mainboards only show fan speeds after an extra kernel module is loaded.
DebloatedStats does not do that for you, as the wrong module can cause problems.
