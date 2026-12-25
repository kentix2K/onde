//! Liste des morceaux que le PC propose au téléphone, avec leurs métadonnées (titres retrouvés
//! chez eSound compris) : le téléphone n'a besoin ni des tags ni de la base d'eSound.
//!
//! Format texte, une ligne par morceau, champs séparés par des tabulations :
//! `clé  ext  taille  date  durée_ms  piste  disque  année  pochette  titre  artiste  album
//! artiste_album`. Première ligne : `onde-manifest 1`.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use onde_library::Library;
use onde_library::covers::{LARGE, cache_key, cover_source, ensure_size};

use crate::key_for_path;
use crate::wire::{escape, unescape};

const HEADER: &str = "onde-manifest 1";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Entry {
    pub key: String,
    /// Extension du fichier (sans point), en minuscules.
    pub ext: String,
    pub size: u64,
    pub mtime_ns: i64,
    pub duration_ms: u32,
    pub track_no: u16,
    pub disc_no: u16,
    pub year: u16,
    /// Clé de la miniature de pochette (vide si aucune).
    pub cover: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
}

impl Entry {
    /// Nom du fichier sur le téléphone.
    pub fn file_name(&self) -> String {
        if self.ext.is_empty() {
            self.key.clone()
        } else {
            format!("{}.{}", self.key, self.ext)
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Manifest {
    pub entries: Vec<Entry>,
}

impl Manifest {
    pub fn to_text(&self) -> String {
        let mut s = String::with_capacity(self.entries.len() * 120 + 16);
        s.push_str(HEADER);
        s.push('\n');
        for e in &self.entries {
            s.push_str(&e.to_line());
            s.push('\n');
        }
        s
    }

    /// Lecture tolérante : une ligne mal formée est ignorée ; `None` si l'en-tête manque.
    pub fn from_text(text: &str) -> Option<Manifest> {
        let mut lines = text.lines();
        if lines.next()? != HEADER {
            return None;
        }
        Some(Manifest {
            entries: lines.filter_map(Entry::from_line).collect(),
        })
    }
}

impl Entry {
    /// Une ligne de la liste (sans retour à la ligne).
    pub fn to_line(&self) -> String {
        format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            self.key,
            escape(&self.ext),
            self.size,
            self.mtime_ns,
            self.duration_ms,
            self.track_no,
            self.disc_no,
            self.year,
            self.cover,
            escape(&self.title),
            escape(&self.artist),
            escape(&self.album),
            escape(&self.album_artist),
        )
    }

    /// Lit une ligne ; `None` si elle est mal formée ou dangereuse.
    pub fn from_line(l: &str) -> Option<Entry> {
        let f: Vec<&str> = l.split('\t').collect();
        if f.len() != 13 || !crate::is_key(f[0]) {
            return None;
        }
        let ext = unescape(f[1]);
        // L'extension sert à construire un nom de fichier : lettres et chiffres seulement.
        if ext.len() > 8 || !ext.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return None;
        }
        let cover = f[8].to_string();
        if !cover.is_empty() && !crate::is_key(&cover) {
            return None;
        }
        Some(Entry {
            key: f[0].to_string(),
            ext,
            size: f[2].parse().ok()?,
            mtime_ns: f[3].parse().ok()?,
            duration_ms: f[4].parse().ok()?,
            track_no: f[5].parse().ok()?,
            disc_no: f[6].parse().ok()?,
            year: f[7].parse().ok()?,
            cover,
            title: unescape(f[9]),
            artist: unescape(f[10]),
            album: unescape(f[11]),
            album_artist: unescape(f[12]),
        })
    }
}

/// Ce que le serveur du PC doit savoir pour répondre : la liste, et où sont les fichiers.
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub manifest_text: String,
    pub files: HashMap<String, PathBuf>,
    pub covers: HashMap<String, PathBuf>,
    /// Clé → chemin (texte) côté PC, pour traduire favoris / playlists / écoutes.
    pub paths: HashMap<String, String>,
    /// Paroles disponibles : une ligne `clé taille` par morceau qui en a.
    pub lyrics_text: String,
    /// Clé → fichier de paroles (`.lrc`) sur le PC.
    pub lyrics: HashMap<String, PathBuf>,
}

/// Clés imposées par les dossiers récupérés d'un iPhone : chemin → clé du fichier sur le
/// téléphone (`None` : fichier à ne pas proposer, il est déjà sur le téléphone).
pub type PhoneKeys = HashMap<PathBuf, Option<String>>;

