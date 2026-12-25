//! **Récupération** de la musique d'un iPhone vers le PC, par câble USB (par exemple après la
//! réinstallation du PC, quand l'iPhone a la seule copie).
//!
//! C'est le sens inverse de la synchronisation : le téléphone envoie, le PC reçoit. Le
//! téléphone pose toujours les questions (`RLIST`, `RFILE`, `RCOVER`, `RLYRIC`, `RUSER`,
//! `RDONE`) et **ne fait que lire** ses fichiers : rien n'y est modifié ni supprimé.
//!
//! Côté PC ([`Receiver`]), les fichiers sont écrits dans le dossier choisi sous des noms
//! lisibles (`Artiste/Album/01 Titre.flac`), d'abord en `.part` (reprise possible si le câble
//! est débranché), puis renommés. Un fichier déjà présent n'est **jamais écrasé** : un autre
//! nom est choisi. L'index `onde-iphone.tsv` (voir `onde_import::iphone`) garde titres,
//! pochettes et clés du téléphone.

use std::collections::{HashMap, HashSet};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use onde_import::iphone::{self, Entry as IndexEntry};

use crate::manifest::{Entry, Manifest};
use crate::userdata::PcState;
use crate::wire::{escape, unescape};
use crate::{is_key, key_for_path};

const LIST_HEADER: &str = "onde-recup 1";
/// Taille maximale d'une pochette reçue.
pub const MAX_COVER: usize = 16 * 1024 * 1024;

/// Un fichier que le téléphone peut envoyer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    /// Reçu du PC par la synchronisation (avec les métadonnées de la liste du PC).
    Synced(Entry),
    /// Copié à la main dans les fichiers de l'app sur l'iPhone (chemin relatif, `/`).
    PhoneFile {
        key: String,
        size: u64,
        mtime_ns: i64,
        rel: String,
    },
}

impl Item {
    pub fn key(&self) -> &str {
        match self {
            Item::Synced(e) => &e.key,
            Item::PhoneFile { key, .. } => key,
        }
    }

    pub fn size(&self) -> u64 {
        match self {
            Item::Synced(e) => e.size,
            Item::PhoneFile { size, .. } => *size,
        }
    }

    fn mtime_ns(&self) -> i64 {
        match self {
            Item::Synced(e) => e.mtime_ns,
            Item::PhoneFile { mtime_ns, .. } => *mtime_ns,
        }
    }
}

/// Liste envoyée par le téléphone (`RLIST`).
pub fn list_to_text(items: &[Item]) -> String {
    let mut s = String::with_capacity(items.len() * 140 + 16);
    s.push_str(LIST_HEADER);
    s.push('\n');
    for it in items {
        match it {
            Item::Synced(e) => {
                s.push_str("s\t");
                s.push_str(&e.to_line());
            }
            Item::PhoneFile {
                key,
                size,
                mtime_ns,
                rel,
            } => s.push_str(&format!("d\t{key}\t{size}\t{mtime_ns}\t{}", escape(rel))),
        }
        s.push('\n');
    }
    s
}

pub fn list_from_text(text: &str) -> Vec<Item> {
    let mut lines = text.lines();
    if lines.next() != Some(LIST_HEADER) {
        return Vec::new();
    }
    lines
        .filter_map(|l| {
            let (kind, rest) = l.split_once('\t')?;
            match kind {
                "s" => Entry::from_line(rest).map(Item::Synced),
                "d" => {
                    let f: Vec<&str> = rest.split('\t').collect();
                    if f.len() != 4 || !is_key(f[0]) {
                        return None;
                    }
                    let rel = unescape(f[3]);
                    iphone::safe_rel(&rel).then_some(())?;
                    Some(Item::PhoneFile {
                        key: f[0].to_string(),
                        size: f[1].parse().ok()?,
                        mtime_ns: f[2].parse().ok()?,
                        rel,
                    })
                }
                _ => None,
            }
        })
        .collect()
}

