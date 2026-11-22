//! Tests d'intégration de la bibliothèque : scan incrémental, persistance, recherche, tris,
//! pochettes. Les fichiers audio viennent des fixtures du moteur audio, copiées dans un
//! dossier temporaire (les originaux ne sont jamais modifiés).

// Fichier de test : un échec doit faire paniquer le test, y compris dans les fonctions d'aide.
#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};

use lofty::config::WriteOptions;
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::tag::{Accessor, ItemKey, Tag, TagExt};
use onde_library::index::{TrackInput, TrackMeta};
use onde_library::{
    Library, LibraryBuilder, ScanOptions, Searcher, TrackSort, covers, scan, store,
};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../audio/tests/fixtures")
        .join(name)
}

/// Dossier temporaire propre à chaque test.
fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("onde-lib-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Copie une fixture et écrit ses tags.
fn make_track(
    dir: &Path,
    src: &str,
    name: &str,
    title: &str,
    artist: &str,
    album: &str,
    track: u32,
) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let dst = dir.join(name);
    std::fs::copy(fixture(src), &dst).unwrap();
    let tagged = lofty::read_from_path(&dst).unwrap();
    let mut tag = Tag::new(tagged.primary_tag_type());
    tag.set_title(title.into());
    tag.set_artist(artist.into());
    tag.set_album(album.into());
    tag.insert_text(ItemKey::AlbumArtist, artist.into());
    tag.set_track(track);
    tag.save_to_path(&dst, WriteOptions::default()).unwrap();
    dst
}

