//! Auto-mesure du processus (mode `bench`) : temps CPU cumulé et working set privé.

use std::time::Duration;

#[cfg(windows)]
pub fn cpu_time() -> Duration {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    // SAFETY: FILETIME est une structure POD ; zéro est une valeur valide.
    let (mut cr, mut ex, mut k, mut u): (FILETIME, FILETIME, FILETIME, FILETIME) =
        unsafe { std::mem::zeroed() };
    // SAFETY: pseudo-handle du processus courant (toujours valide) et quatre FILETIME locales.
    let ok = unsafe { GetProcessTimes(GetCurrentProcess(), &mut cr, &mut ex, &mut k, &mut u) };
    if ok == 0 {
        return Duration::ZERO;
    }
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    Duration::from_nanos((ticks(k) + ticks(u)) * 100)
}

#[cfg(windows)]
pub fn private_ws_mb() -> f64 {
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    // SAFETY: structure POD entièrement initialisée à zéro.
    let mut c: PROCESS_MEMORY_COUNTERS_EX2 = unsafe { std::mem::zeroed() };
    c.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
    // SAFETY: pseudo-handle valide ; pointeur vers une EX2 dont la taille est dans `cb`.
    let ok = unsafe {
        GetProcessMemoryInfo(
            GetCurrentProcess(),
            &mut c as *mut PROCESS_MEMORY_COUNTERS_EX2 as *mut PROCESS_MEMORY_COUNTERS,
            c.cb,
        )
    };
    if ok == 0 {
        0.0
    } else {
        c.PrivateWorkingSetSize as f64 / (1024.0 * 1024.0)
    }
}

#[cfg(not(windows))]
pub fn cpu_time() -> Duration {
    Duration::ZERO
}

#[cfg(not(windows))]
pub fn private_ws_mb() -> f64 {
    0.0
}