/// Réponse du PC à `RLIST` : ce qui lui manque.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Wanted {
    /// (clé, octets déjà reçus) : envoyer le fichier à partir de cet endroit.
    pub files: Vec<(String, u64)>,
    pub covers: Vec<String>,
    pub lyrics: Vec<String>,
}

impl Wanted {
    pub fn to_text(&self) -> String {
        let mut s = String::new();
        for (k, off) in &self.files {
            s.push_str(&format!("f {k} {off}\n"));
        }
        for k in &self.covers {
            s.push_str(&format!("c {k}\n"));
        }
        for k in &self.lyrics {
            s.push_str(&format!("l {k}\n"));
        }
        s
    }

    pub fn from_text(text: &str) -> Wanted {
        let mut w = Wanted::default();
        for line in text.lines() {
            let f: Vec<&str> = line.split(' ').collect();
            match f.as_slice() {
                ["f", k, off] if is_key(k) => {
                    if let Ok(off) = off.parse() {
                        w.files.push(((*k).to_string(), off));
                    }
                }
                ["c", k] if is_key(k) => w.covers.push((*k).to_string()),
                ["l", k] if is_key(k) => w.lyrics.push((*k).to_string()),
                _ => {}
            }
        }
        w
    }
}

// ---------------------------------------------------------------------- noms de fichiers

/// Un nom de fichier ou de dossier valable sous Windows, Linux et iOS.
fn clean(s: &str, fallback: &str) -> String {
    let replaced: String = s
        .chars()
        .map(|c| {
            if c.is_control() || "<>:\"/\\|?*".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let short: String = replaced.trim().chars().take(80).collect();
    let t = short
        .trim()
        .trim_end_matches(['.', ' '])
        .trim_start_matches(' ');
    if t.is_empty() || t.chars().all(|c| c == '.') {
        return fallback.to_string();
    }
    let stem = t.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        format!("_{t}")
    } else {
        t.to_string()
    }
}

/// Nom lisible d'un morceau reçu du PC : `Artiste/Album/01 Titre.ext`.
fn synced_rel(e: &Entry) -> String {
    let artist = [&e.album_artist, &e.artist]
        .into_iter()
        .find(|s| !s.trim().is_empty())
        .map_or("Artiste inconnu", |s| s.as_str());
    let album = if e.album.trim().is_empty() {
        "Sans album"
    } else {
        &e.album
    };
    let title = if e.title.trim().is_empty() {
        &e.key
    } else {
        &e.title
    };
    let prefix = match (e.disc_no, e.track_no) {
        (_, 0) => String::new(),
        (d, t) if d > 1 => format!("{d}-{t:02} "),
        (_, t) => format!("{t:02} "),
    };
    let mut name = clean(&format!("{prefix}{title}"), &e.key);
    if !e.ext.is_empty() {
        name.push('.');
        name.push_str(&e.ext);
    }
    format!(
        "{}/{}/{name}",
        clean(artist, "Artiste inconnu"),
        clean(album, "Sans album")
    )
}

/// Nom d'un fichier copié à la main sur l'iPhone : même chemin, sous `Fichiers de l'iPhone`.
fn phone_rel(rel: &str) -> String {
    let mut out = String::from(iphone::PHONE_FILES_DIR);
    for c in rel.split('/') {
        out.push('/');
        out.push_str(&clean(c, "_"));
    }
    out
}

/// `rel` avec ` (n)` avant l'extension du dernier composant (n ≥ 2).
fn with_suffix(rel: &str, n: u32) -> String {
    if n < 2 {
        return rel.to_string();
    }
    let (dir, name) = rel.rsplit_once('/').map_or(("", rel), |(d, f)| (d, f));
    let name = match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => format!("{stem} ({n}).{ext}"),
        _ => format!("{name} ({n})"),
    };
    if dir.is_empty() {
        name
    } else {
        format!("{dir}/{name}")
    }
}

