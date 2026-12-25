//! Mise à jour de l'app sur iPhone : iOS déplace les données dans un nouveau dossier
//! (`/private/var/mobile/Containers/Data/Application/<identifiant>/`), dont l'identifiant
//! change à chaque installation. Les favoris, les playlists, les écoutes, le dernier morceau et
//! l'index sont rangés avec des chemins complets : sans correction, ils désigneraient l'ancien
//! dossier et sembleraient perdus.
//!
//! Au démarrage, avant de les lire, on remplace donc l'ancien début de chemin par le dossier
//! actuel. Les fichiers déjà à jour ne sont pas réécrits. Rien à faire sur PC.

use std::path::Path;

use onde_appdata::persist::write_atomic;
use onde_appdata::userdata::{favorites_file, plays_file};
use onde_core::PlayCounts;

const CONTAINERS: &str = "/var/mobile/Containers/Data/Application/";
/// Longueur d'un identifiant (`55BBCF3D-458E-415E-9BA6-82424A288989`).
const ID_LEN: usize = 36;

/// Position (début, fin) du premier dossier d'app iOS cité dans `text`.
fn find_home(text: &str) -> Option<(usize, usize)> {
    let at = text.find(CONTAINERS)?;
    let start = if text[..at].ends_with("/private") {
        at - "/private".len()
    } else {
        at
    };
    let id_at = at + CONTAINERS.len();
    let id = text.get(id_at..id_at + ID_LEN)?;
    let valid = id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-');
    let end = id_at + ID_LEN;
    (valid && text[end..].starts_with('/')).then_some((start, end))
}

/// `line` avec le dossier d'app `home`, si elle en cite un autre.
fn relocated(line: &str, home: &str) -> Option<String> {
    let (start, end) = find_home(line)?;
    (&line[start..end] != home).then(|| format!("{}{home}{}", &line[..start], &line[end..]))
}

/// Même chose pour chaque ligne d'un texte ; `None` si rien ne change.
fn relocated_text(text: &str, home: &str) -> Option<String> {
    let mut changed = false;
    let lines: Vec<String> = text
        .lines()
        .map(|l| match relocated(l, home) {
            Some(new) => {
                changed = true;
                new
            }
            None => l.to_string(),
        })
        .collect();
    changed.then(|| lines.join("\n") + "\n")
}

/// Écoutes : le même morceau peut y figurer sous plusieurs anciens dossiers ; ses écoutes
/// s'additionnent.
fn relocated_plays(text: &str, home: &str) -> Option<String> {
    let mut plays = PlayCounts::from_text(text);
    let moves: Vec<(String, String)> = plays
        .iter()
        .filter_map(|(path, _)| Some((path.to_string(), relocated(path, home)?)))
        .collect();
    for (old, new) in &moves {
        plays.merge_into(old, new);
    }
    (!moves.is_empty()).then(|| plays.to_text())
}

/// Index : l'ancien et le nouveau dossier ont la même longueur, on remplace les octets sur
/// place sans toucher à la structure du fichier (validée ensuite au chargement ; en cas de
/// souci, l'index est simplement reconstruit par le scan).
fn relocated_index(bytes: &[u8], home: &str) -> Option<Vec<u8>> {
    let needle = CONTAINERS.as_bytes();
    let mut out: Option<Vec<u8>> = None;
    let mut from = 0;
    while let Some(i) = bytes
        .get(from..)
        .and_then(|rest| rest.windows(needle.len()).position(|w| w == needle))
    {
        let at = from + i;
        from = at + needle.len();
        let start = if bytes[..at].ends_with(b"/private") {
            at - b"/private".len()
        } else {
            at
        };
        let end = from + ID_LEN;
        if end - start == home.len()
            && bytes
                .get(start..end)
                .is_some_and(|old| old != home.as_bytes())
        {
            out.get_or_insert_with(|| bytes.to_vec())[start..end].copy_from_slice(home.as_bytes());
        }
    }
    out
}

fn rewrite(path: &Path, change: impl FnOnce(&str) -> Option<String>) -> bool {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| change(&text))
        .is_some_and(|new| write_atomic(path, new.as_bytes()).is_ok())
}

/// Corrige les données de `data_dir` si l'app a changé de dossier. Renvoie le nombre de
/// fichiers corrigés. À appeler au démarrage, avant tout chargement.
pub fn run(data_dir: &Path) -> usize {
    let dir = data_dir.to_string_lossy();
    match find_home(&dir) {
        Some((start, end)) => run_for(data_dir, &dir[start..end]),
        None => 0,
    }
}

