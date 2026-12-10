//! L'index en mémoire : morceaux, albums, artistes, dossiers, et tris précalculés.
//!
//! Les tris sont des `Vec<u32>` de numéros (pas des copies des morceaux) et sont **sauvegardés**
//! avec l'index : au démarrage, il n'y a rien à trier.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::model::{
    AlbumId, AlbumRec, ArtistRec, FolderId, Format, NONE, TrackId, TrackRec, flags,
};
use crate::pool::{EMPTY, Interner, StrId, StringPool};

/// Ordres de tri disponibles pour la vue « Morceaux ».
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackSort {
    Title,
    Artist,
    Album,
    Duration,
    Added,
}

#[derive(Debug, Clone, Default, PartialEq, rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
pub struct Sorts {
    pub by_title: Vec<TrackId>,
    pub by_artist: Vec<TrackId>,
    pub by_album: Vec<TrackId>,
    pub by_duration: Vec<TrackId>,
    pub by_added: Vec<TrackId>,
    pub albums_by_title: Vec<AlbumId>,
    pub albums_by_added: Vec<AlbumId>,
    pub artists_by_name: Vec<u32>,
    /// Morceaux de chaque album, dans l'ordre disque/piste : `album_tracks[album_offsets[a]..]`.
    pub album_offsets: Vec<u32>,
    pub album_tracks: Vec<TrackId>,
}

/// La bibliothèque complète, telle qu'elle est sauvegardée et chargée.
#[derive(Debug, Clone, Default, PartialEq, rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
pub struct Library {
    pub(crate) pool: StringPool,
    pub(crate) roots: Vec<StrId>,
    /// Chemin complet de chaque dossier.
    pub(crate) folders: Vec<StrId>,
    pub(crate) tracks: Vec<TrackRec>,
    pub(crate) albums: Vec<AlbumRec>,
    pub(crate) artists: Vec<ArtistRec>,
    pub(crate) sorts: Sorts,
}

impl Library {
    pub fn str(&self, id: StrId) -> &str {
        self.pool.get(id)
    }
    pub fn track_count(&self) -> usize {
        self.tracks.len()
    }
    pub fn album_count(&self) -> usize {
        self.albums.len()
    }
    pub fn artist_count(&self) -> usize {
        self.artists.len()
    }
    pub fn tracks(&self) -> &[TrackRec] {
        &self.tracks
    }
    pub fn track(&self, id: TrackId) -> Option<&TrackRec> {
        self.tracks.get(id as usize)
    }
    pub fn albums(&self) -> &[AlbumRec] {
        &self.albums
    }
    pub fn album(&self, id: AlbumId) -> Option<&AlbumRec> {
        self.albums.get(id as usize)
    }
    pub fn artists(&self) -> &[ArtistRec] {
        &self.artists
    }
    pub fn roots(&self) -> impl Iterator<Item = &str> {
        self.roots.iter().map(|&r| self.pool.get(r))
    }
    pub fn folder_path(&self, f: FolderId) -> &str {
        self.folders
            .get(f as usize)
            .map_or("", |&s| self.pool.get(s))
    }

    /// Chemin complet du fichier d'un morceau.
    pub fn path(&self, id: TrackId) -> Option<PathBuf> {
        let t = self.track(id)?;
        Some(Path::new(self.folder_path(t.folder)).join(self.pool.get(t.file_name)))
    }

    pub fn sorted(&self, sort: TrackSort) -> &[TrackId] {
        match sort {
            TrackSort::Title => &self.sorts.by_title,
            TrackSort::Artist => &self.sorts.by_artist,
            TrackSort::Album => &self.sorts.by_album,
            TrackSort::Duration => &self.sorts.by_duration,
            TrackSort::Added => &self.sorts.by_added,
        }
    }
    pub fn albums_by_title(&self) -> &[AlbumId] {
        &self.sorts.albums_by_title
    }
    pub fn albums_by_added(&self) -> &[AlbumId] {
        &self.sorts.albums_by_added
    }
    pub fn artists_by_name(&self) -> &[u32] {
        &self.sorts.artists_by_name
    }
    /// Morceaux d'un album, dans l'ordre disque puis piste.
    pub fn album_tracks(&self, a: AlbumId) -> &[TrackId] {
        let o = &self.sorts.album_offsets;
        let (Some(&s), Some(&e)) = (o.get(a as usize), o.get(a as usize + 1)) else {
            return &[];
        };
        self.sorts
            .album_tracks
            .get(s as usize..e as usize)
            .unwrap_or(&[])
    }

