//! Petits services dépendant du système.

/// Passe le thread courant en priorité basse : scan, miniatures, recherche de fond.
/// Sous Windows, le « mode arrière-plan » baisse aussi la priorité des accès disque et mémoire,
/// pour que l'audio et l'UI passent toujours devant.
pub fn lower_current_thread_priority() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN,
        };
        // SAFETY: GetCurrentThread renvoie un pseudo-handle toujours valide pour le thread
        // appelant ; SetThreadPriority ne fait que modifier la priorité de ce thread.
        unsafe {
            SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
        }
    }
}

/// Fenêtre réduite : demande à Windows de sortir de la RAM les pages inutilisées du
/// processus (les caches viennent d'être vidés, mais l'allocateur garde la mémoire libérée).
/// Les pages encore utiles (audio) reviennent d'elles-mêmes au besoin.
pub fn trim_working_set() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
        // SAFETY: pseudo-handle du processus courant ; (usize::MAX, usize::MAX) est la valeur
        // documentée pour « retirer autant de pages que possible » du working set.
        unsafe {
            SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
        }
    }
}
