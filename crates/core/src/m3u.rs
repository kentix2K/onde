//! Lecture et écriture de playlists **M3U / M3U8** (le format texte que comprennent presque
//! tous les lecteurs : VLC, foobar2000, Winamp, MusicBee...).
//!
//! - Lecture tolérante : BOM UTF-8, fins de ligne Windows, `#EXTINF`, `#PLAYLIST`, lignes
//!   vides et commentaires, chemins relatifs (résolus par rapport au dossier du fichier),
//!   URL `file:///` (avec `%20`...). Les URL réseau (`http://`...) sont ignorées : onde est
//!   hors ligne.
//! - Écriture : `#EXTM3U`, `#PLAYLIST:<nom>`, puis pour chaque morceau `#EXTINF:<durée>,
//!   <artiste> - <titre>` et son chemin.

use std::path::{Component, Path, PathBuf};

/// Contenu d'une playlist lue.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct M3u {
    /// Nom donné par `#PLAYLIST:` s'il existe.
    pub name: Option<String>,
    /// Chemins absolus des morceaux, dans l'ordre.
    pub paths: Vec<String>,
}

/// Une entrée à écrire.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct M3uEntry {
    pub path: String,
    pub duration_secs: Option<u32>,
    /// « Artiste - Titre » (affiché par les autres lecteurs avant lecture des tags).
    pub label: Option<String>,
}

/// Décode les `%XX` d'une URL `file://`.
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Some(v) = std::str::from_utf8(&b[i + 1..i + 3])
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Supprime les `.` et `..` d'un chemin, sans accès disque.
fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Un chemin est-il absolu, quelle que soit la plateforme qui a écrit le fichier ?
/// (`C:\...` ou `\\serveur\...` écrits sous Windows, `/...` sous Linux.)
fn looks_absolute(s: &str) -> bool {
    let b = s.as_bytes();
    Path::new(s).is_absolute()
        || s.starts_with('/')
        || s.starts_with("\\\\")
        || (b.len() >= 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && (b[2] == b'\\' || b[2] == b'/'))
}

/// Lit une playlist. `base_dir` : dossier du fichier `.m3u8` (pour les chemins relatifs).
pub fn parse(text: &str, base_dir: Option<&Path>) -> M3u {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut m = M3u::default();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix('#') {
            if let Some(name) = rest.strip_prefix("PLAYLIST:") {
                let name = name.trim();
                if !name.is_empty() {
                    m.name = Some(name.to_string());
                }
            }
            continue;
        }
        let entry = if let Some(rest) = line
            .strip_prefix("file://")
            .or_else(|| line.strip_prefix("FILE://"))
        {
            // file:///C:/x → C:/x ; file:///home/x → /home/x
            let decoded = percent_decode(rest);
            let d = decoded.strip_prefix("localhost").unwrap_or(&decoded);
            let b = d.as_bytes();
            if b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' {
                d[1..].to_string()
            } else {
                d.to_string()
            }
        } else if line.contains("://") {
            continue; // flux réseau : ignoré
        } else {
            line.to_string()
        };
        let path = if looks_absolute(&entry) {
            entry
        } else if let Some(base) = base_dir {
            let rel = entry.replace(['\\', '/'], std::path::MAIN_SEPARATOR_STR);
            normalize(&base.join(rel)).to_string_lossy().into_owned()
        } else {
            entry
        };
        m.paths.push(path);
    }
    m
}

/// Écrit une playlist M3U8 (UTF-8, fins de ligne `\n`, chemins absolus).
pub fn write(name: &str, entries: &[M3uEntry]) -> String {
    let mut s = String::from("#EXTM3U\n");
    let name = name.replace(['\r', '\n'], " ");
    s.push_str(&format!("#PLAYLIST:{name}\n"));
    for e in entries {
        if e.duration_secs.is_some() || e.label.is_some() {
            let d = e.duration_secs.map_or(-1, i64::from);
            let label = e.label.as_deref().unwrap_or("").replace(['\r', '\n'], " ");
            s.push_str(&format!("#EXTINF:{d},{label}\n"));
        }
        s.push_str(&e.path);
        s.push('\n');
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_extended_m3u_with_bom_crlf_and_urls() {
        let text = "\u{feff}#EXTM3U\r\n#PLAYLIST: Soirée \r\n#EXTINF:215,Artiste - Titre\r\nC:\\Musique\\a.flac\r\n\r\n# commentaire\r\nfile:///C:/Mes%20Musiques/b%C3%A9.mp3\r\nfile:///home/q/c.ogg\r\nhttp://radio.example/stream\r\n/home/q/d.opus\r\n";
        let m = parse(text, None);
        assert_eq!(m.name.as_deref(), Some("Soirée"));
        assert_eq!(
            m.paths,
            vec![
                "C:\\Musique\\a.flac",
                "C:/Mes Musiques/bé.mp3",
                "/home/q/c.ogg",
                "/home/q/d.opus"
            ]
        );
    }

    #[test]
    fn relative_paths_are_resolved_against_the_playlist_folder() {
        let base = if cfg!(windows) {
            Path::new("C:\\Musique\\Listes")
        } else {
            Path::new("/musique/listes")
        };
        let m = parse("../Album/01.flac\nsous/02.mp3\n", Some(base));
        let expect = if cfg!(windows) {
            vec![
                "C:\\Musique\\Album\\01.flac",
                "C:\\Musique\\Listes\\sous\\02.mp3",
            ]
        } else {
            vec!["/musique/Album/01.flac", "/musique/listes/sous/02.mp3"]
        };
        assert_eq!(m.paths, expect);
    }

    #[test]
    fn write_then_parse_round_trips() {
        let entries = vec![
            M3uEntry {
                path: "C:\\M\\a b.flac".into(),
                duration_secs: Some(61),
                label: Some("X - Y".into()),
            },
            M3uEntry {
                path: "/m/c.mp3".into(),
                ..Default::default()
            },
        ];
        let text = write("Ma\nliste", &entries);
        assert!(text.starts_with("#EXTM3U\n#PLAYLIST:Ma liste\n#EXTINF:61,X - Y\n"));
        let m = parse(&text, None);
        assert_eq!(m.name.as_deref(), Some("Ma liste"));
        assert_eq!(m.paths, vec!["C:\\M\\a b.flac", "/m/c.mp3"]);
    }
}
