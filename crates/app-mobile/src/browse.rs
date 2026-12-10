//! Listes de l'onglet Bibliothèque et chiffres de l'Accueil, calculés **hors du thread UI**.
//!
//! Tout ce qui demande de parcourir la bibliothèque entière passe par le thread
//! `onde-browse` : filtrer la liste par le champ de recherche, la trier autrement que par un
//! ordre déjà rangé dans l'index, regrouper par artiste ou par dossier, découper par initiale
//! (index alphabétique A–Z), additionner la taille des fichiers, trouver les albums arrivés
//! le plus récemment. Le thread dort sur son canal (aucun réveil sans demande) et ne traite
//! que la dernière demande de chaque sorte.
//!
//! Rien ici ne lit le disque : tout vient de l'index en mémoire (taille et date de chaque
//! fichier y ont été rangées par le scan).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crossbeam_channel::{Receiver, Sender};
use onde_library::{AlbumId, Library, TrackId, TrackSort, WordFilter, collation_key};

/// Nombre d'albums du carrousel « Ajoutés récemment ».
pub const RECENT_ALBUMS: usize = 8;

/// Ce que montre l'onglet Bibliothèque (contrôle segmenté, mêmes numéros côté interface).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum View {
    #[default]
    Tracks,
    Albums,
    Artists,
    Folders,
}

impl View {
    pub fn from_index(i: i32) -> View {
        match i {
            1 => View::Albums,
            2 => View::Artists,
            3 => View::Folders,
            _ => View::Tracks,
        }
    }

    pub fn index(self) -> usize {
        match self {
            View::Tracks => 0,
            View::Albums => 1,
            View::Artists => 2,
            View::Folders => 3,
        }
    }

    /// Nombre d'ordres de tri proposés pour cette vue (menu du bouton de tri) :
    /// - morceaux : titre, artiste, album, durée, ajout récent ;
    /// - albums : titre, artiste, ajout récent ;
    /// - artistes, dossiers : nom, nombre de titres.
    pub fn sort_count(self) -> u8 {
        match self {
            View::Tracks => 5,
            View::Albums => 3,
            View::Artists | View::Folders => 2,
        }
    }

    /// La liste triée ainsi est-elle alphabétique ? (Sinon l'index A–Z n'a pas de sens.)
    fn alphabetical(self, sort: u8) -> bool {
        match self {
            View::Tracks => sort <= 2,
            View::Albums => sort <= 1,
            View::Artists | View::Folders => sort == 0,
        }
    }
}

/// Une liste demandée : vue, ordre de tri (numéro dans le menu de la vue), texte du filtre.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ListQuery {
    pub view: View,
    pub sort: u8,
    pub filter: String,
}

/// Un artiste ou un dossier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    /// Numéro de l'artiste (position dans `Library::artists`) ou du dossier (`FolderId`).
    pub id: u32,
    /// Nom affiché d'un dossier, relatif au dossier de musique (les artistes lisent le leur
    /// dans l'index).
    pub label: String,
    pub tracks: u32,
    pub albums: u32,
    /// Album dont la pochette illustre la ligne.
    pub cover: AlbumId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Items {
    Tracks(Vec<TrackId>),
    Albums(Vec<AlbumId>),
    Groups(Vec<Group>),
}

impl Items {
    pub fn len(&self) -> usize {
        match self {
            Items::Tracks(v) => v.len(),
            Items::Albums(v) => v.len(),
            Items::Groups(v) => v.len(),
        }
    }
}

/// Résultat d'une demande de liste.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    pub query: ListQuery,
    pub items: Items,
    /// Pour chaque lettre de A à Z, position du premier élément dont l'initiale est cette
    /// lettre ou une lettre suivante. `None` : la liste n'est pas alphabétique.
    pub letters: Option<[u32; 26]>,
}