    /// Mémoire occupée par l'index (octets de données, hors en-têtes des `Vec`).
    pub fn heap_bytes(&self) -> usize {
        let s = &self.sorts;
        self.pool.heap_bytes()
            + (self.roots.capacity() + self.folders.capacity()) * 4
            + self.tracks.capacity() * std::mem::size_of::<TrackRec>()
            + self.albums.capacity() * std::mem::size_of::<AlbumRec>()
            + self.artists.capacity() * std::mem::size_of::<ArtistRec>()
            + 4 * (s.by_title.capacity()
                + s.by_artist.capacity()
                + s.by_album.capacity()
                + s.by_duration.capacity()
                + s.by_added.capacity()
                + s.albums_by_title.capacity()
                + s.albums_by_added.capacity()
                + s.artists_by_name.capacity()
                + s.album_offsets.capacity()
                + s.album_tracks.capacity())
    }
}

/// Métadonnées d'un morceau telles que lues dans les tags (chaînes possédées).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrackMeta {
    pub title: String,
    pub artist: String,
    pub album_artist: String,
    pub album: String,
    pub genre: String,
    pub track_no: u16,
    pub disc_no: u16,
    pub year: u16,
    pub duration_ms: u32,
    pub format: Option<Format>,
    pub flags: u8,
}

/// Un morceau à insérer dans l'index.
pub struct TrackInput<'a> {
    pub folder: &'a str,
    pub file_name: &'a str,
    pub size: u64,
    pub mtime_ns: i64,
    pub added_at: u32,
    pub meta: TrackMetaRef<'a>,
    /// Pochette externe (dossier, nom du fichier image), utilisée si l'album n'en a pas d'autre.
    pub cover: Option<(&'a str, &'a str)>,
}

/// Vue empruntée sur des métadonnées : depuis des tags fraîchement lus ([`TrackMeta`]) ou
/// depuis l'ancien index (rescan d'un fichier inchangé), sans copie.
#[derive(Clone, Copy)]
pub struct TrackMetaRef<'a> {
    pub title: &'a str,
    pub artist: &'a str,
    pub album_artist: &'a str,
    pub album: &'a str,
    pub genre: &'a str,
    pub track_no: u16,
    pub disc_no: u16,
    pub year: u16,
    pub duration_ms: u32,
    pub format: Format,
    pub flags: u8,
}

impl TrackMeta {
    pub fn as_ref(&self) -> TrackMetaRef<'_> {
        TrackMetaRef {
            title: &self.title,
            artist: &self.artist,
            album_artist: &self.album_artist,
            album: &self.album,
            genre: &self.genre,
            track_no: self.track_no,
            disc_no: self.disc_no,
            year: self.year,
            duration_ms: self.duration_ms,
            format: self.format.unwrap_or(Format::Other),
            flags: self.flags,
        }
    }
}

impl Library {
    /// Métadonnées d'un morceau existant, empruntées (pour le réinsérer lors d'un rescan).
    pub fn meta_ref(&self, id: TrackId) -> Option<TrackMetaRef<'_>> {
        let t = self.track(id)?;
        let album = self.album(t.album).map_or(EMPTY, |a| a.title);
        Some(TrackMetaRef {
            title: self.str(t.title),
            artist: self.str(t.artist),
            album_artist: self.str(t.album_artist),
            album: self.str(album),
            genre: self.str(t.genre),
            track_no: t.track_no,
            disc_no: t.disc_no,
            year: t.year,
            duration_ms: t.duration_ms,
            format: t.format,
            flags: t.flags,
        })
    }
}

/// Construit une [`Library`] : interne les chaînes, regroupe albums et artistes, trie.
pub struct LibraryBuilder {
    strings: Interner,
    roots: Vec<StrId>,
    folders: Vec<StrId>,
    folder_index: HashMap<StrId, FolderId>,
    /// Pochette de chaque dossier : (dossier qui contient l'image, nom du fichier image).
    folder_covers: HashMap<FolderId, (FolderId, StrId)>,
    tracks: Vec<TrackRec>,
    /// Titre d'album de chaque morceau (l'AlbumId n'est connu qu'à la fin).
    album_titles: Vec<StrId>,
    /// Pochettes externes de certains morceaux : (dossier de l'image, nom de l'image).
    external_covers: HashMap<TrackId, (FolderId, StrId)>,
}

