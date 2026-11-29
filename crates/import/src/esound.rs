//! Import des métadonnées d'**eSound** (lecteur basé sur YouTube / Deezer).
//!
//! eSound range ses morceaux téléchargés dans `eSound Music\tracks\<identifiant>.mp4`, sans
//! aucun tag : titre, artistes, album et playlists ne sont que dans sa base SQLite
//! (`eSound Music\sql-data\esound_main.db`) et ses miniatures dans `eSound Music\thumbs\`.
//! On lit ces fichiers **en lecture seule** : rien n'est jamais écrit chez eSound.
//!
//! Correspondance fichier → morceau : le nom du fichier est, selon l'origine du morceau, son
//! identifiant eSound (`songs.id`), l'identifiant de sa source (`source_id`, souvent une vidéo
//! YouTube) ou celui du fournisseur (`provider_id`). On essaie dans cet ordre.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::sqlite::{Database, SqliteError, Table, Value};

/// Métadonnées d'un fichier de `tracks\`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EsoundTrack {
    /// Nom du fichier dans le dossier `tracks` (ex. `-2Yoy-B0Obg.mp4`).
    pub file_name: String,
    pub title: String,
    /// Artistes, séparés par « , » (l'artiste principal en premier).
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    pub track_no: u16,
    pub year: u16,
    /// Miniature locale d'eSound (la plus grande disponible).
    pub cover: Option<PathBuf>,
}

/// Playlist eSound : noms de fichiers de `tracks\`, dans l'ordre.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EsoundPlaylist {
    pub name: String,
    pub files: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct EsoundData {
    /// Dossier `tracks` (les chemins des morceaux = ce dossier + `file_name`).
    pub tracks_dir: PathBuf,
    pub tracks: Vec<EsoundTrack>,
    pub playlists: Vec<EsoundPlaylist>,
    /// Fichiers en double : (fichier ignoré, fichier gardé). eSound stocke souvent le même
    /// morceau deux fois (une copie nommée par son identifiant eSound, une par l'identifiant
    /// YouTube) : on n'en montre qu'une, sans jamais toucher aux fichiers.
    pub duplicates: Vec<(String, String)>,
}

const DB: &str = "sql-data/esound_main.db";

/// Dossier racine d'eSound correspondant à `dir`, si `dir` est ce dossier ou son sous-dossier
/// `tracks`.
pub fn find_root(dir: &Path) -> Option<PathBuf> {
    let candidates = [
        Some(dir.to_path_buf()),
        if dir
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("tracks"))
        {
            dir.parent().map(Path::to_path_buf)
        } else {
            None
        },
    ];
    candidates
        .into_iter()
        .flatten()
        .find(|root| root.join(DB).is_file() && root.join("tracks").is_dir())
}

/// Accès aux colonnes d'une ligne par nom.
struct Cols<'a> {
    t: &'a Table,
    idx: HashMap<&'static str, usize>,
}

impl<'a> Cols<'a> {
    fn new(t: &'a Table, names: &[&'static str]) -> Cols<'a> {
        let idx = names
            .iter()
            .filter_map(|&n| t.col(n).map(|i| (n, i)))
            .collect();
        Cols { t, idx }
    }
    fn get<'r>(&self, row: &'r [Value], name: &str) -> &'r Value {
        static NULL: Value = Value::Null;
        self.idx
            .get(name)
            .and_then(|&i| row.get(i))
            .unwrap_or(&NULL)
    }
    fn text<'r>(&self, row: &'r [Value], name: &str) -> &'r str {
        self.get(row, name).as_str().map_or("", str::trim)
    }
    fn int(&self, row: &[Value], name: &str) -> Option<i64> {
        self.get(row, name).as_i64()
    }
    fn rows(&self) -> impl Iterator<Item = &'a Vec<Value>> + use<'a> {
        let t = self.t;
        let status = t.col("_status");
        t.rows.iter().filter(move |r| {
            // Les lignes marquées supprimées (synchronisation) sont ignorées.
            status
                .and_then(|i| r.get(i))
                .and_then(Value::as_str)
                .is_none_or(|s| s != "deleted")
        })
    }
}

/// Année d'une date en millisecondes Unix (calendrier grégorien proleptique).
fn year_from_ms(ms: i64) -> u16 {
    let days = ms.div_euclid(86_400_000);
    // Algorithme « civil_from_days » (H. Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    u16::try_from(y).unwrap_or(0)
}

fn first_non_empty<'s>(a: &'s str, b: &'s str) -> &'s str {
    if a.is_empty() { b } else { a }
}