/// Chiffres de la bibliothèque.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Stats {
    /// Taille totale des fichiers de musique (octets).
    pub bytes: u64,
    /// Nombre de dossiers qui contiennent au moins un morceau.
    pub folders: usize,
    /// Albums arrivés le plus récemment sur l'appareil, du plus récent au plus ancien.
    pub recent_albums: Vec<AlbumId>,
}

pub enum Msg {
    Stats(Arc<Library>),
    List {
        generation: u64,
        lib: Arc<Library>,
        query: ListQuery,
    },
}

pub enum Out {
    Stats(Arc<Library>, Stats),
    List(u64, Arc<Library>, Listing),
}

/// Dossiers de l'appli, pour nommer les dossiers et dater l'arrivée des fichiers.
#[derive(Debug, Clone)]
pub struct Places {
    /// Musique copiée à la main (visible dans l'app Fichiers).
    pub music_dir: PathBuf,
    /// Musique reçue du PC par la synchronisation.
    pub sync_dir: PathBuf,
}

/// Démarre le thread. Chaque résultat est passé à `deliver`.
pub fn spawn(places: Places, deliver: impl Fn(Out) + Send + 'static) -> Sender<Msg> {
    let (tx, rx): (Sender<Msg>, Receiver<Msg>) = crossbeam_channel::unbounded();
    let _ = std::thread::Builder::new()
        .name("onde-browse".into())
        .spawn(move || {
            while let Ok(first) = rx.recv() {
                // Seule la dernière demande de chaque sorte compte (frappe rapide dans le
                // champ de filtre, index remplacé pendant un calcul).
                let (mut stats, mut list) = (None, None);
                let mut sort_in = |m: Msg| match m {
                    Msg::Stats(lib) => stats = Some(lib),
                    Msg::List {
                        generation,
                        lib,
                        query,
                    } => list = Some((generation, lib, query)),
                };
                sort_in(first);
                while let Ok(next) = rx.try_recv() {
                    sort_in(next);
                }
                if let Some(lib) = stats {
                    let s = compute_stats(&lib, &places);
                    deliver(Out::Stats(lib, s));
                }
                if let Some((generation, lib, query)) = list {
                    let l = listing(&lib, &places, query);
                    deliver(Out::List(generation, lib, l));
                }
            }
        });
    tx
}

// ------------------------------------------------------------------ dates d'arrivée

/// Date d'arrivée d'un fichier sur l'appareil (secondes Unix).
///
/// - Fichier reçu par la synchronisation : sa date de modification, c'est-à-dire le moment
///   où onde l'a écrit sur le téléphone (la synchro ne recopie pas la date du PC). Elle
///   survit à une reconstruction de l'index, contrairement à la date d'ajout.
/// - Fichier copié à la main : sa date d'ajout à la bibliothèque (sa date de modification
///   est celle du fichier d'origine, souvent ancienne).
struct Arrival<'a> {
    lib: &'a Library,
    sync_dir: &'a Path,
    /// Le dossier est-il dans la musique synchronisée ? (Un test de chemin par dossier.)
    synced: HashMap<u32, bool>,
}

impl<'a> Arrival<'a> {
    fn new(lib: &'a Library, places: &'a Places) -> Self {
        Arrival {
            lib,
            sync_dir: &places.sync_dir,
            synced: HashMap::new(),
        }
    }

    fn of(&mut self, id: TrackId) -> u64 {
        let Some(t) = self.lib.track(id) else {
            return 0;
        };
        let (lib, sync_dir) = (self.lib, self.sync_dir);
        let synced = *self
            .synced
            .entry(t.folder)
            .or_insert_with(|| Path::new(lib.folder_path(t.folder)).starts_with(sync_dir));
        if synced {
            u64::try_from(t.mtime_ns / 1_000_000_000).unwrap_or(0)
        } else {
            u64::from(t.added_at)
        }
    }

