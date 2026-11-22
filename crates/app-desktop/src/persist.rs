//! Écritures de fichiers de l'appli (réglages, playlists...) **hors du thread UI** : un thread
//! d'écriture reçoit `(chemin, contenu)` et écrit de façon atomique (fichier temporaire puis
//! `rename`), donc un fichier n'est jamais à moitié écrit, même en cas de coupure.
//!
//! Si plusieurs écritures du même fichier s'accumulent (curseur qu'on fait glisser), seule la
//! dernière est faite.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crossbeam_channel::Sender;

static WRITER: OnceLock<Sender<(PathBuf, Vec<u8>)>> = OnceLock::new();

fn writer() -> &'static Sender<(PathBuf, Vec<u8>)> {
    WRITER.get_or_init(|| {
        let (tx, rx) = crossbeam_channel::unbounded::<(PathBuf, Vec<u8>)>();
        let _ = std::thread::Builder::new()
            .name("onde-persist".into())
            .spawn(move || {
                crate::platform::lower_current_thread_priority();
                while let Ok(first) = rx.recv() {
                    // On regroupe ce qui est déjà en attente : dernière version de chaque fichier.
                    let mut batch = vec![first];
                    batch.extend(rx.try_iter());
                    let mut seen = std::collections::HashSet::new();
                    for (path, data) in batch.into_iter().rev() {
                        if seen.insert(path.clone())
                            && let Err(e) = write_atomic(&path, &data)
                        {
                            eprintln!("onde : écriture de {} impossible : {e}", path.display());
                        }
                    }
                }
            });
        tx
    })
}

/// Écrit `data` dans `path` en arrière-plan.
pub fn save(path: PathBuf, data: Vec<u8>) {
    let _ = writer().send((path, data));
}

/// Écriture atomique (synchrone) : à utiliser hors du thread UI ou au démarrage.
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path)
}