impl Default for LibraryBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl LibraryBuilder {
    pub fn new() -> Self {
        LibraryBuilder {
            strings: Interner::new(),
            roots: Vec::new(),
            folders: Vec::new(),
            folder_index: HashMap::new(),
            folder_covers: HashMap::new(),
            tracks: Vec::new(),
            album_titles: Vec::new(),
            external_covers: HashMap::new(),
        }
    }

    pub fn with_capacity(tracks: usize) -> Self {
        let mut b = Self::new();
        b.tracks.reserve_exact(tracks);
        b.album_titles.reserve_exact(tracks);
        b
    }

    pub fn add_root(&mut self, root: &str) {
        let id = self.strings.intern(root);
        if !self.roots.contains(&id) {
            self.roots.push(id);
        }
    }

    pub fn folder(&mut self, path: &str) -> FolderId {
        let s = self.strings.intern(path);
        if let Some(&f) = self.folder_index.get(&s) {
            return f;
        }
        let f = self.folders.len() as FolderId;
        self.folders.push(s);
        self.folder_index.insert(s, f);
        f
    }

    /// Signale une image de pochette dans un dossier (la première trouvée est gardée).
    pub fn folder_cover(&mut self, folder: &str, file_name: &str) {
        let f = self.folder(folder);
        let name = self.strings.intern(file_name);
        self.folder_covers.entry(f).or_insert((f, name));
    }

    pub fn add_track(&mut self, t: &TrackInput<'_>) -> TrackId {
        let folder = self.folder(t.folder);
        let m = &t.meta;
        let rec = TrackRec {
            folder,
            file_name: self.strings.intern(t.file_name),
            title: self.strings.intern(m.title),
            artist: self.strings.intern(m.artist),
            album_artist: self.strings.intern(m.album_artist),
            album: NONE,
            genre: self.strings.intern(m.genre),
            duration_ms: m.duration_ms,
            size: t.size,
            mtime_ns: t.mtime_ns,
            added_at: t.added_at,
            track_no: m.track_no,
            disc_no: m.disc_no,
            year: m.year,
            format: m.format,
            flags: m.flags,
        };
        self.album_titles.push(self.strings.intern(m.album));
        self.tracks.push(rec);
        let id = (self.tracks.len() - 1) as TrackId;
        if let Some((dir, file)) = t.cover {
            let f = self.folder(dir);
            let name = self.strings.intern(file);
            self.external_covers.insert(id, (f, name));
        }
        id
    }