#[test]
fn incremental_scan_detects_added_modified_removed_and_broken_files() {
    let root = temp_dir("scan");
    let a = root.join("Daft Punk/Discovery");
    let b = root.join("Air/Moon Safari");
    make_track(
        &a,
        "tone.flac",
        "01.flac",
        "One More Time",
        "Daft Punk",
        "Discovery",
        1,
    );
    make_track(
        &a,
        "tone.mp3",
        "02.mp3",
        "Aerodynamic",
        "Daft Punk",
        "Discovery",
        2,
    );
    let to_modify = make_track(
        &b,
        "tone.ogg",
        "01.ogg",
        "La femme d'argent",
        "Air",
        "Moon Safari",
        1,
    );
    let to_delete = make_track(
        &b,
        "tone.opus",
        "02.opus",
        "Sexy Boy",
        "Air",
        "Moon Safari",
        2,
    );
    std::fs::write(b.join("cassé.mp3"), b"pas un mp3").unwrap();

    let opts = ScanOptions::default();
    let roots = vec![root.clone()];
    let (lib1, s1) = scan(&Library::default(), &roots, &opts);
    assert_eq!((s1.files, s1.added, s1.failed.len()), (5, 4, 1), "{s1:?}");
    assert_eq!(lib1.track_count(), 4);
    assert_eq!(lib1.album_count(), 2);
    assert_eq!(lib1.artist_count(), 2);

    // Rescan sans changement : rien n'est relu.
    let (lib2, s2) = scan(&lib1, &roots, &opts);
    assert_eq!(
        (s2.unchanged, s2.added, s2.modified, s2.removed),
        (4, 0, 0, 0),
        "{s2:?}"
    );
    assert_eq!(
        lib2.tracks(),
        lib1.tracks(),
        "index identique après un rescan sans changement"
    );

    // Modification (tag réécrit), ajout, suppression.
    std::thread::sleep(std::time::Duration::from_millis(20));
    let mut tagged = lofty::read_from_path(&to_modify).unwrap();
    if let Some(t) = tagged.primary_tag_mut() {
        t.set_title("La Femme d'Argent (remaster)".into());
    }
    tagged
        .save_to_path(&to_modify, WriteOptions::default())
        .unwrap();
    std::fs::remove_file(&to_delete).unwrap();
    make_track(
        &a,
        "tone.wav",
        "03.wav",
        "Digital Love",
        "Daft Punk",
        "Discovery",
        3,
    );

    let (lib3, s3) = scan(&lib2, &roots, &opts);
    assert_eq!(
        (s3.unchanged, s3.added, s3.modified, s3.removed),
        (2, 1, 1, 1),
        "{s3:?}"
    );
    let titles: Vec<&str> = lib3.tracks().iter().map(|t| lib3.str(t.title)).collect();
    assert!(titles.contains(&"La Femme d'Argent (remaster)"));
    assert!(!titles.contains(&"Sexy Boy"));
    // La date d'ajout d'un fichier modifié est conservée.
    let before = lib2
        .tracks()
        .iter()
        .find(|t| lib2.str(t.file_name) == "01.ogg")
        .unwrap()
        .added_at;
    let after = lib3
        .tracks()
        .iter()
        .find(|t| lib3.str(t.file_name) == "01.ogg")
        .unwrap()
        .added_at;
    assert_eq!(before, after);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn untagged_files_get_their_file_name_as_title() {
    let root = temp_dir("untagged");
    std::fs::copy(fixture("tone.m4a"), root.join("dQw4w9WgXcQ.m4a")).unwrap();
    let (lib, s) = scan(
        &Library::default(),
        std::slice::from_ref(&root),
        &ScanOptions::default(),
    );
    assert_eq!(s.added, 1);
    let t = &lib.tracks()[0];
    assert_eq!(lib.str(t.title), "dQw4w9WgXcQ");
    assert!(t.flags & onde_library::model::flags::TITLE_FROM_FILENAME != 0);
    assert!(
        t.duration_ms > 900 && t.duration_ms < 1200,
        "durée {}",
        t.duration_ms
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn external_metadata_fills_untagged_files_only_and_is_reversible() {
    use onde_library::model::flags;
    use onde_library::{ExternalMeta, Overlay};
    use std::sync::Arc;
    let root = temp_dir("overlay");
    let bare = root.join("dQw4w9WgXcQ.m4a");
    std::fs::copy(fixture("tone.m4a"), &bare).unwrap();
    let tagged = make_track(
        &root,
        "tone.flac",
        "t.flac",
        "Vrai titre",
        "Vrai artiste",
        "Album",
        1,
    );
    let cover = root.join("thumb.jpg");
    let mut ov = Overlay::new();
    let meta = |t: &str| ExternalMeta {
        title: t.into(),
        artist: "Rick Astley".into(),
        cover: Some(cover.clone()),
        ..Default::default()
    };
    ov.insert(bare.clone(), meta("Never Gonna Give You Up"));
    ov.insert(tagged.clone(), meta("ne doit pas gagner"));
    let opts = ScanOptions {
        overlay: Some(Arc::new(ov)),
        ..Default::default()
    };
    let (lib, _) = scan(&Library::default(), std::slice::from_ref(&root), &opts);
    let find = |lib: &Library, title: &str| {
        lib.tracks()
            .iter()
            .position(|t| lib.str(t.title) == title)
            .map(|i| i as u32)
    };
    let id = find(&lib, "Never Gonna Give You Up").unwrap();
    let t = lib.track(id).unwrap();
    assert_eq!(lib.str(t.artist), "Rick Astley");
    assert!(t.flags & flags::EXTERNAL_META != 0);
    assert!(t.flags & flags::TITLE_FROM_FILENAME == 0);
    // Les vrais tags gardent la priorité.
    assert!(find(&lib, "Vrai titre").is_some());
    // Pochette externe attachée à l'album, durée prise du fichier.
    let album = lib.album(t.album).unwrap();
    assert_eq!(lib.str(album.cover_file), "thumb.jpg");
    assert!(t.duration_ms > 900);

    // Rescan sans source : on garde l'enrichissement ; source qui ne connaît plus le fichier :
    // on revient au nom du fichier.
    let (lib2, s2) = scan(&lib, std::slice::from_ref(&root), &ScanOptions::default());
    assert_eq!(s2.unchanged, 2);
    assert!(find(&lib2, "Never Gonna Give You Up").is_some());
    let empty = ScanOptions {
        overlay: Some(Arc::new(Overlay::new())),
        ..Default::default()
    };
    let (lib3, s3) = scan(&lib2, std::slice::from_ref(&root), &empty);
    assert_eq!(s3.modified, 1);
    assert!(find(&lib3, "dQw4w9WgXcQ").is_some());

    // Doublon signalé par la source : pas indexé, et le fichier reste sur le disque.
    let copy = root.join("copie.m4a");
    std::fs::copy(&bare, &copy).unwrap();
    let mut ov = Overlay::new();
    ov.hide(copy.clone(), bare.clone());
    let hide = ScanOptions {
        overlay: Some(Arc::new(ov)),
        ..Default::default()
    };
    let (lib4, s4) = scan(&lib3, std::slice::from_ref(&root), &hide);
    assert_eq!(s4.hidden, 1);
    assert_eq!(lib4.track_count(), 2);
    assert!(copy.exists());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn snapshot_roundtrip_and_corruption_is_detected() {
    let lib = synthetic(2000);
    let dir = temp_dir("store");
    let path = dir.join("library.bin");
    store::save(&lib, &path).unwrap();
    let back = store::load(&path).unwrap();
    assert_eq!(back, lib, "l'index rechargé doit être identique");

    // Fichier abîmé : erreur propre, jamais de plantage.
    let mut bytes = std::fs::read(&path).unwrap();
    let n = bytes.len();
    bytes.truncate(n / 2);
    std::fs::write(&path, &bytes).unwrap();
    assert!(store::load(&path).is_err());
    std::fs::write(&path, b"ONDELIB\0\x63\0\0\0\0\0\0\0").unwrap();
    assert!(store::load(&path).is_err(), "version inconnue refusée");
    std::fs::write(&path, b"n'importe quoi").unwrap();
    assert!(store::load(&path).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Petite bibliothèque construite à la main.
fn tiny() -> Library {
    let mut b = LibraryBuilder::new();
    let rows: &[(&str, &str, &str, u16, u16)] = &[
        ("Yesterday", "The Beatles", "Help!", 1, 13),
        ("Help!", "The Beatles", "Help!", 1, 1),
        ("One More Time", "Daft Punk", "Discovery", 1, 1),
        ("Digital Love", "Daft Punk", "Discovery", 1, 3),
        ("Été indien", "Joe Dassin", "Joe Dassin", 1, 1),
        ("Karma Police", "Radiohead", "OK Computer", 1, 6),
        ("Airbag", "Radiohead", "OK Computer", 1, 1),
        ("Abbey Track", "ABBA", "Arrival", 2, 1),
        ("Abbey Track 0", "ABBA", "Arrival", 1, 9),
    ];
    for (i, (title, artist, album, disc, track)) in rows.iter().enumerate() {
        let meta = TrackMeta {
            title: (*title).into(),
            artist: (*artist).into(),
            album_artist: (*artist).into(),
            album: (*album).into(),
            disc_no: *disc,
            track_no: *track,
            duration_ms: 1000 * (i as u32 + 1),
            ..Default::default()
        };
        b.add_track(&TrackInput {
            folder: &format!("C:/music/{artist}/{album}"),
            file_name: &format!("{i}.flac"),
            size: 1,
            mtime_ns: 1,
            added_at: i as u32,
            meta: meta.as_ref(),
            cover: None,
        });
    }
    b.finish()
}

fn titles(lib: &Library, ids: &[u32]) -> Vec<String> {
    ids.iter()
        .map(|&i| lib.str(lib.track(i).unwrap().title).to_string())
        .collect()
}

#[test]
fn search_is_fuzzy_accent_insensitive_and_typo_tolerant() {
    let lib = tiny();
    let mut s = Searcher::new();
    let r = s.search(&lib, "dft pnk");
    assert_eq!(titles(&lib, &r.tracks).len(), 2, "lettres manquantes");
    // En fuzzy, « ete » trouve aussi « Yesterday » (y-E-s-T-E-rday) : on exige seulement
    // que la correspondance au début d'un mot, sans tenir compte des accents, passe en tête.
    let r = s.search(&lib, "ete");
    assert_eq!(
        titles(&lib, &r.tracks).first().map(String::as_str),
        Some("Été indien"),
        "sans accents"
    );
    let r = s.search(&lib, "beatels");
    assert!(r.used_typos);
    assert_eq!(r.tracks.len(), 2, "faute de frappe (lettres inversées)");
    let r = s.search(&lib, "radiohed karma");
    assert_eq!(
        titles(&lib, &r.tracks),
        ["Karma Police"],
        "plusieurs mots, plusieurs champs"
    );
    let r = s.search(&lib, "zzzzqqq");
    assert!(r.tracks.is_empty());
}

#[test]
fn narrowing_gives_the_same_results_as_a_fresh_search() {
    let lib = synthetic(5000);
    let mut typing = Searcher::new();
    let query = "midnight echo";
    let mut last = Vec::new();
    for n in 1..=query.len() {
        last = typing.search(&lib, &query[..n]).tracks;
    }
    let fresh = Searcher::new().search(&lib, query).tracks;
    let mut a = last.clone();
    let mut b = fresh.clone();
    a.sort_unstable();
    b.sort_unstable();
    assert_eq!(a, b);
    assert!(!fresh.is_empty());
}

#[test]
fn sorts_ignore_articles_case_and_follow_disc_track_order() {
    let lib = tiny();
    // Par artiste : « The Beatles » est rangé à B, après ABBA.
    let by_artist: Vec<String> = lib
        .sorted(TrackSort::Artist)
        .iter()
        .map(|&i| lib.str(lib.track(i).unwrap().artist).to_string())
        .collect();
    let first_beatles = by_artist.iter().position(|a| a == "The Beatles").unwrap();
    let first_daft = by_artist.iter().position(|a| a == "Daft Punk").unwrap();
    assert_eq!(by_artist[0], "ABBA");
    assert!(first_beatles < first_daft, "{by_artist:?}");
    // Album : disque 1 avant disque 2, puis numéro de piste.
    let arrival = lib
        .albums_by_title()
        .iter()
        .copied()
        .find(|&a| lib.str(lib.album(a).unwrap().title) == "Arrival")
        .unwrap();
    assert_eq!(
        titles(&lib, lib.album_tracks(arrival)),
        ["Abbey Track 0", "Abbey Track"]
    );
    let ok = lib
        .albums_by_title()
        .iter()
        .copied()
        .find(|&a| lib.str(lib.album(a).unwrap().title) == "OK Computer")
        .unwrap();
    assert_eq!(
        titles(&lib, lib.album_tracks(ok)),
        ["Airbag", "Karma Police"]
    );
    // Durée croissante.
    let d: Vec<u32> = lib
        .sorted(TrackSort::Duration)
        .iter()
        .map(|&i| lib.track(i).unwrap().duration_ms)
        .collect();
    assert!(d.windows(2).all(|w| w[0] <= w[1]));
}

#[test]
fn folder_cover_thumbnails_are_generated_and_cache_is_capped() {
    let root = temp_dir("covers");
    let album = root.join("Artist/Album");
    make_track(&album, "tone.flac", "01.flac", "A", "Artist", "Album", 1);
    // Pochette 600×400 (non carrée) : la miniature doit être recadrée en carré.
    let (w, h) = (600u16, 400u16);
    let px: Vec<u8> = (0..u32::from(w) * u32::from(h))
        .flat_map(|i| [(i % 251) as u8, 80, 160])
        .collect();
    jpeg_encoder::Encoder::new_file(album.join("cover.jpg"), 90)
        .unwrap()
        .encode(&px, w, h, jpeg_encoder::ColorType::Rgb)
        .unwrap();
    let (lib, _) = scan(
        &Library::default(),
        std::slice::from_ref(&root),
        &ScanOptions::default(),
    );
    let cache = root.join("_cache");
    let st = covers::generate_all(&lib, &cache, 2, None);
    assert_eq!(
        (st.albums_with_cover, st.generated, st.failed),
        (1, 1, 0),
        "{st:?}"
    );
    let again = covers::generate_all(&lib, &cache, 2, None);
    assert_eq!(again.already_cached, 1, "deuxième passe : rien à refaire");

    // Cache mémoire plafonné à une seule miniature de 256 px (196 608 octets).
    let mut c = covers::CoverCache::new(cache.clone(), 256 * 256 * 3);
    let big = c.get(&lib, 0, 256).unwrap();
    assert_eq!(
        (big.width, big.height, big.pixels.len()),
        (256, 256, 256 * 256 * 3)
    );
    let small = c.get(&lib, 0, 64).unwrap();
    assert_eq!(small.width, 64);
    assert!(
        c.used_bytes() <= 256 * 256 * 3,
        "plafond respecté : {}",
        c.used_bytes()
    );
    c.clear();
    assert_eq!((c.len(), c.used_bytes()), (0, 0));
    let _ = std::fs::remove_dir_all(&root);
}

/// Bibliothèque synthétique (pour les tests de volume).
fn synthetic(n: usize) -> Library {
    onde_library::index::synthetic(n)
}

#[test]
fn multi_disc_albums_inherit_the_cover_of_the_album_folder() {
    let root = temp_dir("discs");
    let album = root.join("Artist/Double Album");
    make_track(
        &album.join("CD 1"),
        "tone.flac",
        "01.flac",
        "A",
        "Artist",
        "Double Album",
        1,
    );
    make_track(
        &album.join("CD 2"),
        "tone.flac",
        "01.flac",
        "B",
        "Artist",
        "Double Album",
        1,
    );
    let px: Vec<u8> = vec![120; 64 * 64 * 3];
    jpeg_encoder::Encoder::new_file(album.join("folder.jpg"), 90)
        .unwrap()
        .encode(&px, 64, 64, jpeg_encoder::ColorType::Rgb)
        .unwrap();
    let (lib, _) = scan(
        &Library::default(),
        std::slice::from_ref(&root),
        &ScanOptions::default(),
    );
    assert_eq!(lib.album_count(), 1);
    let src = covers::cover_source(&lib, 0).unwrap();
    assert_eq!(src, covers::CoverSource::File(album.join("folder.jpg")));
    let _ = std::fs::remove_dir_all(&root);
}