    /// Date d'arrivée de chaque album : celle de son morceau le plus récent.
    fn by_album(&mut self) -> Vec<u64> {
        let mut out = vec![0u64; self.lib.album_count()];
        for id in 0..self.lib.track_count() as TrackId {
            let when = self.of(id);
            if let Some(slot) = self
                .lib
                .track(id)
                .and_then(|t| out.get_mut(t.album as usize))
            {
                *slot = (*slot).max(when);
            }
        }
        out
    }
}

fn compute_stats(lib: &Library, places: &Places) -> Stats {
    let bytes = lib.tracks().iter().map(|t| t.size).sum();
    let mut folders: Vec<u32> = lib.tracks().iter().map(|t| t.folder).collect();
    folders.sort_unstable();
    folders.dedup();
    let arrival = Arrival::new(lib, places).by_album();
    // Plus récents d'abord ; à égalité, l'ordre alphabétique des albums (tri stable).
    let mut recent: Vec<AlbumId> = lib.albums_by_title().to_vec();
    recent.sort_by_key(|&a| std::cmp::Reverse(arrival.get(a as usize).copied().unwrap_or(0)));
    recent.truncate(RECENT_ALBUMS);
    Stats {
        bytes,
        folders: folders.len(),
        recent_albums: recent,
    }
}

// ------------------------------------------------------------------ index alphabétique

/// Pour chaque lettre de A à Z, la position du premier élément d'une liste **déjà triée**
/// dont l'initiale est cette lettre ou une lettre suivante (une lettre sans élément mène donc
/// à la section d'après). `initials` : initiale de chaque élément, telle que la donne la clé
/// de tri (minuscule, sans accent). Les éléments qui commencent par un chiffre ou un signe
/// sont avant « A » ; s'il ne reste rien après une lettre, elle mène au dernier élément.
pub fn letter_rows(initials: impl Iterator<Item = char>) -> [u32; 26] {
    let mut rows = [0u32; 26];
    let mut next = 0usize;
    let mut count = 0u32;
    for (row, c) in initials.enumerate() {
        count = row as u32 + 1;
        let upto = match c {
            'a'..='z' => (c as u8 - b'a') as usize + 1,
            c if c > 'z' => 26,
            _ => 0,
        };
        while next < upto {
            rows[next] = row as u32;
            next += 1;
        }
    }
    for r in &mut rows[next..] {
        *r = count.saturating_sub(1);
    }
    rows
}

fn initial(text: &str, strip_article: bool) -> char {
    collation_key(text, strip_article)
        .chars()
        .next()
        .unwrap_or('\u{10FFFF}')
}

// ------------------------------------------------------------------ listes

fn listing(lib: &Library, places: &Places, query: ListQuery) -> Listing {
    let sort = query.sort.min(query.view.sort_count() - 1);
    let mut filter = WordFilter::new(&query.filter);
    let alphabetical = query.view.alphabetical(sort);
    let (items, letters) = match query.view {
        View::Tracks => {
            let ids = tracks(lib, places, sort, &mut filter);
            let letters = alphabetical.then(|| {
                letter_rows(ids.iter().filter_map(|&id| {
                    let t = lib.track(id)?;
                    Some(match sort {
                        0 => initial(lib.str(t.title), false),
                        1 => initial(lib.str(t.artist), true),
                        _ => initial(lib.album(t.album).map_or("", |a| lib.str(a.title)), false),
                    })
                }))
            });
            (Items::Tracks(ids), letters)
        }
        View::Albums => {
            let ids = albums(lib, places, sort, &mut filter);
            let letters = alphabetical.then(|| {
                letter_rows(ids.iter().filter_map(|&a| {
                    let rec = lib.album(a)?;
                    Some(if sort == 0 {
                        initial(lib.str(rec.title), false)
                    } else {
                        initial(lib.str(rec.artist), true)
                    })
                }))
            });
            (Items::Albums(ids), letters)
        }
        View::Artists => {
            let groups = artists(lib, sort, &mut filter);
            let letters = alphabetical.then(|| {
                letter_rows(groups.iter().map(|g| {
                    let name = lib.artists().get(g.id as usize).map_or(0, |a| a.name);
                    initial(lib.str(name), true)
                }))
            });
            (Items::Groups(groups), letters)
        }
        View::Folders => {
            let groups = folders(lib, places, sort, &mut filter);
            let letters =
                alphabetical.then(|| letter_rows(groups.iter().map(|g| initial(&g.label, false))));
            (Items::Groups(groups), letters)
        }
    };
    Listing {
        query: ListQuery { sort, ..query },
        items,
        letters,
    }
}