/// Construit la liste à partir de l'index du PC. Fait des `stat` (pochettes) : à appeler hors
/// du thread UI. `lyrics_dir` : dossier des paroles (`<clé>.lrc`), lu une seule fois.
/// `phone_keys` : musique récupérée d'un iPhone, proposée sous la clé qu'elle a sur le
/// téléphone (qui la reconnaît sans rien retélécharger).
pub fn build(
    lib: &Library,
    cover_dir: &std::path::Path,
    lyrics_dir: &std::path::Path,
    phone_keys: &PhoneKeys,
) -> Snapshot {
    // Paroles présentes sur le PC : clé → taille.
    let mut lrc: HashMap<String, u64> = HashMap::new();
    for e in std::fs::read_dir(lyrics_dir)
        .into_iter()
        .flatten()
        .flatten()
    {
        if let Some(name) = e.file_name().to_str()
            && let Some(key) = name.strip_suffix(".lrc")
            && crate::is_key(key)
            && let Ok(meta) = e.metadata()
            && meta.is_file()
            && meta.len() <= onde_core::lyrics::MAX_BYTES as u64
        {
            lrc.insert(key.to_string(), meta.len());
        }
    }
    let mut lyrics_text = String::new();
    let mut lyrics = HashMap::new();
    let mut entries = Vec::with_capacity(lib.track_count());
    let mut files = HashMap::with_capacity(lib.track_count());
    let mut paths = HashMap::with_capacity(lib.track_count());
    let mut covers = HashMap::new();
    let mut album_cover: HashMap<u32, String> = HashMap::new();
    let mut seen = HashSet::new();
    for id in 0..lib.track_count() as u32 {
        let (Some(t), Some(path)) = (lib.track(id), lib.path(id)) else {
            continue;
        };
        let text = path.to_string_lossy().into_owned();
        // Clé du PC (paroles) et clé annoncée au téléphone (celle qu'il connaît déjà, pour un
        // fichier récupéré de l'iPhone).
        let pc_key = key_for_path(&text);
        let key = match phone_keys.get(&path) {
            Some(None) => continue,
            Some(Some(k)) if crate::is_key(k) => k.clone(),
            _ => pc_key.clone(),
        };
        if !seen.insert(key.clone()) {
            continue; // collision d'empreintes (improbable) : le second fichier est ignoré
        }
        let cover = album_cover
            .entry(t.album)
            .or_insert_with(|| {
                let Some(src) = cover_source(lib, t.album) else {
                    return String::new();
                };
                // Pochette de 600 px : assez grande pour l'écran verrouillé du téléphone.
                // (Clé différente de l'ancienne miniature de 256 px, pour que les téléphones
                // déjà synchronisés la retéléchargent.)
                let Ok(thumb) = ensure_size(&src, cover_dir, LARGE) else {
                    return String::new();
                };
                let ck = format!("{:016x}", cache_key(&src) ^ 0x0600);
                covers.insert(ck.clone(), thumb);
                ck
            })
            .clone();
        let album = lib.album(t.album);
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .filter(|e| e.len() <= 8 && e.bytes().all(|b| b.is_ascii_alphanumeric()))
            .unwrap_or_default();
        entries.push(Entry {
            key: key.clone(),
            ext,
            size: t.size,
            mtime_ns: t.mtime_ns,
            duration_ms: t.duration_ms,
            track_no: t.track_no,
            disc_no: t.disc_no,
            year: t.year,
            cover,
            title: lib.str(t.title).to_string(),
            artist: lib.str(t.artist).to_string(),
            album: album.map_or("", |a| lib.str(a.title)).to_string(),
            album_artist: lib.str(t.album_artist).to_string(),
        });
        if let Some(size) = lrc.get(&pc_key) {
            lyrics_text.push_str(&format!("{key} {size}\n"));
            lyrics.insert(key.clone(), lyrics_dir.join(format!("{pc_key}.lrc")));
        }
        files.insert(key.clone(), path);
        paths.insert(key, text);
    }
    Snapshot {
        manifest_text: Manifest { entries }.to_text(),
        files,
        covers,
        paths,
        lyrics_text,
        lyrics,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_round_trip_and_rejects_unsafe_values() {
        let m = Manifest {
            entries: vec![Entry {
                key: "0123456789abcdef".into(),
                ext: "mp4".into(),
                size: 42,
                mtime_ns: -1,
                duration_ms: 1000,
                track_no: 1,
                disc_no: 0,
                year: 2024,
                cover: String::new(),
                title: "Titre\tavec tab".into(),
                artist: "Artiste".into(),
                album: String::new(),
                album_artist: String::new(),
            }],
        };
        let text = m.to_text();
        assert_eq!(Manifest::from_text(&text), Some(m));
        let evil = "onde-manifest 1\n../../x\tmp3\t1\t1\t1\t1\t1\t1\t\ta\tb\tc\td\n0123456789abcdef\t../\t1\t1\t1\t1\t1\t1\t\ta\tb\tc\td\n";
        assert_eq!(Manifest::from_text(evil).map(|m| m.entries.len()), Some(0));
        assert!(Manifest::from_text("autre chose").is_none());
    }
}
