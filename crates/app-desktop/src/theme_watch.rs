//! Thème de Windows : mode clair / sombre des applications et couleur d'accent, lus au
//! registre de l'utilisateur, puis suivis en direct.
//!
//! - Mode : `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize`,
//!   valeur `AppsUseLightTheme` (0 = sombre). C'est le réglage « Mode d'application par
//!   défaut » de Paramètres → Personnalisation → Couleurs.
//! - Accent : `HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Accent`, valeur
//!   `AccentPalette` : 8 couleurs RVBA de 4 octets, de la plus claire à la plus foncée ; la
//!   4e est la couleur choisie, la 8e ne sert pas. Ce sont les nuances que Windows utilise
//!   lui-même (claires sur fond sombre, foncées sur fond clair).
//!
//! Suivi sans polling : un thread dort dans `WaitForMultipleObjects` sur deux événements que
//! Windows signale quand l'une des deux clés change (`RegNotifyChangeKeyValue`). Il ne se
//! réveille donc qu'au changement de thème (0 % de CPU au repos, une pile de 64 Kio).

/// Thème lu au registre.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct WinTheme {
    pub dark: bool,
    /// Les sept nuances de l'accent (RVB), de la plus claire à la plus foncée. `None` : pas
    /// d'accent lisible (hors Windows, registre illisible) : l'interface garde le sien.
    pub accent: Option<[[u8; 3]; 7]>,
}

impl Default for WinTheme {
    /// Thème d'onde avant la lecture du registre (et hors Windows) : sombre, accent violet.
    fn default() -> Self {
        Self {
            dark: true,
            accent: None,
        }
    }
}