fn tracks(lib: &Library, places: &Places, sort: u8, filter: &mut WordFilter) -> Vec<TrackId> {
    let base = lib.sorted(match sort {
        0 => TrackSort::Title,
        1 => TrackSort::Artist,
        2 => TrackSort::Album,
        3 => TrackSort::Duration,
        _ => TrackSort::Added,
    });
    let mut ids: Vec<TrackId> = if filter.is_empty() {
        base.to_vec()
    } else {
        base.iter()
            .copied()
            .filter(|&id| {
                lib.track(id).is_some_and(|t| {
                    let album = lib.album(t.album).map_or("", |a| lib.str(a.title));
                    filter.matches(&[lib.str(t.title), lib.str(t.artist), album])
                })
            })
            .collect()
    };
    if sort == 4 {
        // Arrivée sur l'appareil, du plus récent au plus ancien. Le tri est stable : à date
        // égale, l'ordre de l'index (albums groupés, dans l'ordre des pistes) est gardé.
        let mut arrival = Arrival::new(lib, places);
        ids.sort_by_cached_key(|&id| std::cmp::Reverse(arrival.of(id)));
    }
    ids
}

fn albums(lib: &Library, places: &Places, sort: u8, filter: &mut WordFilter) -> Vec<AlbumId> {
    let mut ids: Vec<AlbumId> = lib
        .albums_by_title()
        .iter()
        .copied()
        .filter(|&a| {
            lib.album(a)
                .is_some_and(|rec| filter.matches(&[lib.str(rec.title), lib.str(rec.artist)]))
        })
        .collect();
    match sort {
        1 => ids.sort_by_cached_key(|&a| {
            collation_key(lib.album(a).map_or("", |rec| lib.str(rec.artist)), true)
        }),
        2 => {
            let arrival = Arrival::new(lib, places).by_album();
            ids.sort_by_key(|&a| std::cmp::Reverse(arrival.get(a as usize).copied().unwrap_or(0)));
        }
        _ => {}
    }
    ids
}

/// Pochette de chaque artiste : l'album de son premier morceau dans l'ordre de l'index
/// (`u32::MAX` si l'artiste n'a aucun morceau). Un passage sur la bibliothèque.
fn artist_covers(lib: &Library) -> Vec<AlbumId> {
    let by_name: HashMap<u32, u32> = lib
        .artists()
        .iter()
        .enumerate()
        .map(|(i, a)| (a.name, i as u32))
        .collect();
    let mut cover = vec![u32::MAX; lib.artist_count()];
    for &id in lib.sorted(TrackSort::Artist) {
        if let Some(t) = lib.track(id)
            && let Some(slot) = by_name
                .get(&t.artist)
                .and_then(|&a| cover.get_mut(a as usize))
            && *slot == u32::MAX
        {
            *slot = t.album;
        }
    }
    cover
}

/// Lignes d'artistes (nombre de titres et d'albums, pochette) pour les numéros donnés, dans
/// le même ordre. Sert aussi aux résultats de l'onglet Recherche.
pub fn artist_groups(lib: &Library, artists: &[u32]) -> Vec<Group> {
    if artists.is_empty() {
        return Vec::new();
    }
    let cover = artist_covers(lib);
    artists
        .iter()
        .filter_map(|&a| {
            let rec = lib.artists().get(a as usize)?;
            Some(Group {
                id: a,
                label: String::new(),
                tracks: rec.track_count,
                albums: rec.album_count,
                cover: cover.get(a as usize).copied().unwrap_or(u32::MAX),
            })
        })
        .collect()
}