fn run_for(data_dir: &Path, home: &str) -> usize {
    let mut texts = vec![
        favorites_file(data_dir),
        data_dir.join("session.txt"),
        data_dir.join(crate::app::RECENT_SEARCHES),
    ];
    if let Ok(lists) = std::fs::read_dir(data_dir.join("playlists")) {
        texts.extend(
            lists
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "m3u8")),
        );
    }
    let mut done = texts
        .iter()
        .filter(|p| rewrite(p, |t| relocated_text(t, home)))
        .count();
    done += usize::from(rewrite(&plays_file(data_dir), |t| relocated_plays(t, home)));
    let index = data_dir.join("library.bin");
    if let Some(new) = std::fs::read(&index)
        .ok()
        .and_then(|b| relocated_index(&b, home))
        && write_atomic(&index, &new).is_ok()
    {
        done += 1;
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: &str =
        "/private/var/mobile/Containers/Data/Application/55BBCF3D-458E-415E-9BA6-82424A288989";
    const OLDER: &str =
        "/private/var/mobile/Containers/Data/Application/7C6178A8-B72D-4EFE-BBE1-3D3884A5BCF5";
    const NEW: &str =
        "/private/var/mobile/Containers/Data/Application/087D9583-6995-4533-AA77-80A1299576FF";

    #[test]
    fn lines_follow_the_new_folder() {
        let song = "/Library/Application Support/onde/music/ab.mp4";
        assert_eq!(
            relocated(&format!("track={OLD}{song}"), NEW),
            Some(format!("track={NEW}{song}"))
        );
        // Déjà à jour, commentaire, chemin de PC : rien à faire.
        assert_eq!(relocated(&format!("{NEW}{song}"), NEW), None);
        assert_eq!(relocated("#EXTM3U", NEW), None);
        assert_eq!(relocated("C:\\Musique\\a.mp3", NEW), None);
        assert_eq!(
            relocated_text(&format!("#EXTM3U\n{OLD}{song}\n"), NEW),
            Some(format!("#EXTM3U\n{NEW}{song}\n"))
        );
    }

    #[test]
    fn plays_of_the_same_song_add_up() {
        let text = format!("2\t10\t{OLD}/a.mp4\n3\t20\t{OLDER}/a.mp4\n1\t5\t{NEW}/a.mp4\n");
        assert_eq!(
            relocated_plays(&text, NEW),
            Some(format!("6\t20\t{NEW}/a.mp4\n"))
        );
    }

    #[test]
    fn whole_folder_is_relocated_once() {
        let dir = std::env::temp_dir().join(format!("onde-relocate-{}", std::process::id()));
        let _ = std::fs::create_dir_all(dir.join("playlists"));
        let list = dir.join("playlists").join("1.m3u8");
        let _ = std::fs::write(&list, format!("#EXTM3U\n{OLD}/a.mp4\n"));
        let _ = std::fs::write(
            favorites_file(&dir),
            format!("{OLD}/a.mp4\n{OLDER}/a.mp4\n"),
        );
        let _ = std::fs::write(dir.join("library.bin"), format!("\0\u{1}{OLD}/Documents\0"));
        assert_eq!(run_for(&dir, NEW), 3);
        assert_eq!(
            std::fs::read_to_string(&list).unwrap_or_default(),
            format!("#EXTM3U\n{NEW}/a.mp4\n")
        );
        assert_eq!(
            std::fs::read(dir.join("library.bin")).unwrap_or_default(),
            format!("\0\u{1}{NEW}/Documents\0").into_bytes()
        );
        assert_eq!(run_for(&dir, NEW), 0, "déjà fait");
        let _ = std::fs::remove_dir_all(&dir);
        // Sur PC, le dossier de données n'est pas celui d'une app iOS.
        assert_eq!(run(Path::new("C:/onde-data")), 0);
    }

    /// Sur une COPIE des données d'un vrai iPhone (`ONDE_RELOCATE_COPY=<dossier>`) : combien de
    /// favoris, d'écoutes et de morceaux de playlists l'index retrouve, avant et après.
    #[test]
    fn real_data_copy() {
        let Some(dir) = std::env::var_os("ONDE_RELOCATE_COPY") else {
            return;
        };
        let dir = Path::new(&dir);
        let count = |label: &str| {
            let Ok(lib) = onde_library::store::load(&dir.join("library.bin")) else {
                panic!("index illisible");
            };
            let known: std::collections::HashSet<String> = (0..lib.track_count())
                .filter_map(|id| lib.path(id as onde_library::TrackId))
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .collect();
            let mut files = vec![favorites_file(dir), plays_file(dir)];
            files.extend((1..=13).map(|i| dir.join("playlists").join(format!("{i}.m3u8"))));
            println!("{label} : {} morceaux", known.len());
            for f in files {
                let text = std::fs::read_to_string(&f).unwrap_or_default();
                let paths = text.lines().filter_map(|l| Some(&l[l.find('/')?..]));
                let (mut found, mut total) = (0, 0);
                for p in paths.filter(|p| p.contains(CONTAINERS)) {
                    total += 1;
                    found += usize::from(known.contains(p));
                }
                println!("  {:?} : {found} / {total}", f.file_name());
            }
        };
        count("avant");
        println!("{} fichiers corrigés", run_for(dir, NEW));
        count("après");
    }
}
