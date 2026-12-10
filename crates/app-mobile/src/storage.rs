//! Espace qu'onde occupe sur l'appareil (carte « Stockage » des Réglages).
//!
//! « Utilisé » = taille des fichiers des dossiers d'onde (musique copiée à la main, musique
//! synchronisée, index, miniatures). La capacité vient du système sur iPhone
//! (`NSFileManager attributesOfFileSystemForPath` → `NSFileSystemSize`) ; ailleurs (fenêtre de
//! test sur PC) on prend une valeur de repli fixe, faute d'API standard.
//!
//! Tout ceci parcourt le disque : à appeler depuis un thread de travail, jamais depuis le thread
//! de l'interface.

use std::path::{Path, PathBuf};

/// Capacité supposée quand le système ne la donne pas (fenêtre de test sur PC).
const FALLBACK_CAPACITY: u64 = 64_000_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Usage {
    /// Octets occupés par onde.
    pub used: u64,
    /// Capacité de l'appareil, en octets (jamais 0).
    pub capacity: u64,
}

impl Usage {
    /// Part de la capacité occupée par onde, de 0 à 1.
    pub fn ratio(&self) -> f32 {
        (self.used as f64 / self.capacity.max(1) as f64).clamp(0.0, 1.0) as f32
    }
}

/// Mesure la taille de `roots` (un dossier contenu dans un autre n'est compté qu'une fois) et
/// lit la capacité du volume qui porte `device_path`.
pub fn measure(roots: &[PathBuf], device_path: &Path) -> Usage {
    let used = roots
        .iter()
        .enumerate()
        .filter(|(i, r)| {
            // Ignore un dossier déjà couvert par un autre (ou en double).
            !roots
                .iter()
                .enumerate()
                .any(|(j, o)| j != *i && r.starts_with(o) && (**r != *o || j < *i))
        })
        .map(|(_, r)| dir_size(r))
        .sum();
    Usage {
        used,
        capacity: device_capacity(device_path)
            .filter(|c| *c > 0)
            .unwrap_or(FALLBACK_CAPACITY),
    }
}

/// Somme des tailles des fichiers sous `root`. Les liens symboliques ne sont pas suivis, ce
/// qui est illisible est ignoré.
fn dir_size(root: &Path) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                stack.push(entry.path());
            } else if kind.is_file()
                && let Ok(meta) = entry.metadata()
            {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

/// Capacité totale du volume qui porte `path` (iPhone).
#[cfg(target_os = "ios")]
fn device_capacity(path: &Path) -> Option<u64> {
    use objc2_foundation::{NSFileManager, NSFileSystemSize, NSNumber, NSString};
    let manager = NSFileManager::defaultManager();
    let ns_path = NSString::from_str(&path.to_string_lossy());
    let attributes = manager.attributesOfFileSystemForPath_error(&ns_path).ok()?;
    // SAFETY : `NSFileSystemSize` est une constante de Foundation, valide pendant toute la
    // vie du processus.
    let key = unsafe { NSFileSystemSize };
    let size = attributes.objectForKey(key)?.downcast::<NSNumber>().ok()?;
    Some(size.unsignedLongLongValue())
}

/// Pas d'API standard pour la capacité d'un volume : valeur de repli.
#[cfg(not(target_os = "ios"))]
fn device_capacity(_path: &Path) -> Option<u64> {
    None
}

/// « 6,2 Go », « 512 Mo », « 340 Ko » : unités décimales comme dans les Réglages d'iOS,
/// virgule décimale française.
pub fn format_size(bytes: u64) -> String {
    if bytes >= 1_000_000_000 {
        format!("{:.1} Go", bytes as f64 / 1e9).replace('.', ",")
    } else if bytes >= 1_000_000 {
        format!("{} Mo", (bytes as f64 / 1e6).round() as u64)
    } else {
        format!("{} Ko", (bytes as f64 / 1e3).round() as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_formatted_in_french() {
        assert_eq!(format_size(6_200_000_000), "6,2 Go");
        assert_eq!(format_size(1_000_000_000), "1,0 Go");
        assert_eq!(format_size(512_400_000), "512 Mo");
        assert_eq!(format_size(340_000), "340 Ko");
        assert_eq!(format_size(0), "0 Ko");
    }

    #[test]
    fn ratio_is_clamped() {
        let u = |used, capacity| Usage { used, capacity };
        assert_eq!(u(0, 100).ratio(), 0.0);
        assert_eq!(u(25, 100).ratio(), 0.25);
        assert_eq!(u(500, 100).ratio(), 1.0);
        assert_eq!(u(5, 0).ratio(), 1.0);
    }

    #[test]
    fn nested_roots_are_counted_once() {
        let base = std::env::temp_dir().join(format!("onde-storage-test-{}", std::process::id()));
        let inner = base.join("data");
        std::fs::create_dir_all(inner.join("music")).unwrap_or_default();
        std::fs::write(base.join("a.bin"), vec![0u8; 1000]).unwrap_or_default();
        std::fs::write(inner.join("music").join("b.bin"), vec![0u8; 500]).unwrap_or_default();
        let both = measure(&[base.clone(), inner.clone()], &base);
        let reversed = measure(&[inner.clone(), base.clone()], &base);
        let twice = measure(&[inner.clone(), inner.clone()], &base);
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(both.used, 1500);
        assert_eq!(reversed.used, 1500);
        assert_eq!(twice.used, 500);
        assert_eq!(both.capacity, FALLBACK_CAPACITY);
    }
}