/// Mots qui signalent un ajout de la vidéo plutôt qu'une partie du titre.
const NOISE: &[&str] = &[
    "official",
    "officiel",
    "audio",
    "video",
    "vidéo",
    "lyric",
    "paroles",
    "clip",
    "hq",
    "hd",
    "4k",
    "visualizer",
    "visualiser",
    "music video",
];

/// Découpe un titre de vidéo YouTube : retire les ajouts en fin de titre (« (Official
/// Audio) », « [Lyrics] »...) puis sépare « Artiste - Titre » s'il y a un tiret.
pub fn split_youtube_title(raw: &str) -> (Option<String>, String) {
    let mut t = raw.trim().to_string();
    loop {
        let trimmed = t.trim_end();
        let Some(close) = trimmed.chars().last().filter(|c| *c == ')' || *c == ']') else {
            break;
        };
        let open = if close == ')' { '(' } else { '[' };
        let Some(start) = trimmed.rfind(open) else {
            break;
        };
        let inner = trimmed[start + 1..trimmed.len() - 1].to_lowercase();
        if start == 0 || !NOISE.iter().any(|w| inner.contains(w)) {
            break;
        }
        t = trimmed[..start].trim_end().to_string();
    }
    for sep in [" - ", " – ", " — "] {
        if let Some((a, b)) = t.split_once(sep) {
            let (a, b) = (a.trim(), b.trim());
            if !a.is_empty() && !b.is_empty() {
                return (Some(a.to_string()), b.to_string());
            }
        }
    }
    (None, t)
}