fn artists(lib: &Library, sort: u8, filter: &mut WordFilter) -> Vec<Group> {
    let kept: Vec<u32> = lib
        .artists_by_name()
        .iter()
        .copied()
        .filter(|&a| {
            lib.artists()
                .get(a as usize)
                .is_some_and(|rec| filter.matches(&[lib.str(rec.name)]))
        })
        .collect();
    let mut groups = artist_groups(lib, &kept);
    if sort == 1 {
        groups.sort_by_key(|g| std::cmp::Reverse(g.tracks));
    }
    groups
}

/// Nom d'un dossier, relatif au dossier de musique : « Artiste / Album ». La racine de la
/// musique synchronisée et celle des fichiers copiés à la main portent un nom parlant.
pub fn folder_label(path: &str, places: &Places) -> String {
    let p = Path::new(path);
    let relative = |root: &Path, name: &str| {
        p.strip_prefix(root).ok().map(|rest| {
            let rest: Vec<String> = rest
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            if rest.is_empty() {
                name.to_string()
            } else {
                rest.join(" / ")
            }
        })
    };
    relative(&places.sync_dir, "Musique synchronisée")
        .or_else(|| relative(&places.music_dir, "Dossier onde"))
        .unwrap_or_else(|| {
            p.file_name()
                .map_or_else(|| path.to_string(), |n| n.to_string_lossy().into_owned())
        })
}

