//! Musique **récupérée d'un iPhone** par onde (bouton « Récupérer depuis l'iPhone » du PC).
//!
//! Le dossier choisi sur le PC contient les fichiers sous des noms lisibles
//! (`Artiste/Album/01 Titre.flac`), les pochettes (`Pochettes/<clé>.jpg`) et un index
//! `onde-iphone.tsv` qui garde, pour chaque fichier :
//! - les titres, artistes et albums connus du téléphone (repris au scan, comme ceux d'eSound,
//!   pour les fichiers sans tags) ;
//! - la **clé** du fichier sur le téléphone : le PC la réutilise quand il propose ce fichier
//!   au téléphone, qui reconnaît ainsi ce qu'il a déjà (rien n'est retéléchargé ni supprimé).
//!
//! Format : première ligne `onde-iphone 1`, puis une ligne par fichier, champs séparés par des
//! tabulations : `chemin_relatif  clé  origine  pochette  piste  année  titre  artiste  album
//! artiste_album`. `origine` = `s` (reçu du PC par la synchro) ou `d` (copié à la main dans les
//! fichiers de l'app sur l'iPhone : déjà sur le téléphone, le PC ne le lui renvoie pas).

use std::path::{Path, PathBuf};

/// Nom de l'index, à la racine du dossier récupéré.
pub const INDEX_FILE: &str = "onde-iphone.tsv";
/// Sous-dossier des pochettes.
pub const COVERS_DIR: &str = "Pochettes";
/// Sous-dossier des fichiers copiés à la main sur l'iPhone.
pub const PHONE_FILES_DIR: &str = "Fichiers de l'iPhone";

const HEADER: &str = "onde-iphone 1";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Entry {
    /// Chemin relatif au dossier récupéré, avec `/` comme séparateur.
    pub rel: String,
    /// Clé du fichier sur le téléphone (16 chiffres hexadécimaux).
    pub key: String,
    /// `true` : copié à la main sur l'iPhone (pas reçu du PC).
    pub phone_file: bool,
    /// Clé de la pochette (`Pochettes/<clé>.jpg`), vide si aucune.
    pub cover: String,
    pub track_no: u16,
    pub year: u16,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
}

fn is_key(s: &str) -> bool {
    s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => o.push_str("\\\\"),
            '\t' => o.push_str("\\t"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            c => o.push(c),
        }
    }
    o
}

fn unescape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('t') => o.push('\t'),
                Some('n') => o.push('\n'),
                Some('r') => o.push('\r'),
                Some(other) => o.push(other),
                None => {}
            }
        } else {
            o.push(c);
        }
    }
    o
}

/// Un chemin relatif sûr : pas vide, pas absolu, aucun `..` ni composant vide.
pub fn safe_rel(rel: &str) -> bool {
    !rel.is_empty()
        && !rel.contains('\\')
        && !rel.contains(':')
        && rel
            .split('/')
            .all(|c| !c.is_empty() && c != "." && c != "..")
}

/// Chemin complet d'un fichier de l'index (séparateurs du système).
pub fn full_path(dir: &Path, rel: &str) -> PathBuf {
    let mut p = dir.to_path_buf();
    for c in rel.split('/') {
        p.push(c);
    }
    p
}

pub fn to_text(entries: &[Entry]) -> String {
    let mut s = String::with_capacity(entries.len() * 120 + 16);
    s.push_str(HEADER);
    s.push('\n');
    for e in entries {
        s.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            escape(&e.rel),
            e.key,
            if e.phone_file { "d" } else { "s" },
            e.cover,
            e.track_no,
            e.year,
            escape(&e.title),
            escape(&e.artist),
            escape(&e.album),
            escape(&e.album_artist),
        ));
    }
    s
}

/// Lecture tolérante : une ligne mal formée ou dangereuse est ignorée.
pub fn from_text(text: &str) -> Vec<Entry> {
    let mut lines = text.lines();
    if lines.next() != Some(HEADER) {
        return Vec::new();
    }
    lines
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            if f.len() != 10 || !is_key(f[1]) || (!f[3].is_empty() && !is_key(f[3])) {
                return None;
            }
            let rel = unescape(f[0]);
            if !safe_rel(&rel) {
                return None;
            }
            Some(Entry {
                rel,
                key: f[1].to_string(),
                phone_file: match f[2] {
                    "d" => true,
                    "s" => false,
                    _ => return None,
                },
                cover: f[3].to_string(),
                track_no: f[4].parse().ok()?,
                year: f[5].parse().ok()?,
                title: unescape(f[6]),
                artist: unescape(f[7]),
                album: unescape(f[8]),
                album_artist: unescape(f[9]),
            })
        })
        .collect()
}

/// Dossiers récupérés dans `root` : `root` lui-même ou l'un de ses sous-dossiers directs.
pub fn find_dirs(root: &Path) -> Vec<PathBuf> {
    if root.join(INDEX_FILE).is_file() {
        return vec![root.to_path_buf()];
    }
    let Ok(rd) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    rd.flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| root.join(e.file_name()))
        .filter(|d| d.join(INDEX_FILE).is_file())
        .collect()
}

/// Lit l'index d'un dossier récupéré (vide s'il est absent ou illisible).
pub fn load(dir: &Path) -> Vec<Entry> {
    std::fs::read_to_string(dir.join(INDEX_FILE))
        .map(|t| from_text(&t))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_rejects_unsafe_paths() {
        let e = Entry {
            rel: "Artiste/Album/01 Titre\tbizarre.flac".into(),
            key: "0123456789abcdef".into(),
            phone_file: false,
            cover: "fedcba9876543210".into(),
            track_no: 1,
            year: 2020,
            title: "Titre".into(),
            artist: "Artiste".into(),
            album: "Album".into(),
            album_artist: String::new(),
        };
        let text = to_text(std::slice::from_ref(&e));
        assert_eq!(from_text(&text), vec![e]);
        for bad in ["../x.flac", "a//b.flac", "C:/x.flac", "a\\\\b.flac", ""] {
            let evil = format!("{HEADER}\n{bad}\t0123456789abcdef\ts\t\t0\t0\ta\tb\tc\td\n");
            assert!(from_text(&evil).is_empty(), "{bad}");
        }
        assert!(from_text("autre chose").is_empty());
    }
}