/// Lit la base et les miniatures d'eSound situées dans `root`.
pub fn load(root: &Path) -> Result<EsoundData, SqliteError> {
    let db = Database::open(&root.join(DB))?;
    let songs_t = db.read_table("songs")?;
    let songs = Cols::new(
        &songs_t,
        &[
            "id",
            "source_id",
            "provider_id",
            "name",
            "display_name",
            "display_name_artist",
            "display_name_album",
            "display_name_album_artist",
            "album_id",
            "album_position",
            "released_at",
            "provider_type",
            "duration",
        ],
    );
    let authors_t = db.read_table("authors")?;
    let authors = Cols::new(&authors_t, &["id", "name", "display_name"]);
    let author_name: HashMap<&str, &str> = authors
        .rows()
        .map(|r| {
            (
                authors.text(r, "id"),
                first_non_empty(authors.text(r, "display_name"), authors.text(r, "name")),
            )
        })
        .collect();

    // Artistes de chaque morceau / album : principal d'abord, sans doublon.
    let collect_artists = |t: &Table, key: &'static str| -> HashMap<String, Vec<String>> {
        let c = Cols::new(t, &[key, "artist_id", "is_main"]);
        let mut by: HashMap<String, Vec<(bool, String)>> = HashMap::new();
        for r in c.rows() {
            if let Some(name) = author_name.get(c.text(r, "artist_id")) {
                // Chaînes « Artiste - Topic » générées par YouTube : on garde l'artiste.
                let name = name.strip_suffix(" - Topic").unwrap_or(name).trim();
                if !name.is_empty() {
                    by.entry(c.text(r, key).to_string())
                        .or_default()
                        .push((c.int(r, "is_main") == Some(1), name.to_string()));
                }
            }
        }
        by.into_iter()
            .map(|(k, mut v)| {
                v.sort_by_key(|(main, _)| !*main); // tri stable : principal d'abord
                let mut names: Vec<String> = Vec::new();
                for (_, n) in v {
                    if !names.contains(&n) {
                        names.push(n);
                    }
                }
                (k, names)
            })
            .collect()
    };
    let song_artists = db
        .read_table("song_authors")
        .map(|t| collect_artists(&t, "track_id"))
        .unwrap_or_default();
    let release_artists = db
        .read_table("release_authors")
        .map(|t| collect_artists(&t, "album_id"))
        .unwrap_or_default();

    let releases_t = db.read_table("releases").ok();
    let mut releases: HashMap<String, (String, u16)> = HashMap::new();
    if let Some(t) = &releases_t {
        let c = Cols::new(t, &["id", "name", "released_at"]);
        for r in c.rows() {
            let year = c.int(r, "released_at").map_or(0, year_from_ms);
            releases.insert(
                c.text(r, "id").to_string(),
                (c.text(r, "name").to_string(), year),
            );
        }
    }

    // Clé de fichier → ligne de `songs` (priorité : id, puis source_id, puis provider_id).
    let mut by_key: HashMap<&str, &Vec<Value>> = HashMap::new();
    for col in ["id", "source_id", "provider_id"] {
        for r in songs.rows() {
            let k = songs.text(r, col);
            if !k.is_empty() {
                by_key.entry(k).or_insert(r);
            }
        }
    }

    // Miniatures : une seule lecture du dossier.
    let thumbs_dir = root.join("thumbs");
    let thumbs: HashSet<String> = std::fs::read_dir(&thumbs_dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    let find_thumb = |keys: &[&str]| -> Option<PathBuf> {
        for suffix in ["_l", "", "_s", "_xs"] {
            for k in keys.iter().filter(|k| !k.is_empty()) {
                for ext in ["jpg", "png"] {
                    let name = format!("{k}{suffix}.{ext}");
                    if thumbs.contains(&name) {
                        return Some(thumbs_dir.join(name));
                    }
                }
            }
        }
        None
    };

    let tracks_dir = root.join("tracks");
    let mut files: Vec<(String, u64)> = std::fs::read_dir(&tracks_dir)?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| {
            let size = e.metadata().map_or(0, |m| m.len());
            (e.file_name().to_string_lossy().into_owned(), size)
        })
        .collect();
    files.sort();
    let stem_of = |f: &str| f.rsplit_once('.').map_or(f, |(s, _)| s).to_string();

    // Un seul fichier par morceau : le premier non vide (ordre alphabétique, stable).
    let mut file_of_song: HashMap<String, String> = HashMap::new();
    for (file, size) in &files {
        if let Some(r) = by_key.get(stem_of(file).as_str()) {
            let song_id = songs.text(r, "id").to_string();
            let kept_is_empty = file_of_song
                .get(&song_id)
                .and_then(|k| files.iter().find(|(f, _)| f == k))
                .is_some_and(|(_, s)| *s == 0);
            if !file_of_song.contains_key(&song_id) || (kept_is_empty && *size > 0) {
                file_of_song.insert(song_id, file.clone());
            }
        }
    }

    let mut tracks = Vec::new();
    let mut duplicates = Vec::new();
    // Pour chaque morceau gardé : (identifiant eSound, durée en secondes).
    let mut origin: Vec<(String, i64)> = Vec::new();
    for (file, _) in &files {
        let stem = stem_of(file);
        let Some(r) = by_key.get(stem.as_str()) else {
            continue;
        };
        let song_id = songs.text(r, "id");
        if let Some(kept) = file_of_song.get(song_id)
            && kept != file
        {
            duplicates.push((file.clone(), kept.clone()));
            continue;
        }
        let stem = stem.as_str();
        let title = first_non_empty(songs.text(r, "display_name"), songs.text(r, "name"));
        if title.is_empty() {
            continue;
        }
        let mut title = title.to_string();
        let mut artist = match songs.text(r, "display_name_artist") {
            "" => song_artists
                .get(song_id)
                .map(|v| v.join(", "))
                .unwrap_or_default(),
            a => a.to_string(),
        };
        // Vidéo YouTube (fournisseur 0) : l'« artiste » est la chaîne qui l'a publiée, et le
        // vrai artiste est souvent dans le titre (« Artiste - Titre (Official Audio) »).
        if songs.int(r, "provider_type") == Some(0)
            && songs.text(r, "display_name_artist").is_empty()
        {
            let (a, t) = split_youtube_title(&title);
            if let Some(a) = a {
                artist = a;
            }
            title = t;
        }
        let album_id = songs.text(r, "album_id");
        let release = releases.get(album_id);
        let album = match songs.text(r, "display_name_album") {
            "" => release.map(|(n, _)| n.clone()).unwrap_or_default(),
            a => a.to_string(),
        };
        let album_artist = match songs.text(r, "display_name_album_artist") {
            "" => release_artists
                .get(album_id)
                .and_then(|v| v.first().cloned())
                .unwrap_or_default(),
            a => a.to_string(),
        };
        let year = release
            .map(|(_, y)| *y)
            .filter(|y| *y > 0)
            .or_else(|| songs.int(r, "released_at").map(year_from_ms))
            .unwrap_or(0);
        let track_no = songs
            .int(r, "album_position")
            .and_then(|n| u16::try_from(n).ok())
            .unwrap_or(0);
        let cover = find_thumb(&[
            stem,
            song_id,
            songs.text(r, "source_id"),
            songs.text(r, "provider_id"),
        ]);
        origin.push((song_id.to_string(), songs.int(r, "duration").unwrap_or(0)));
        tracks.push(EsoundTrack {
            file_name: file.clone(),
            title,
            artist,
            album: if album.is_empty() {
                String::new()
            } else {
                album
            },
            album_artist,
            track_no,
            year,
            cover,
        });
    }

    // Second passage : le même morceau enregistré deux fois chez eSound sous deux identifiants
    // (par ex. une entrée Deezer et une entrée YouTube). Même titre, même artiste et même
    // durée à 3 s près → on n'en garde qu'un ; les playlists sont redirigées vers lui.
    let mut first: HashMap<(String, String), Vec<usize>> = HashMap::new();
    let mut drop = vec![false; tracks.len()];
    for i in 0..tracks.len() {
        let key = (
            tracks[i].title.to_lowercase(),
            tracks[i].artist.to_lowercase(),
        );
        let kept = first.entry(key).or_default();
        let dur = origin[i].1;
        let twin = kept
            .iter()
            .copied()
            .find(|&k| dur > 0 && origin[k].1 > 0 && (origin[k].1 - dur).abs() <= 3);
        match twin {
            Some(k) => {
                drop[i] = true;
                duplicates.push((tracks[i].file_name.clone(), tracks[k].file_name.clone()));
                file_of_song.insert(origin[i].0.clone(), tracks[k].file_name.clone());
            }
            None => kept.push(i),
        }
    }
    let mut i = 0;
    tracks.retain(|_| {
        i += 1;
        !drop[i - 1]
    });

    let playlists = read_playlists(&db, &file_of_song).unwrap_or_default();
    Ok(EsoundData {
        tracks_dir,
        tracks,
        playlists,
        duplicates,
    })
}