    pub fn finish(self) -> Library {
        let LibraryBuilder {
            strings,
            roots,
            folders,
            mut folder_covers,
            mut tracks,
            album_titles,
            external_covers,
            ..
        } = self;
        let pool = strings.finish();
        inherit_disc_folder_covers(&pool, &folders, &mut folder_covers);

        // --- Albums : (artiste de l'album, titre) ; sans titre d'album → regroupés par dossier.
        let mut album_of: HashMap<(StrId, StrId, FolderId), AlbumId> = HashMap::new();
        let mut albums: Vec<AlbumRec> = Vec::new();
        for (i, t) in tracks.iter_mut().enumerate() {
            let title = album_titles[i];
            let artist = if t.album_artist != EMPTY {
                t.album_artist
            } else {
                t.artist
            };
            let key = if title == EMPTY && t.flags & flags::EXTERNAL_META != 0 {
                // Sans album mais avec un artiste connu (source externe) : un groupe par
                // artiste, plutôt qu'un seul album géant pour tout le dossier.
                (artist, EMPTY, NONE)
            } else if title == EMPTY {
                (EMPTY, EMPTY, t.folder)
            } else {
                (artist, title, NONE)
            };
            let id = *album_of.entry(key).or_insert_with(|| {
                albums.push(AlbumRec {
                    title,
                    artist,
                    year: t.year,
                    track_count: 0,
                    duration_ms: 0,
                    cover_track: NONE,
                    cover_folder: NONE,
                    cover_file: EMPTY,
                    added_at: 0,
                });
                (albums.len() - 1) as AlbumId
            });
            t.album = id;
            let a = &mut albums[id as usize];
            a.track_count += 1;
            a.duration_ms += u64::from(t.duration_ms);
            a.added_at = a.added_at.max(t.added_at);
            if a.year == 0 {
                a.year = t.year;
            }
            if a.cover_track == NONE && t.flags & flags::EMBEDDED_COVER != 0 {
                a.cover_track = i as TrackId;
            }
            if a.cover_folder == NONE
                && let Some(&(image_folder, file)) = folder_covers.get(&t.folder)
            {
                a.cover_folder = image_folder;
                a.cover_file = file;
            }
            if a.cover_folder == NONE
                && a.cover_track == NONE
                && let Some(&(image_folder, file)) = external_covers.get(&(i as TrackId))
            {
                a.cover_folder = image_folder;
                a.cover_file = file;
            }
        }

        // --- Artistes (artiste du morceau).
        let mut artist_of: HashMap<StrId, u32> = HashMap::new();
        let mut artists: Vec<ArtistRec> = Vec::new();
        let mut artist_albums: Vec<Vec<AlbumId>> = Vec::new();
        for t in &tracks {
            let id = *artist_of.entry(t.artist).or_insert_with(|| {
                artists.push(ArtistRec {
                    name: t.artist,
                    track_count: 0,
                    album_count: 0,
                });
                artist_albums.push(Vec::new());
                (artists.len() - 1) as u32
            });
            artists[id as usize].track_count += 1;
            let list = &mut artist_albums[id as usize];
            if !list.contains(&t.album) {
                list.push(t.album);
            }
        }
        for (a, list) in artists.iter_mut().zip(&artist_albums) {
            a.album_count = list.len() as u32;
        }

        let sorts = build_sorts(&pool, &tracks, &albums, &artists);
        Library {
            pool,
            roots,
            folders,
            tracks,
            albums,
            artists,
            sorts,
        }
    }
}

/// Albums multi-disques : les morceaux sont dans `CD 1/`, `CD 2/`... mais la pochette est
/// souvent dans le dossier de l'album, juste au-dessus. Un dossier « disque » sans pochette
/// hérite donc de celle de son parent.
fn inherit_disc_folder_covers(
    pool: &StringPool,
    folders: &[StrId],
    covers: &mut HashMap<FolderId, (FolderId, StrId)>,
) {
    let by_path: HashMap<&str, FolderId> = folders
        .iter()
        .enumerate()
        .map(|(i, &s)| (pool.get(s), i as FolderId))
        .collect();
    for (i, &s) in folders.iter().enumerate() {
        let f = i as FolderId;
        if covers.contains_key(&f) {
            continue;
        }
        let path = Path::new(pool.get(s));
        let Some(name) = path.file_name().map(|n| n.to_string_lossy().to_lowercase()) else {
            continue;
        };
        if !is_disc_folder(&name) {
            continue;
        }
        let Some(parent) = path.parent().map(|p| p.to_string_lossy()) else {
            continue;
        };
        if let Some(&pf) = by_path.get(parent.as_ref())
            && let Some(&cover) = covers.get(&pf)
        {
            covers.insert(f, cover);
        }
    }
}

/// « CD 1 », « cd2 », « Disc 3 », « Disk 1 », « Disque 2 »...
fn is_disc_folder(name: &str) -> bool {
    let rest = ["disque", "disc", "disk", "cd"]
        .iter()
        .find_map(|p| name.strip_prefix(p))
        .map(str::trim_start);
    rest.is_some_and(|r| !r.is_empty() && r.chars().all(|c| c.is_ascii_digit()))
}

/// Clé de comparaison : minuscules, sans accents, articles initiaux ignorés si demandé.
/// C'est la clé des tris précalculés : les artistes sont triés avec `strip_article` à vrai,
/// les titres et les albums à faux. Publique pour que les vues qui découpent une liste triée
/// par initiale (index alphabétique) tombent sur les mêmes frontières que le tri.
pub fn collation_key(s: &str, strip_article: bool) -> String {
    let mut k: String = s
        .chars()
        .map(nucleo_matcher::chars::normalize)
        .flat_map(char::to_lowercase)
        .collect();
    if strip_article {
        for art in ["the ", "les ", "le ", "la ", "l'"] {
            if k.len() > art.len() && k.starts_with(art) {
                k.drain(..art.len());
                break;
            }
        }
    }
    // Les textes vides (« inconnu ») passent en dernier.
    if k.is_empty() {
        k.push('\u{10FFFF}');
    }
    k
}