fn part_path(dest: &Path) -> PathBuf {
    let mut s = dest.as_os_str().to_os_string();
    s.push(".part");
    PathBuf::from(s)
}

fn write_new(path: &Path, data: &[u8]) -> io::Result<()> {
    if path.exists() {
        return Ok(()); // déjà là : jamais écrasé
    }
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p)?;
    }
    let tmp = part_path(path);
    std::fs::write(&tmp, data)?;
    std::fs::rename(tmp, path)
}

// ---------------------------------------------------------------------- côté PC

/// Où le PC range ce qu'il récupère.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// Dossier de musique choisi par l'utilisateur.
    pub music: PathBuf,
    /// Dossier des paroles d'onde sur le PC (`<clé du PC>.lrc`).
    pub lyrics: PathBuf,
}

/// Bilan d'une récupération terminée.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Recovered {
    pub dir: PathBuf,
    /// Fichiers présents sur le PC à la fin.
    pub tracks: usize,
    /// Fichiers proposés par le téléphone mais pas reçus.
    pub missing: usize,
    /// Favoris et playlists du téléphone, en chemins du PC.
    pub favorites: Vec<String>,
    pub playlists: Vec<(String, Vec<String>)>,
}

struct Planned {
    item: Item,
    rel: String,
    done: bool,
}

/// Réception d'une récupération (une par connexion).
pub struct Receiver {
    target: Target,
    planned: Vec<Planned>,
    by_key: HashMap<String, usize>,
    user: Option<PcState>,
    /// Fichiers reçus pendant cette connexion / restant à recevoir au départ.
    pub received: usize,
    pub to_receive: usize,
}

/// Lit et jette `len` octets (refus d'un envoi, sans désynchroniser la connexion).
fn discard(r: &mut impl Read, len: u64) -> io::Result<()> {
    let n = io::copy(&mut r.take(len), &mut io::sink())?;
    if n < len {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "transfert coupé",
        ));
    }
    Ok(())
}

impl Receiver {
    /// Prépare la réception de la liste du téléphone ; renvoie ce qui manque au PC.
    pub fn plan(target: Target, list: &str) -> io::Result<(Receiver, Wanted)> {
        std::fs::create_dir_all(&target.music)?;
        let mut planned = Vec::new();
        let mut by_key = HashMap::new();
        let mut taken: HashSet<String> = HashSet::new();
        let mut wanted = Wanted::default();
        let mut covers_seen = HashSet::new();
        for item in list_from_text(list) {
            if by_key.contains_key(item.key()) {
                continue;
            }
            let base = match &item {
                Item::Synced(e) => synced_rel(e),
                Item::PhoneFile { rel, .. } => phone_rel(rel),
            };
            // Premier nom libre : ni pris par un autre fichier de la liste, ni occupé par un
            // fichier différent sur le disque (jamais écrasé). Même taille : déjà reçu.
            let mut done = false;
            let mut rel = base.clone();
            for n in 1..10_000 {
                rel = with_suffix(&base, n);
                if taken.contains(&rel.to_lowercase()) {
                    continue;
                }
                match std::fs::metadata(iphone::full_path(&target.music, &rel)) {
                    Ok(m) if m.is_file() && m.len() == item.size() => {
                        done = true;
                        break;
                    }
                    Ok(_) => continue,
                    Err(_) => break,
                }
            }
            taken.insert(rel.to_lowercase());
            let dest = iphone::full_path(&target.music, &rel);
            if !done {
                let offset = std::fs::metadata(part_path(&dest))
                    .map_or(0, |m| m.len())
                    .min(item.size());
                wanted.files.push((item.key().to_string(), offset));
            }
            if let Item::Synced(e) = &item {
                if !e.cover.is_empty()
                    && covers_seen.insert(e.cover.clone())
                    && !target
                        .music
                        .join(iphone::COVERS_DIR)
                        .join(format!("{}.jpg", e.cover))
                        .exists()
                {
                    wanted.covers.push(e.cover.clone());
                }
                let lrc = target
                    .lyrics
                    .join(format!("{}.lrc", key_for_path(&dest.to_string_lossy())));
                if !lrc.exists() {
                    wanted.lyrics.push(e.key.clone());
                }
            }
            by_key.insert(item.key().to_string(), planned.len());
            planned.push(Planned { item, rel, done });
        }
        let to_receive = wanted.files.len();
        Ok((
            Receiver {
                target,
                planned,
                by_key,
                user: None,
                received: 0,
                to_receive,
            },
            wanted,
        ))
    }