/// Playlists créées ou enregistrées par l'utilisateur (dont « Morceaux sauvegardés »).
fn read_playlists(
    db: &Database,
    file_of_song: &HashMap<String, String>,
) -> Result<Vec<EsoundPlaylist>, SqliteError> {
    let ct = db.read_table("collections")?;
    let c = Cols::new(&ct, &["id", "name", "user_created", "is_saved", "type"]);
    let it = db.read_table("collection_items")?;
    let ic = Cols::new(&it, &["playlist_id", "track_id", "position"]);
    let mut items: HashMap<&str, Vec<(i64, usize, &str)>> = HashMap::new();
    for (n, r) in ic.rows().enumerate() {
        items.entry(ic.text(r, "playlist_id")).or_default().push((
            ic.int(r, "position").unwrap_or(i64::MAX),
            n,
            ic.text(r, "track_id"),
        ));
    }
    let mut out = Vec::new();
    for r in c.rows() {
        let mine = c.int(r, "user_created") == Some(1) || c.int(r, "is_saved") == Some(1);
        // Types 0 à 2 : playlists de morceaux (les autres : épisodes, albums, artistes...).
        if !mine || !matches!(c.int(r, "type"), Some(0..=2)) {
            continue;
        }
        let Some(list) = items.get_mut(c.text(r, "id")) else {
            continue;
        };
        list.sort();
        let files: Vec<String> = list
            .iter()
            .filter_map(|(_, _, song)| file_of_song.get(*song).cloned())
            .collect();
        if !files.is_empty() {
            out.push(EsoundPlaylist {
                name: c.text(r, "name").to_string(),
                files,
            });
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn youtube_titles() {
        assert_eq!(
            split_youtube_title("Lana Del Rey - Summertime Sadness (Official Music Video)"),
            (Some("Lana Del Rey".into()), "Summertime Sadness".into())
        );
        assert_eq!(
            split_youtube_title("Maître Gims - Je te pardonne (pilule bleue) (Audio)"),
            (
                Some("Maître Gims".into()),
                "Je te pardonne (pilule bleue)".into()
            )
        );
        assert_eq!(
            split_youtube_title("Digital Bath"),
            (None, "Digital Bath".into())
        );
        assert_eq!(
            split_youtube_title("Syn Cole - Gizmo [NCS Release]"),
            (Some("Syn Cole".into()), "Gizmo [NCS Release]".into())
        );
    }

    #[test]
    fn years() {
        assert_eq!(year_from_ms(0), 1970);
        assert_eq!(year_from_ms(1_758_240_000_000), 2025);
        assert_eq!(year_from_ms(1_353_974_400_000), 2012);
        assert_eq!(year_from_ms(951_782_400_000), 2000); // 29 février 2000
    }
}
