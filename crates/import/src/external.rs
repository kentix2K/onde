//! Métadonnées externes pour une liste de dossiers de musique : détecte les données d'autres
//! lecteurs (aujourd'hui eSound) dans ces dossiers et produit ce dont le scan et l'appli ont
//! besoin (métadonnées, doublons à ignorer, playlists).

use std::path::{Path, PathBuf};

use onde_library::{ExternalMeta, Overlay};

use crate::{esound, iphone};

/// Ce que l'appli reçoit des sources externes, en plus des métadonnées du scan.
#[derive(Debug, Default, Clone)]
pub struct External {
    /// Playlists eSound : (nom, chemins).
    pub playlists: Vec<(String, Vec<String>)>,
    /// Doublons ignorés : (chemin ignoré, chemin gardé).
    pub aliases: Vec<(String, String)>,
    /// Musique récupérée d'un iPhone : (chemin, clé du fichier sur le téléphone). `None` pour
    /// un fichier copié à la main sur l'iPhone : il y est déjà, le PC ne le lui propose pas.
    pub phone_keys: Vec<(PathBuf, Option<String>)>,
}

/// Dossiers eSound trouvés dans `root` : `root` lui-même, son dossier `tracks`, ou l'un de
/// ses sous-dossiers directs (cas du téléphone, où l'on copie « eSound Music » dans les
/// documents de l'appli). Renvoie (racine eSound, dossier `tracks` tel que le parcours de
/// `root` le nomme).
fn esound_roots(root: &Path) -> Vec<(PathBuf, PathBuf)> {
    if let Some(es) = esound::find_root(root) {
        let tracks = if es == root {
            root.join("tracks")
        } else {
            root.to_path_buf()
        };
        return vec![(es, tracks)];
    }
    let Ok(rd) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    rd.flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| {
            let dir = root.join(e.file_name());
            esound::find_root(&dir)
                .filter(|es| *es == dir)
                .map(|es| (es, dir.join("tracks")))
        })
        .collect()
}

/// Lit les sources externes des dossiers `roots`. `None` pour l'overlay si aucune source n'a
/// été trouvée ou lue : les morceaux déjà enrichis gardent alors leurs informations.
pub fn collect(roots: &[PathBuf]) -> (Option<Overlay>, External) {
    let mut overlay = Overlay::new();
    let mut ext = External::default();
    let mut found = false;
    for root in roots {
        for (es_root, base) in esound_roots(root) {
            let data = match esound::load(&es_root) {
                Ok(d) => d,
                Err(e) => {
                    eprintln!("onde : base eSound illisible ({}) : {e}", es_root.display());
                    continue;
                }
            };
            found = true;
            for p in data.playlists {
                let paths = p
                    .files
                    .iter()
                    .map(|f| base.join(f).to_string_lossy().into_owned())
                    .collect();
                ext.playlists.push((p.name, paths));
            }
            for (dup, kept) in data.duplicates {
                let (dup, kept) = (base.join(dup), base.join(kept));
                ext.aliases.push((
                    dup.to_string_lossy().into_owned(),
                    kept.to_string_lossy().into_owned(),
                ));
                overlay.hide(dup, kept);
            }
            for t in data.tracks {
                overlay.insert(
                    base.join(&t.file_name),
                    ExternalMeta {
                        title: t.title,
                        artist: t.artist,
                        album: t.album,
                        album_artist: t.album_artist,
                        track_no: t.track_no,
                        year: t.year,
                        cover: t.cover,
                    },
                );
            }
        }
        for dir in iphone::find_dirs(root) {
            let entries = iphone::load(&dir);
            found |= !entries.is_empty();
            for e in entries {
                let path = iphone::full_path(&dir, &e.rel);
                ext.phone_keys
                    .push((path.clone(), (!e.phone_file).then(|| e.key.clone())));
                if e.phone_file {
                    continue; // ses tags suffisent (fichier mis tel quel sur l'iPhone)
                }
                let cover = (!e.cover.is_empty())
                    .then(|| {
                        dir.join(iphone::COVERS_DIR)
                            .join(format!("{}.jpg", e.cover))
                    })
                    .filter(|p| p.is_file());
                overlay.insert(
                    path,
                    ExternalMeta {
                        title: e.title,
                        artist: e.artist,
                        album: e.album,
                        album_artist: e.album_artist,
                        track_no: e.track_no,
                        year: e.year,
                        cover,
                    },
                );
            }
        }
    }
    (found.then_some(overlay), ext)
}