    /// Reçoit `len` octets du fichier `key` à partir de `offset`, lus sur `r`. `Ok(false)` :
    /// envoi refusé (les octets ont été lus et jetés, la connexion reste utilisable).
    pub fn receive_file(
        &mut self,
        key: &str,
        offset: u64,
        len: u64,
        r: &mut impl Read,
    ) -> io::Result<bool> {
        let Some(&i) = self.by_key.get(key) else {
            discard(r, len)?;
            return Ok(false);
        };
        let size = self.planned[i].item.size();
        if self.planned[i].done || offset.checked_add(len).is_none_or(|end| end > size) {
            discard(r, len)?;
            return Ok(false);
        }
        let dest = iphone::full_path(&self.target.music, &self.planned[i].rel);
        let part = part_path(&dest);
        if let Some(p) = dest.parent() {
            std::fs::create_dir_all(p)?;
        }
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&part)?;
        if f.metadata()?.len() < offset {
            drop(f);
            discard(r, len)?;
            return Ok(false);
        }
        f.set_len(offset)?;
        f.seek(SeekFrom::Start(offset))?;
        let copied = io::copy(&mut r.take(len), &mut f)?;
        if copied < len {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "transfert coupé",
            ));
        }
        f.flush()?;
        if offset + len == size {
            // Même date que sur le PC d'origine : avec la même taille et la même clé, le
            // téléphone reconnaîtra ce fichier à la prochaine synchro (rien à retélécharger).
            let ns = self.planned[i].item.mtime_ns();
            if ns > 0 {
                let _ = f.set_modified(UNIX_EPOCH + Duration::from_nanos(ns as u64));
            }
            drop(f);
            if dest.exists() {
                return Ok(false); // apparu entre-temps : on n'écrase pas
            }
            std::fs::rename(&part, &dest)?;
            self.planned[i].done = true;
            self.received += 1;
        }
        Ok(true)
    }

    /// Pochette (`Pochettes/<clé>.jpg`), si un morceau la demande.
    pub fn cover(&mut self, key: &str, bytes: &[u8]) -> io::Result<bool> {
        let used = self
            .planned
            .iter()
            .any(|p| matches!(&p.item, Item::Synced(e) if e.cover == key));
        if !is_key(key) || !used || bytes.len() > MAX_COVER {
            return Ok(false);
        }
        write_new(
            &self
                .target
                .music
                .join(iphone::COVERS_DIR)
                .join(format!("{key}.jpg")),
            bytes,
        )?;
        Ok(true)
    }

    /// Paroles d'un morceau, rangées avec celles du PC (sous la clé du nouveau chemin).
    pub fn lyric(&mut self, key: &str, bytes: &[u8]) -> io::Result<bool> {
        let Some(&i) = self.by_key.get(key) else {
            return Ok(false);
        };
        if bytes.len() > onde_core::lyrics::MAX_BYTES {
            return Ok(false);
        }
        let dest = iphone::full_path(&self.target.music, &self.planned[i].rel);
        let file = self
            .target
            .lyrics
            .join(format!("{}.lrc", key_for_path(&dest.to_string_lossy())));
        write_new(&file, bytes)?;
        Ok(true)
    }

    /// Favoris et playlists du téléphone (en clés).
    pub fn user(&mut self, state: PcState) {
        self.user = Some(state);
    }

    /// Fin : écrit l'index du dossier et traduit favoris et playlists en chemins du PC.
    pub fn finish(self) -> io::Result<Recovered> {
        let mut entries: Vec<IndexEntry> = Vec::new();
        let mut path_of: HashMap<&str, String> = HashMap::new();
        for p in self.planned.iter().filter(|p| p.done) {
            let dest = iphone::full_path(&self.target.music, &p.rel);
            path_of.insert(p.item.key(), dest.to_string_lossy().into_owned());
            entries.push(match &p.item {
                Item::Synced(e) => IndexEntry {
                    rel: p.rel.clone(),
                    key: e.key.clone(),
                    phone_file: false,
                    cover: e.cover.clone(),
                    track_no: e.track_no,
                    year: e.year,
                    title: e.title.clone(),
                    artist: e.artist.clone(),
                    album: e.album.clone(),
                    album_artist: e.album_artist.clone(),
                },
                Item::PhoneFile { key, .. } => IndexEntry {
                    rel: p.rel.clone(),
                    key: key.clone(),
                    phone_file: true,
                    ..Default::default()
                },
            });
        }
        // Une récupération précédente dans le même dossier : ses lignes sont gardées.
        let mine: HashSet<String> = entries.iter().map(|e| e.rel.to_lowercase()).collect();
        let mut all: Vec<IndexEntry> = iphone::load(&self.target.music)
            .into_iter()
            .filter(|e| !mine.contains(&e.rel.to_lowercase()))
            .collect();
        all.extend(entries);
        write_index(&self.target.music, &iphone::to_text(&all))?;

        let user = self.user.unwrap_or_default();
        let to_paths = |keys: &[String]| -> Vec<String> {
            keys.iter()
                .filter_map(|k| path_of.get(k.as_str()).cloned())
                .collect()
        };
        Ok(Recovered {
            dir: self.target.music.clone(),
            tracks: self.planned.iter().filter(|p| p.done).count(),
            missing: self.planned.iter().filter(|p| !p.done).count(),
            favorites: to_paths(&user.favorites),
            playlists: user
                .playlists
                .iter()
                .map(|(_, name, keys)| (name.clone(), to_paths(keys)))
                .collect(),
        })
    }
}