/// Rang alphabétique de chaque chaîne utile : ensuite, trier = comparer des entiers.
fn ranks(pool: &StringPool, ids: impl Iterator<Item = StrId>, strip_article: bool) -> Vec<u32> {
    let mut uniq: Vec<StrId> = ids.collect();
    uniq.sort_unstable();
    uniq.dedup();
    let mut keyed: Vec<(String, StrId)> = uniq
        .into_iter()
        .map(|id| (collation_key(pool.get(id), strip_article), id))
        .collect();
    keyed.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    let mut rank = vec![u32::MAX; pool.len()];
    let mut r = 0u32;
    for i in 0..keyed.len() {
        if i > 0 && keyed[i].0 != keyed[i - 1].0 {
            r += 1;
        }
        rank[keyed[i].1 as usize] = r;
    }
    rank
}

fn build_sorts(
    pool: &StringPool,
    tracks: &[TrackRec],
    albums: &[AlbumRec],
    artists: &[ArtistRec],
) -> Sorts {
    let title_rank = ranks(pool, tracks.iter().map(|t| t.title), false);
    let artist_rank = ranks(
        pool,
        tracks
            .iter()
            .map(|t| t.artist)
            .chain(albums.iter().map(|a| a.artist)),
        true,
    );
    let album_rank = ranks(pool, albums.iter().map(|a| a.title), false);
    let r = |v: &Vec<u32>, id: StrId| v.get(id as usize).copied().unwrap_or(u32::MAX);
    let alb = |t: &TrackRec| albums.get(t.album as usize);
    // Rangs (album, artiste de l'album) d'un morceau.
    let album_key = |t: &TrackRec| {
        alb(t).map_or((u32::MAX, u32::MAX), |a| {
            (r(&album_rank, a.title), r(&artist_rank, a.artist))
        })
    };
    // Ordre à l'intérieur d'un album : disque, piste, puis titre.
    let seq = |t: &TrackRec| {
        (u64::from(t.disc_no) << 48)
            | (u64::from(t.track_no) << 32)
            | u64::from(r(&title_rank, t.title))
    };
    let hi_lo = |hi: u32, lo: u32| (u64::from(hi) << 32) | u64::from(lo);

    let ids: Vec<TrackId> = (0..tracks.len() as TrackId).collect();
    let sort_by = |key: &dyn Fn(&TrackRec) -> (u64, u64, u64)| {
        let mut v = ids.clone();
        v.sort_by_cached_key(|&i| key(&tracks[i as usize]));
        v
    };

    let by_title = sort_by(&|t| {
        (
            u64::from(r(&title_rank, t.title)),
            u64::from(r(&artist_rank, t.artist)),
            u64::from(t.album),
        )
    });
    // Artiste, puis ses albums par année, puis l'ordre de l'album.
    let by_artist = sort_by(&|t| {
        let year = alb(t).map_or(0, |a| a.year);
        (
            u64::from(r(&artist_rank, t.artist)),
            hi_lo(u32::from(year), album_key(t).0),
            seq(t),
        )
    });
    let by_album = sort_by(&|t| {
        let (al, ar) = album_key(t);
        (hi_lo(al, ar), seq(t), 0)
    });
    let by_duration = sort_by(&|t| {
        (
            u64::from(t.duration_ms),
            u64::from(r(&title_rank, t.title)),
            0,
        )
    });
    // Plus récents d'abord, albums groupés.
    let by_added = sort_by(&|t| {
        let (al, ar) = album_key(t);
        (u64::from(u32::MAX - t.added_at), hi_lo(al, ar), seq(t))
    });

    let mut albums_by_title: Vec<AlbumId> = (0..albums.len() as AlbumId).collect();
    albums_by_title.sort_by_cached_key(|&a| {
        let a = &albums[a as usize];
        (r(&album_rank, a.title), r(&artist_rank, a.artist))
    });
    let mut albums_by_added = albums_by_title.clone();
    albums_by_added.sort_by_key(|&a| std::cmp::Reverse(albums[a as usize].added_at));
    let mut artists_by_name: Vec<u32> = (0..artists.len() as u32).collect();
    artists_by_name.sort_by_cached_key(|&a| r(&artist_rank, artists[a as usize].name));

    // Morceaux par album (ordre disque/piste) : un seul tableau + des positions de début.
    let mut album_offsets = vec![0u32; albums.len() + 1];
    for t in tracks {
        album_offsets[t.album as usize + 1] += 1;
    }
    for i in 0..albums.len() {
        album_offsets[i + 1] += album_offsets[i];
    }
    let mut cursor = album_offsets.clone();
    let mut album_tracks = vec![0u32; tracks.len()];
    for &id in &by_album {
        let a = tracks[id as usize].album as usize;
        album_tracks[cursor[a] as usize] = id;
        cursor[a] += 1;
    }

    Sorts {
        by_title,
        by_artist,
        by_album,
        by_duration,
        by_added,
        albums_by_title,
        albums_by_added,
        artists_by_name,
        album_offsets,
        album_tracks,
    }
}

