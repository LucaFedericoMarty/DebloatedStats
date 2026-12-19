//! What the operating system does for our threads. All of it is optional: if a
//! call fails, the test still works.

/// Lets every other program go first. The window and the safety checks must stay
/// responsive at full load.
#[cfg(target_os = "linux")]
pub fn lower_priority() {
    // SAFETY: plain numbers only. On Linux, 0 means the calling thread.
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, 0, 15);
    }
}

/// The logical CPUs this process may use.
#[cfg(target_os = "linux")]
pub fn cpus() -> Vec<usize> {
    // SAFETY: an all-zero `cpu_set_t` is a valid empty set. The call gets its real
    // size, and only writes inside it.
    let set = unsafe {
        let mut set: libc::cpu_set_t = std::mem::zeroed();
        if libc::sched_getaffinity(0, size_of::<libc::cpu_set_t>(), &raw mut set) != 0 {
            return fallback();
        }
        set
    };
    let cpus: Vec<usize> = (0..libc::CPU_SETSIZE as usize)
        // SAFETY: `cpu` is below CPU_SETSIZE, the number of bits in the set.
        .filter(|cpu| unsafe { libc::CPU_ISSET(*cpu, &set) })
        .collect();
    if cpus.is_empty() { fallback() } else { cpus }
}

/// Keeps the calling thread on one logical CPU, so that an error names a core.
#[cfg(target_os = "linux")]
pub fn stay_on(cpu: usize) {
    if cpu >= libc::CPU_SETSIZE as usize {
        return;
    }
    // SAFETY: an all-zero `cpu_set_t` is a valid empty set, `cpu` was checked
    // above, and the call only reads the set, whose real size it gets.
    unsafe {
        let mut set: libc::cpu_set_t = std::mem::zeroed();
        libc::CPU_SET(cpu, &mut set);
        libc::sched_setaffinity(0, size_of::<libc::cpu_set_t>(), &raw const set);
    }
}

#[cfg(not(target_os = "linux"))]
pub fn lower_priority() {}

#[cfg(not(target_os = "linux"))]
pub fn cpus() -> Vec<usize> {
    fallback()
}

#[cfg(not(target_os = "linux"))]
pub fn stay_on(_cpu: usize) {}

fn fallback() -> Vec<usize> {
    (0..std::thread::available_parallelism().map_or(1, usize::from)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_every_cpu_this_process_may_use() {
        assert_eq!(
            cpus().len(),
            std::thread::available_parallelism().unwrap().get()
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_thread_stays_where_it_is_put() {
        let last = *cpus().last().unwrap();
        // On its own thread, so that other tests keep all CPUs.
        std::thread::spawn(move || {
            stay_on(last);
            assert_eq!(cpus(), [last]);
        })
        .join()
        .unwrap();
    }
}