fn write_index(dir: &Path, text: &str) -> io::Result<()> {
    let file = dir.join(iphone::INDEX_FILE);
    let tmp = dir.join(format!("{}.tmp", iphone::INDEX_FILE));
    std::fs::write(&tmp, text)?;
    std::fs::rename(tmp, file)
}

// ---------------------------------------------------------------------- côté téléphone

/// Fichier à reprendre dans les documents de l'app : musique et paroles (pas le journal de
/// diagnostic d'onde ni d'autres fichiers).
fn wanted_doc(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, ext)| {
        ext.eq_ignore_ascii_case("lrc")
            || onde_library::scan::AUDIO_EXTENSIONS
                .iter()
                .any(|a| a.eq_ignore_ascii_case(ext))
    })
}

/// Ce que le téléphone peut envoyer : la musique reçue du PC (complète, d'après sa dernière
/// liste) et la musique copiée à la main dans `docs_dir`. Renvoie aussi, pour chaque clé,
/// le fichier local et (chemin local → clé) pour traduire favoris et playlists.
/// **Lecture seule.**
pub fn phone_items(
    sync_dir: &Path,
    docs_dir: Option<&Path>,
) -> (Vec<Item>, HashMap<String, PathBuf>, HashMap<String, String>) {
    let mut items = Vec::new();
    let mut files = HashMap::new();
    let mut keys = HashMap::new();
    if let Some(m) = std::fs::read_to_string(sync_dir.join("manifest.tsv"))
        .ok()
        .and_then(|t| Manifest::from_text(&t))
    {
        for e in m.entries {
            let path = sync_dir.join(e.file_name());
            let complete = std::fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() == e.size);
            if complete && !files.contains_key(&e.key) {
                files.insert(e.key.clone(), path.clone());
                keys.insert(path.to_string_lossy().into_owned(), e.key.clone());
                items.push(Item::Synced(e));
            }
        }
    }
    if let Some(docs) = docs_dir {
        let mut stack = vec![(docs.to_path_buf(), String::new(), 0u32)];
        while let Some((dir, prefix, depth)) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else {
                continue;
            };
            for e in rd.flatten() {
                let Some(name) = e.file_name().to_str().map(str::to_string) else {
                    continue;
                };
                if name.starts_with('.') || name.ends_with(".part") {
                    continue;
                }
                let Ok(t) = e.file_type() else { continue };
                let rel = if prefix.is_empty() {
                    name.clone()
                } else {
                    format!("{prefix}/{name}")
                };
                let path = e.path();
                if t.is_dir() && depth < 16 {
                    stack.push((path, rel, depth + 1));
                } else if t.is_file()
                    && wanted_doc(&name)
                    && iphone::safe_rel(&rel)
                    && let Ok(meta) = e.metadata()
                {
                    let text = path.to_string_lossy().into_owned();
                    let key = key_for_path(&text);
                    if files.contains_key(&key) {
                        continue;
                    }
                    let mtime_ns = meta
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map_or(0, |d| i64::try_from(d.as_nanos()).unwrap_or(0));
                    files.insert(key.clone(), path);
                    keys.insert(text, key.clone());
                    items.push(Item::PhoneFile {
                        key,
                        size: meta.len(),
                        mtime_ns,
                        rel,
                    });
                }
            }
        }
    }
    (items, files, keys)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_safe_and_readable() {
        let e = Entry {
            key: "0123456789abcdef".into(),
            ext: "flac".into(),
            track_no: 3,
            title: "Quoi ? / Pourquoi : ça".into(),
            artist: "AC/DC".into(),
            album: "CON".into(),
            ..Default::default()
        };
        assert_eq!(synced_rel(&e), "AC_DC/_CON/03 Quoi _ _ Pourquoi _ ça.flac");
        let anon = Entry {
            key: "0123456789abcdef".into(),
            ext: "mp3".into(),
            ..Default::default()
        };
        assert_eq!(
            synced_rel(&anon),
            "Artiste inconnu/Sans album/0123456789abcdef.mp3"
        );
        assert_eq!(phone_rel("a/../b.mp3"), "Fichiers de l'iPhone/a/_/b.mp3");
        assert_eq!(with_suffix("a/b.flac", 2), "a/b (2).flac");
        assert_eq!(with_suffix("a/b", 3), "a/b (3)");
        assert!(iphone::safe_rel(&synced_rel(&e)));
    }

    #[test]
    fn lists_round_trip() {
        let items = vec![
            Item::Synced(Entry {
                key: "0123456789abcdef".into(),
                ext: "flac".into(),
                size: 10,
                title: "T".into(),
                ..Default::default()
            }),
            Item::PhoneFile {
                key: "fedcba9876543210".into(),
                size: 5,
                mtime_ns: 7,
                rel: "eSound/a b.mp3".into(),
            },
        ];
        assert_eq!(list_from_text(&list_to_text(&items)), items);
        let w = Wanted {
            files: vec![("0123456789abcdef".into(), 3)],
            covers: vec!["fedcba9876543210".into()],
            lyrics: vec!["0123456789abcdef".into()],
        };
        assert_eq!(Wanted::from_text(&w.to_text()), w);
        assert!(list_from_text("onde-recup 1\nd\t0123456789abcdef\t1\t1\t../x\n").is_empty());
    }
}