/// Bibliothèque synthétique déterministe de `n` morceaux (stress tests à 100k entrées : pas
/// besoin de vrais fichiers). ~n/40 artistes, ~n/11 albums, titres variés, accents inclus.
pub fn synthetic(n: usize) -> Library {
    const WORDS: &[&str] = &[
        "Midnight",
        "Echo",
        "Silver",
        "River",
        "Neon",
        "Ghost",
        "Velvet",
        "Thunder",
        "Paper",
        "Ocean",
        "Crystal",
        "Shadow",
        "Golden",
        "Electric",
        "Winter",
        "Summer",
        "Broken",
        "Wild",
        "Hollow",
        "Amber",
        "Northern",
        "Lights",
        "Heart",
        "Dream",
        "Fire",
        "Rain",
        "City",
        "Road",
        "Sky",
        "Star",
        "Mirror",
        "Garden",
        "Signal",
        "Static",
        "Horizon",
        "Desert",
        "Orbit",
        "Pulse",
        "Cascade",
        "Lumière",
        "Été",
        "Rêve",
        "Café",
        "Mélodie",
        "Nuit",
        "Ville",
        "Étoile",
        "Océan",
        "Forêt",
        "東京",
        "Москва",
    ];
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut rnd = |m: usize| {
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        (x.wrapping_mul(0x2545_F491_4F6C_DD1D) % m.max(1) as u64) as usize
    };
    let phrase = |min: usize, max: usize, rnd: &mut dyn FnMut(usize) -> usize| {
        let k = min + rnd(max - min + 1);
        (0..k)
            .map(|_| WORDS[rnd(WORDS.len())])
            .collect::<Vec<_>>()
            .join(" ")
    };
    let n_artists = (n / 40).max(1);
    let artists: Vec<String> = (0..n_artists)
        .map(|i| format!("{} {i}", phrase(1, 2, &mut rnd)))
        .collect();
    let mut b = LibraryBuilder::with_capacity(n);
    b.add_root("C:/Synthetic");
    let mut i = 0;
    let mut album_no = 0;
    while i < n {
        let artist = &artists[rnd(n_artists)];
        let album = format!("{} {album_no}", phrase(1, 3, &mut rnd));
        let year = 1960 + rnd(66) as u16;
        let tracks = 6 + rnd(9);
        let folder = format!("C:/Synthetic/{artist}/{year} - {album}");
        for t in 1..=tracks {
            if i >= n {
                break;
            }
            let meta = TrackMeta {
                title: format!("{} {i}", phrase(1, 4, &mut rnd)),
                artist: artist.clone(),
                album_artist: artist.clone(),
                album: album.clone(),
                genre: "Synth".into(),
                track_no: t as u16,
                disc_no: 1,
                year,
                duration_ms: 90_000 + rnd(400_000) as u32,
                format: Some(Format::Flac),
                flags: 0,
            };
            b.add_track(&TrackInput {
                folder: &folder,
                file_name: &format!("{t:02} - track.flac"),
                size: 1_000_000,
                mtime_ns: 1,
                added_at: 1_700_000_000 + i as u32,
                meta: meta.as_ref(),
                cover: None,
            });
            i += 1;
        }
        album_no += 1;
    }
    b.finish()
}
