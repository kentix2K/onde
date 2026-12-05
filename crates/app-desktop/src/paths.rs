//! Emplacement des données d'onde et liste des dossiers de musique de l'utilisateur.
//!
//! Windows : `%APPDATA%\onde\` ; Linux : `~/.local/share/onde/`. La variable d'environnement
//! `ONDE_DATA_DIR` permet de pointer ailleurs (tests et mesures, sans toucher aux vraies données).

use std::path::{Path, PathBuf};

pub struct AppPaths {
    pub data_dir: PathBuf,
}

impl AppPaths {
    pub fn resolve() -> AppPaths {
        let data_dir = std::env::var_os("ONDE_DATA_DIR")
            .map(PathBuf::from)
            .or_else(|| directories::BaseDirs::new().map(|b| b.data_dir().join("onde")))
            .unwrap_or_else(|| PathBuf::from("onde-data"));
        AppPaths { data_dir }
    }
    pub fn library(&self) -> PathBuf {
        self.data_dir.join("library.bin")
    }
    pub fn covers(&self) -> PathBuf {
        self.data_dir.join("covers")
    }
    /// Paroles synchronisées : `<clé du chemin>.lrc` (remplies par `tools/fetch-lyrics.py`).
    pub fn lyrics(&self) -> PathBuf {
        self.data_dir.join("lyrics")
    }
    pub fn settings(&self) -> PathBuf {
        self.data_dir.join("settings.txt")
    }
    fn roots_file(&self) -> PathBuf {
        self.data_dir.join("roots.txt")
    }

    /// Dossiers (ou fichiers) ajoutés par l'utilisateur, un par ligne.
    pub fn load_roots(&self) -> Vec<PathBuf> {
        std::fs::read_to_string(self.roots_file())
            .map(|s| {
                s.lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .map(PathBuf::from)
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn save_roots(&self, roots: &[PathBuf]) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.data_dir)?;
        let text: String = roots.iter().map(|r| format!("{}\n", r.display())).collect();
        let tmp = self.roots_file().with_extension("tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(tmp, self.roots_file())
    }
}

/// Ajoute des chemins à la liste sans doublons (un dossier déjà couvert par un autre est ignoré).
pub fn merge_roots(roots: &mut Vec<PathBuf>, added: Vec<PathBuf>) -> bool {
    let mut changed = false;
    for p in added {
        let covered = roots.iter().any(|r| p.starts_with(r));
        if !covered {
            roots.retain(|r| !r.starts_with(&p));
            roots.push(p);
            changed = true;
        }
    }
    changed
}

pub fn is_playlist_file(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("m3u8") || e.eq_ignore_ascii_case("m3u"))
}

pub fn is_audio_file(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        onde_library::scan::AUDIO_EXTENSIONS
            .iter()
            .any(|x| x.eq_ignore_ascii_case(e))
    })
}
