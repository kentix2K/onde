//! Données de l'utilisateur propres à onde (jamais dans ses fichiers de musique) :
//! - `playlists/<id>.m3u8` : une playlist par fichier, au format M3U8 standard (lisible par
//!   les autres lecteurs, réparable à la main) ;
//! - `favorites.m3u8` : les favoris, dans l'ordre d'ajout ;
//! - `plays.tsv` : nombre d'écoutes et date de la dernière écoute de chaque fichier.
//!
//! Lecture au démarrage (comme l'index) ; écritures toujours par le thread `persist`.

use std::path::{Path, PathBuf};

use onde_core::m3u::{self, M3uEntry};
use onde_core::{Favorites, PlayCounts, Playlist, Playlists};

pub struct UserData {
    pub playlists: Playlists,
    pub favorites: Favorites,
    pub plays: PlayCounts,
}

pub fn playlists_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("playlists")
}

pub fn playlist_file(data_dir: &Path, id: u64) -> PathBuf {
    playlists_dir(data_dir).join(format!("{id}.m3u8"))
}

pub fn favorites_file(data_dir: &Path) -> PathBuf {
    data_dir.join("favorites.m3u8")
}

pub fn plays_file(data_dir: &Path) -> PathBuf {
    data_dir.join("plays.tsv")
}

impl UserData {
    pub fn load(data_dir: &Path) -> UserData {
        let mut lists = Vec::new();
        if let Ok(rd) = std::fs::read_dir(playlists_dir(data_dir)) {
            for e in rd.flatten() {
                let path = e.path();
                let Some(id) = path
                    .extension()
                    .filter(|x| x.eq_ignore_ascii_case("m3u8"))
                    .and_then(|_| path.file_stem())
                    .and_then(|s| s.to_str())
                    .and_then(|s| s.parse::<u64>().ok())
                else {
                    continue;
                };
                if let Ok(text) = std::fs::read_to_string(&path) {
                    let m = m3u::parse(&text, path.parent());
                    lists.push(Playlist {
                        id,
                        name: m.name.unwrap_or_else(|| format!("Playlist {id}")),
                        items: m.paths,
                    });
                }
            }
        }
        let favorites = std::fs::read_to_string(favorites_file(data_dir))
            .map(|t| Favorites::from_vec(m3u::parse(&t, Some(data_dir)).paths))
            .unwrap_or_default();
        let plays = std::fs::read_to_string(plays_file(data_dir))
            .map(|t| PlayCounts::from_text(&t))
            .unwrap_or_default();
        UserData {
            playlists: Playlists::from_vec(lists),
            favorites,
            plays,
        }
    }
}

/// Texte M3U8 d'une liste de chemins. `info` donne (durée en s, « Artiste - Titre ») d'un
/// chemin connu de la bibliothèque, pour que les autres lecteurs affichent de vrais noms.
pub fn to_m3u8(
    name: &str,
    items: &[String],
    info: impl Fn(&str) -> Option<(u32, String)>,
) -> String {
    let entries: Vec<M3uEntry> = items
        .iter()
        .map(|p| {
            let i = info(p);
            M3uEntry {
                path: p.clone(),
                duration_secs: i.as_ref().map(|(d, _)| *d),
                label: i.map(|(_, l)| l),
            }
        })
        .collect();
    m3u::write(name, &entries)
}
