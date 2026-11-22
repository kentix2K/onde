//! Dossiers de l'appli mobile.
//!
//! - iPhone : la **musique** est dans les « Documents » de l'app, visibles dans l'app Fichiers
//!   (Sur mon iPhone → onde) et depuis un PC (« Appareils Apple » / iTunes, partage de
//!   fichiers). Les **données d'onde** (index, miniatures, playlists) sont dans
//!   `Library/Application Support/onde`, invisibles pour l'utilisateur.
//! - PC (tests) : `ONDE_MOBILE_MUSIC` et `ONDE_MOBILE_DATA`.

use std::path::PathBuf;

#[derive(Clone)]
pub struct MobilePaths {
    pub music_dir: PathBuf,
    pub data_dir: PathBuf,
}

impl MobilePaths {
    pub fn resolve() -> MobilePaths {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let music_dir = std::env::var_os("ONDE_MOBILE_MUSIC")
            .map(PathBuf::from)
            .or_else(|| home.as_ref().map(|h| h.join("Documents")))
            .unwrap_or_else(|| PathBuf::from("Documents"));
        let data_dir = std::env::var_os("ONDE_MOBILE_DATA")
            .map(PathBuf::from)
            .or_else(|| {
                home.as_ref()
                    .map(|h| h.join("Library").join("Application Support").join("onde"))
            })
            .unwrap_or_else(|| PathBuf::from("onde-data"));
        let _ = std::fs::create_dir_all(&music_dir);
        let _ = std::fs::create_dir_all(&data_dir);
        MobilePaths {
            music_dir,
            data_dir,
        }
    }

    pub fn library(&self) -> PathBuf {
        self.data_dir.join("library.bin")
    }

    pub fn covers(&self) -> PathBuf {
        self.data_dir.join("covers")
    }

    /// Musique reçue du PC (gérée par la synchronisation, invisible dans l'app Fichiers).
    pub fn sync_dir(&self) -> PathBuf {
        self.data_dir.join("music")
    }

    /// Association avec le PC (adresse, jeton, nom) et changements à lui envoyer.
    pub fn sync_state(&self) -> PathBuf {
        self.data_dir.join("sync.txt")
    }

    pub fn sync_pending(&self) -> PathBuf {
        self.data_dir.join("sync-pending.txt")
    }

    /// Crée le dossier de musique synchronisée et l'exclut de la sauvegarde iCloud (la
    /// musique est déjà sur le PC : inutile d'occuper des Go de stockage iCloud).
    pub fn prepare_sync_dir(&self) {
        let dir = self.sync_dir();
        let _ = std::fs::create_dir_all(&dir);
        #[cfg(target_os = "ios")]
        exclude_from_backup(&dir);
    }
}

#[cfg(target_os = "ios")]
fn exclude_from_backup(dir: &std::path::Path) {
    use objc2_foundation::{NSNumber, NSString, NSURL, NSURLIsExcludedFromBackupKey};
    let url = NSURL::fileURLWithPath(&NSString::from_str(&dir.to_string_lossy()));
    let yes = NSNumber::numberWithBool(true);
    // SAFETY : URL de fichier valide, clé statique de Foundation, valeur NSNumber.
    unsafe {
        let _ = url.setResourceValue_forKey_error(Some(&yes), NSURLIsExcludedFromBackupKey);
    }
}
