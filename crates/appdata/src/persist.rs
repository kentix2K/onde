//! Écritures de fichiers de l'appli (réglages, playlists...) **hors du thread UI** : un thread
//! d'écriture reçoit `(chemin, contenu)` et écrit de façon atomique (fichier temporaire puis
//! `rename`), donc un fichier n'est jamais à moitié écrit, même en cas de coupure.
//!
//! Si plusieurs écritures du même fichier s'accumulent (curseur qu'on fait glisser), seule la
//! dernière est faite. [`flush`] attend que tout soit écrit (à la fermeture de l'appli).

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use crossbeam_channel::Sender;

enum Job {
    /// `None` = supprimer le fichier.
    Write(PathBuf, Option<Vec<u8>>),
    /// Répond quand tout ce qui précède est écrit.
    Flush(Sender<()>),
}

static WRITER: OnceLock<Sender<Job>> = OnceLock::new();
static THREAD_INIT: OnceLock<fn()> = OnceLock::new();

/// Fonction appelée au démarrage du thread d'écriture (ex. : baisser sa priorité). À
/// appeler avant la première écriture.
pub fn set_thread_init(f: fn()) {
    let _ = THREAD_INIT.set(f);
}

fn apply(path: &Path, data: Option<Vec<u8>>) {
    let r = match data {
        Some(d) => write_atomic(path, &d),
        None => match std::fs::remove_file(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            r => r,
        },
    };
    if let Err(e) = r {
        eprintln!("onde : écriture de {} impossible : {e}", path.display());
    }
}

fn writer() -> &'static Sender<Job> {
    WRITER.get_or_init(|| {
        let (tx, rx) = crossbeam_channel::unbounded::<Job>();
        let _ = std::thread::Builder::new()
            .name("onde-persist".into())
            .spawn(move || {
                if let Some(init) = THREAD_INIT.get() {
                    init();
                }
                while let Ok(first) = rx.recv() {
                    // On regroupe ce qui est déjà en attente : dernière version de chaque fichier.
                    let mut batch = vec![first];
                    batch.extend(rx.try_iter());
                    let mut writes: Vec<(PathBuf, Option<Vec<u8>>)> = Vec::new();
                    let mut acks = Vec::new();
                    for job in batch {
                        match job {
                            Job::Write(p, d) => {
                                writes.retain(|(q, _)| *q != p);
                                writes.push((p, d));
                            }
                            Job::Flush(ack) => acks.push(ack),
                        }
                    }
                    for (p, d) in writes {
                        apply(&p, d);
                    }
                    for ack in acks {
                        let _ = ack.send(());
                    }
                }
            });
        tx
    })
}

/// Écrit `data` dans `path` en arrière-plan.
pub fn save(path: PathBuf, data: Vec<u8>) {
    let _ = writer().send(Job::Write(path, Some(data)));
}

/// Supprime en arrière-plan un fichier **d'onde** (jamais un fichier de l'utilisateur).
pub fn remove(path: PathBuf) {
    let _ = writer().send(Job::Write(path, None));
}

/// Attend (au plus 2 s) que les écritures en attente soient faites.
pub fn flush() {
    let Some(w) = WRITER.get() else { return };
    let (tx, rx) = crossbeam_channel::bounded(1);
    if w.send(Job::Flush(tx)).is_ok() {
        let _ = rx.recv_timeout(Duration::from_secs(2));
    }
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
