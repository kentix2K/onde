//! Affiche ce que l'import eSound retrouve (vérification manuelle) :
//! `cargo run --release -p onde-import --example esound_dump -- "<dossier eSound Music>"`

fn main() {
    let Some(dir) = std::env::args_os().nth(1) else {
        eprintln!("usage : esound_dump <dossier eSound Music ou son sous-dossier tracks>");
        std::process::exit(2);
    };
    let Some(root) = onde_import::esound::find_root(std::path::Path::new(&dir)) else {
        eprintln!("pas de base eSound ici");
        std::process::exit(1);
    };
    let t0 = std::time::Instant::now();
    match onde_import::esound::load(&root) {
        Ok(d) => {
            let ms = t0.elapsed().as_secs_f64() * 1000.0;
            let with_artist = d.tracks.iter().filter(|t| !t.artist.is_empty()).count();
            let with_album = d.tracks.iter().filter(|t| !t.album.is_empty()).count();
            let with_cover = d.tracks.iter().filter(|t| t.cover.is_some()).count();
            println!(
                "{} morceaux identifiés en {ms:.1} ms ({with_artist} avec artiste, {with_album} avec album, {with_cover} avec pochette)",
                d.tracks.len()
            );
            for t in d.tracks.iter().step_by(d.tracks.len().max(1) / 8 + 1) {
                println!(
                    "  {} → « {} » — {} — {} ({}) {:?}",
                    t.file_name,
                    t.title,
                    t.artist,
                    t.album,
                    t.year,
                    t.cover.as_ref().and_then(|c| c.file_name())
                );
            }
            let mut seen = std::collections::HashMap::new();
            for t in &d.tracks {
                *seen
                    .entry((t.title.to_lowercase(), t.artist.to_lowercase()))
                    .or_insert(0) += 1;
            }
            let same = seen.values().filter(|&&n| n > 1).count();
            println!(
                "{} doublons de fichiers ignorés ; {same} couples (titre, artiste) encore présents plusieurs fois",
                d.duplicates.len()
            );
            for ((ti, ar), n) in seen.iter().filter(|(_, n)| **n > 1).take(8) {
                println!("  ×{n} « {ti} » — {ar}");
            }
            println!("{} playlists :", d.playlists.len());
            for p in &d.playlists {
                println!("  {} : {} morceaux", p.name, p.files.len());
            }
        }
        Err(e) => {
            eprintln!("erreur : {e}");
            std::process::exit(1);
        }
    }
}
