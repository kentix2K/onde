//! Heure **locale** de l'appareil (pour « Bonjour » / « Bonsoir » de l'Accueil).
//!
//! La bibliothèque standard de Rust ne connaît que l'heure universelle (UTC) : le fuseau
//! horaire se demande au système.
//! - **iPhone** : `NSTimeZone.localTimeZone` de Foundation (décalage en secondes, heure d'été
//!   comprise), ajouté à l'heure UTC.
//! - **Windows** (fenêtre de test) : `GetLocalTime` de Win32.
//! - Ailleurs (Linux, fenêtre de test seulement) : heure UTC, faute d'appel simple sans
//!   dépendance de plus.

/// Heure locale, de 0 à 23.
pub fn local_hour() -> u32 {
    imp::local_hour()
}

/// « Bonjour » de 5 h à 17 h 59, « Bonsoir » le reste du temps.
pub fn greeting(hour: u32) -> &'static str {
    if (5..18).contains(&hour) {
        "Bonjour"
    } else {
        "Bonsoir"
    }
}

/// Heure (0 à 23) d'un instant UTC décalé de `offset` secondes.
#[cfg(any(not(windows), test))]
fn hour_at(unix_secs: u64, offset: i64) -> u32 {
    let local = i64::try_from(unix_secs).unwrap_or(0) + offset;
    (local.rem_euclid(86_400) / 3600) as u32
}

#[cfg(not(windows))]
fn unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(target_os = "ios")]
mod imp {
    use objc2_foundation::NSTimeZone;

    pub fn local_hour() -> u32 {
        // Fuseau réglé sur le téléphone ; `secondsFromGMT` tient compte de l'heure d'été.
        let offset = NSTimeZone::localTimeZone().secondsFromGMT() as i64;
        super::hour_at(super::unix_secs(), offset)
    }
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;

    pub fn local_hour() -> u32 {
        let mut now = SYSTEMTIME {
            wYear: 0,
            wMonth: 0,
            wDayOfWeek: 0,
            wDay: 0,
            wHour: 0,
            wMinute: 0,
            wSecond: 0,
            wMilliseconds: 0,
        };
        // SAFETY: `GetLocalTime` remplit la structure pointée, qui vit sur la pile pendant
        // tout l'appel ; il n'échoue pas et ne garde pas le pointeur.
        unsafe { GetLocalTime(&mut now) };
        u32::from(now.wHour).min(23)
    }
}

#[cfg(not(any(target_os = "ios", windows)))]
mod imp {
    pub fn local_hour() -> u32 {
        super::hour_at(super::unix_secs(), 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn greeting_follows_the_hour() {
        assert_eq!(greeting(4), "Bonsoir");
        assert_eq!(greeting(5), "Bonjour");
        assert_eq!(greeting(17), "Bonjour");
        assert_eq!(greeting(18), "Bonsoir");
        assert_eq!(greeting(23), "Bonsoir");
        assert_eq!(greeting(0), "Bonsoir");
    }

    #[test]
    fn hour_applies_the_offset() {
        // 2026-12-10 22:30:00 UTC.
        let t = 1_796_941_800;
        assert_eq!(hour_at(t, 0), 22);
        assert_eq!(hour_at(t, 3600), 23, "Paris en hiver");
        assert_eq!(hour_at(t, 2 * 3600), 0, "le lendemain");
        assert_eq!(hour_at(t, -5 * 3600), 17);
        assert_eq!(hour_at(0, -3600), 23, "avant 1970");
        assert!(local_hour() < 24);
    }
}