#[cfg(windows)]
mod sys {
    use super::WinTheme;
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_NOTIFY, KEY_READ, REG_BINARY, REG_DWORD,
        REG_NOTIFY_CHANGE_LAST_SET, REG_NOTIFY_THREAD_AGNOSTIC, REG_VALUE_TYPE, RegCloseKey,
        RegNotifyChangeKeyValue, RegOpenKeyExW, RegQueryValueExW,
    };
    use windows_sys::Win32::System::Threading::{
        CreateEventW, INFINITE, WaitForMultipleObjects, WaitForSingleObject,
    };

    const PERSONALIZE: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
    const ACCENT: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Accent";

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Clé de registre ouverte, refermée à la fin.
    struct Key(HKEY);

    impl Key {
        fn open(path: &str) -> Option<Key> {
            let path = wide(path);
            let mut hkey: HKEY = std::ptr::null_mut();
            // SAFETY: `path` est une chaîne UTF-16 terminée par 0 qui vit pendant l'appel ;
            // `hkey` est une variable locale où Windows écrit la clé ouverte.
            let r = unsafe {
                RegOpenKeyExW(
                    HKEY_CURRENT_USER,
                    path.as_ptr(),
                    0,
                    KEY_READ | KEY_NOTIFY,
                    &mut hkey,
                )
            };
            (r == ERROR_SUCCESS).then_some(Key(hkey))
        }

        /// Lit une valeur dans `buf` ; rend son type et sa taille.
        fn query(&self, name: &str, buf: &mut [u8]) -> Option<(REG_VALUE_TYPE, usize)> {
            let name = wide(name);
            let mut kind: REG_VALUE_TYPE = 0;
            let mut len = u32::try_from(buf.len()).ok()?;
            // SAFETY: clé ouverte ; `name` terminé par 0 ; `buf` est valide en écriture sur
            // `len` octets, et Windows n'écrit pas au-delà (il renvoie ERROR_MORE_DATA).
            let r = unsafe {
                RegQueryValueExW(
                    self.0,
                    name.as_ptr(),
                    std::ptr::null(),
                    &mut kind,
                    buf.as_mut_ptr(),
                    &mut len,
                )
            };
            (r == ERROR_SUCCESS).then_some((kind, len as usize))
        }

        /// Demande à Windows de signaler `event` au prochain changement d'une valeur de la clé.
        fn arm(&self, event: HANDLE) -> bool {
            // SAFETY: clé ouverte avec KEY_NOTIFY ; `event` est un événement valide. Avec
            // REG_NOTIFY_THREAD_AGNOSTIC, l'abonnement ne dépend pas de la vie du thread.
            let r = unsafe {
                RegNotifyChangeKeyValue(
                    self.0,
                    0,
                    REG_NOTIFY_CHANGE_LAST_SET | REG_NOTIFY_THREAD_AGNOSTIC,
                    event,
                    1,
                )
            };
            r == ERROR_SUCCESS
        }
    }

    impl Drop for Key {
        fn drop(&mut self) {
            // SAFETY: clé ouverte par RegOpenKeyExW, refermée une seule fois.
            unsafe {
                RegCloseKey(self.0);
            }
        }
    }

    fn read_dark(key: Option<&Key>) -> bool {
        let mut buf = [0u8; 4];
        match key.and_then(|k| k.query("AppsUseLightTheme", &mut buf)) {
            Some((REG_DWORD, 4)) => u32::from_le_bytes(buf) == 0,
            // Valeur absente : on garde le thème sombre historique d'onde.
            _ => true,
        }
    }

    fn read_accent(key: Option<&Key>) -> Option<[[u8; 3]; 7]> {
        let mut buf = [0u8; 32];
        match key?.query("AccentPalette", &mut buf)? {
            (REG_BINARY, n) if n >= 28 => {
                let mut shades = [[0u8; 3]; 7];
                for (i, s) in shades.iter_mut().enumerate() {
                    s.copy_from_slice(&buf[i * 4..i * 4 + 3]);
                }
                Some(shades)
            }
            _ => None,
        }
    }

    pub fn read() -> WinTheme {
        WinTheme {
            dark: read_dark(Key::open(PERSONALIZE).as_ref()),
            accent: read_accent(Key::open(ACCENT).as_ref()),
        }
    }

    /// Événement Windows (réinitialisé automatiquement), refermé à la fin.
    struct Event(HANDLE);

    impl Event {
        fn new() -> Option<Event> {
            // SAFETY: événement anonyme, attributs par défaut ; vérifié non nul.
            let h = unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) };
            (!h.is_null()).then_some(Event(h))
        }

        fn is_set(&self) -> bool {
            // SAFETY: événement valide ; attente nulle (simple lecture de l'état). Sur un
            // événement à réinitialisation automatique, la lecture le remet à zéro.
            unsafe { WaitForSingleObject(self.0, 0) == WAIT_OBJECT_0 }
        }
    }

    impl Drop for Event {
        fn drop(&mut self) {
            // SAFETY: handle créé par CreateEventW, fermé une seule fois.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    pub fn watch(on_change: impl Fn(WinTheme)) {
        let (Some(mode_key), Some(accent_key)) = (Key::open(PERSONALIZE), Key::open(ACCENT)) else {
            return;
        };
        let (Some(mode_ev), Some(accent_ev)) = (Event::new(), Event::new()) else {
            return;
        };
        if !mode_key.arm(mode_ev.0) || !accent_key.arm(accent_ev.0) {
            return;
        }
        let mut last = super::read();
        let handles = [mode_ev.0, accent_ev.0];
        loop {
            // SAFETY: deux événements valides pendant toute la boucle ; attente infinie, le
            // thread dort jusqu'à un changement.
            let r = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) };
            if r != WAIT_OBJECT_0 && r != WAIT_OBJECT_0 + 1 {
                return;
            }
            // Réabonne la clé (ou les deux) qui a changé : un abonnement ne sert qu'une fois.
            let mode_fired = r == WAIT_OBJECT_0 || mode_ev.is_set();
            let accent_fired = r == WAIT_OBJECT_0 + 1 || accent_ev.is_set();
            if (mode_fired && !mode_key.arm(mode_ev.0))
                || (accent_fired && !accent_key.arm(accent_ev.0))
            {
                return;
            }
            let now = super::read();
            if now != last {
                last = now;
                on_change(now);
            }
        }
    }
}

/// Thème actuel de Windows (deux lectures du registre : quelques microsecondes).
/// Pour les essais : `ONDE_THEME=clair` ou `ONDE_THEME=sombre` impose le mode (l'accent reste
/// celui de Windows).
pub fn read() -> WinTheme {
    #[cfg(windows)]
    let mut t = sys::read();
    #[cfg(not(windows))]
    let mut t = WinTheme::default();
    match std::env::var("ONDE_THEME").as_deref() {
        Ok("clair") => t.dark = false,
        Ok("sombre") => t.dark = true,
        _ => {}
    }
    t
}

/// Lance le thread qui suit le thème de Windows ; `on_change` est appelé (sur ce thread) à
/// chaque changement du mode ou de l'accent.
pub fn spawn_watcher(on_change: impl Fn(WinTheme) + Send + 'static) {
    #[cfg(windows)]
    {
        let _ = std::thread::Builder::new()
            .name("onde-theme".into())
            .stack_size(64 * 1024)
            .spawn(move || sys::watch(on_change));
    }
    #[cfg(not(windows))]
    {
        let _ = on_change;
    }
}
