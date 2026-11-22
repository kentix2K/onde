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
}
