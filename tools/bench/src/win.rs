//! Lecture des compteurs Win32 d'un processus enfant.

use std::mem::{size_of, zeroed};
use std::os::windows::io::AsRawHandle;
use std::process::Child;
use std::time::Duration;

use windows_sys::Win32::Foundation::{FILETIME, HANDLE};
use windows_sys::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2,
};
use windows_sys::Win32::System::Threading::GetProcessTimes;

use crate::Mem;

/// Mémoire du processus. `PrivateWorkingSetSize` (structure EX2, Windows 11 22H2+) est la
/// valeur « Mémoire (jeu de travail privé) » du Gestionnaire des tâches.
pub fn memory(child: &Child) -> Mem {
    let h = child.as_raw_handle() as HANDLE;
    // SAFETY: structure POD Win32, entièrement initialisée à zéro avant l'appel.
    let mut c: PROCESS_MEMORY_COUNTERS_EX2 = unsafe { zeroed() };
    c.cb = size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
    // SAFETY: `h` est le handle valide du processus enfant (possédé par `child`, encore vivant) ;
    // le pointeur vise une structure EX2 dont la taille est passée dans `cb`, comme l'exige l'API.
    let ok = unsafe {
        GetProcessMemoryInfo(
            h,
            &mut c as *mut PROCESS_MEMORY_COUNTERS_EX2 as *mut PROCESS_MEMORY_COUNTERS,
            c.cb,
        )
    };
    if ok == 0 {
        return Mem::default();
    }
    Mem {
        private_ws: c.PrivateWorkingSetSize as u64,
        commit: c.PrivateUsage as u64,
        ws: c.WorkingSetSize as u64,
        peak_ws: c.PeakWorkingSetSize as u64,
    }
}

/// Temps CPU cumulé (noyau + utilisateur) du processus.
pub fn cpu_time(child: &Child) -> Duration {
    let h = child.as_raw_handle() as HANDLE;
    // SAFETY: FILETIME est une structure POD ; zéro est une valeur valide.
    let (mut cr, mut ex, mut k, mut u): (FILETIME, FILETIME, FILETIME, FILETIME) =
        unsafe { zeroed() };
    // SAFETY: handle valide du processus enfant ; quatre pointeurs vers des FILETIME locales.
    let ok = unsafe { GetProcessTimes(h, &mut cr, &mut ex, &mut k, &mut u) };
    if ok == 0 {
        return Duration::ZERO;
    }
    let ticks = |t: FILETIME| ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64;
    // Unité FILETIME : 100 ns.
    Duration::from_nanos((ticks(k) + ticks(u)) * 100)
}