fn folders(lib: &Library, places: &Places, sort: u8, filter: &mut WordFilter) -> Vec<Group> {
    // (nombre de morceaux, album du premier morceau) de chaque dossier, dans l'ordre des albums.
    let mut found: HashMap<u32, (u32, AlbumId)> = HashMap::new();
    for &id in lib.sorted(TrackSort::Album) {
        if let Some(t) = lib.track(id) {
            found.entry(t.folder).or_insert((0, t.album)).0 += 1;
        }
    }
    let mut groups: Vec<Group> = found
        .into_iter()
        .filter_map(|(folder, (tracks, cover))| {
            let label = folder_label(lib.folder_path(folder), places);
            filter.matches(&[&label]).then_some(Group {
                id: folder,
                label,
                tracks,
                albums: 0,
                cover,
            })
        })
        .collect();
    groups.sort_by_cached_key(|g| (collation_key(&g.label, false), g.id));
    if sort == 1 {
        groups.sort_by_key(|g| std::cmp::Reverse(g.tracks));
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    fn places() -> Places {
        Places {
            music_dir: PathBuf::from("/data/Documents"),
            sync_dir: PathBuf::from("/data/onde/music"),
        }
    }

    #[test]
    fn letters_point_to_the_first_row_at_or_after() {
        // « 1 », « abc », « bcd », « bz », « é » (plié en « e »), « zoo », « 서울 ».
        let rows = letter_rows(['1', 'a', 'b', 'b', 'e', 'z', '서'].into_iter());
        assert_eq!(rows[0], 1, "A");
        assert_eq!(rows[1], 2, "B");
        // C et D n'ont rien : ils mènent à la section suivante (E).
        assert_eq!(rows[2], 4, "C");
        assert_eq!(rows[3], 4, "D");
        assert_eq!(rows[4], 4, "E");
        assert_eq!(rows[5], 5, "F mène à Z");
        assert_eq!(rows[25], 5, "Z");
    }

    #[test]
    fn letters_after_the_last_section_point_to_the_end() {
        let rows = letter_rows(['a', 'a', 'c'].into_iter());
        assert_eq!(rows[0], 0);
        assert_eq!(rows[1], 2, "B mène à C");
        assert_eq!(rows[2], 2);
        assert_eq!(rows[3], 2, "D : plus rien après, dernier élément");
        assert_eq!(rows[25], 2);
        assert_eq!(letter_rows(std::iter::empty()), [0; 26]);
    }

    #[test]
    fn folder_labels_are_relative_to_the_music_folders() {
        let p = places();
        assert_eq!(folder_label("/data/onde/music", &p), "Musique synchronisée");
        assert_eq!(folder_label("/data/Documents", &p), "Dossier onde");
        assert_eq!(
            folder_label("/data/Documents/Amber/1960 - Nuit", &p),
            "Amber / 1960 - Nuit"
        );
        assert_eq!(folder_label("/ailleurs/Rock", &p), "Rock");
    }

    #[test]
    fn track_lists_follow_the_sort_and_the_filter() {
        let lib = onde_library::index::synthetic(300);
        let p = places();
        let q = |sort, filter: &str| ListQuery {
            view: View::Tracks,
            sort,
            filter: filter.into(),
        };
        // Sans filtre : l'ordre précalculé de l'index, et un index alphabétique.
        let l = listing(&lib, &p, q(0, ""));
        assert_eq!(
            l.items,
            Items::Tracks(lib.sorted(TrackSort::Title).to_vec())
        );
        let letters = l.letters.unwrap_or([u32::MAX; 26]);
        assert!(
            letters.windows(2).all(|w| w[0] <= w[1]),
            "lettres croissantes"
        );
        // Par durée : pas d'index alphabétique.
        assert!(listing(&lib, &p, q(3, "")).letters.is_none());
        // Le filtre garde l'ordre de la liste et ne garde que ce qui correspond.
        let title = lib.str(lib.tracks()[0].title).to_string();
        let Items::Tracks(found) = listing(&lib, &p, q(1, &title)).items else {
            panic!("liste de morceaux attendue");
        };
        assert!(found.contains(&0));
        let order: Vec<TrackId> = lib
            .sorted(TrackSort::Artist)
            .iter()
            .copied()
            .filter(|id| found.contains(id))
            .collect();
        assert_eq!(found, order);
        // Un ordre de tri hors limites est ramené au dernier de la vue.
        assert_eq!(listing(&lib, &p, q(99, "")).query.sort, 4);
    }

    #[test]
    fn groups_count_their_tracks() {
        let lib = onde_library::index::synthetic(300);
        let p = places();
        let q = |view, sort| ListQuery {
            view,
            sort,
            filter: String::new(),
        };
        let Items::Groups(artists) = listing(&lib, &p, q(View::Artists, 0)).items else {
            panic!("artistes attendus");
        };
        assert_eq!(artists.len(), lib.artist_count());
        assert_eq!(artists.iter().map(|g| g.tracks).sum::<u32>(), 300);
        assert!(
            artists
                .iter()
                .all(|g| (g.cover as usize) < lib.album_count())
        );
        let Items::Groups(by_count) = listing(&lib, &p, q(View::Artists, 1)).items else {
            panic!("artistes attendus");
        };
        assert!(by_count.windows(2).all(|w| w[0].tracks >= w[1].tracks));
        let Items::Groups(folders) = listing(&lib, &p, q(View::Folders, 0)).items else {
            panic!("dossiers attendus");
        };
        assert_eq!(folders.iter().map(|g| g.tracks).sum::<u32>(), 300);
        let stats = compute_stats(&lib, &p);
        assert_eq!(stats.folders, folders.len());
        assert_eq!(
            stats.bytes,
            lib.tracks().iter().map(|t| t.size).sum::<u64>()
        );
        assert!(stats.recent_albums.len() <= RECENT_ALBUMS);
        let Items::Albums(albums) = listing(&lib, &p, q(View::Albums, 1)).items else {
            panic!("albums attendus");
        };
        assert_eq!(albums.len(), lib.album_count());
    }
}
