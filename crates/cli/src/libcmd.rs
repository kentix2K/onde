//! Sous-commandes `onde-cli lib ...` : scan, mesures et vérifications de la bibliothèque.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use onde_library::{Library, ScanOptions, Searcher, TrackSort, covers, scan, store};

use crate::selfmeasure;

const USAGE: &str = "\
onde-cli lib scan <dossiers...> [--db F] [--covers DOSSIER] [--threads N] [--while-playing FICHIER]
onde-cli lib bench [--db F] [--runs N]
onde-cli lib synth --count N [--db F]
onde-cli lib verify --manifest FICHIER [--db F]
onde-cli lib search \"requête\" [--db F]
onde-cli lib export [--db F]";

const DEFAULT_DB: &str = "target/onde-library.bin";

pub fn run(args: &[String]) -> Result<(), String> {
    let (opts, rest) = crate::split_args(
        args,
        &[
            "--db",
            "--covers",
            "--threads",
            "--while-playing",
            "--runs",
            "--count",
            "--manifest",
        ],
    );
    let db = PathBuf::from(crate::opt(&opts, "--db").unwrap_or(DEFAULT_DB));
    match rest.first().map(String::as_str) {
        Some("scan") => cmd_scan(&rest[1..], &opts, &db),
        Some("bench") => cmd_bench(&opts, &db),
        Some("synth") => {
            let n: usize = crate::opt(&opts, "--count")
                .and_then(|v| v.parse().ok())
                .unwrap_or(100_000);
            let t0 = Instant::now();
            let lib = onde_library::index::synthetic(n);
            let gen_ms = t0.elapsed().as_secs_f64() * 1000.0;
            let bytes = store::save(&lib, &db).map_err(|e| e.to_string())?;
            println!(
                "{} morceaux synthétiques, {} albums, {} artistes ; construction {gen_ms:.0} ms ; {} ({:.1} Mo)",
                lib.track_count(),
                lib.album_count(),
                lib.artist_count(),
                db.display(),
                bytes as f64 / 1_048_576.0
            );
            Ok(())
        }
        Some("verify") => cmd_verify(&opts, &db),
        Some("export") => cmd_export(&db),
        Some("search") => {
            let lib = store::load(&db).map_err(|e| e.to_string())?;
            let q = rest.get(1).cloned().unwrap_or_default();
            let t0 = Instant::now();
            let r = Searcher::new().search(&lib, &q);
            println!(
                "{} résultats en {:.2} ms{}",
                r.tracks.len(),
                t0.elapsed().as_secs_f64() * 1000.0,
                if r.used_typos {
                    " (avec fautes de frappe)"
                } else {
                    ""
                }
            );
            for &id in r.tracks.iter().take(15) {
                if let Some(t) = lib.track(id) {
                    let album = lib.album(t.album).map_or("", |a| lib.str(a.title));
                    println!("  {} — {} — {}", lib.str(t.title), lib.str(t.artist), album);
                }
            }
            Ok(())
        }
        _ => Err(USAGE.into()),
    }
}

fn cmd_scan(roots: &[String], opts: &[(String, String)], db: &Path) -> Result<(), String> {
    if roots.is_empty() {
        return Err(USAGE.into());
    }
    let roots: Vec<PathBuf> = roots.iter().map(PathBuf::from).collect();
    let t_load = Instant::now();
    let previous = match store::load(db) {
        Ok(l) => {
            println!(
                "index précédent : {} morceaux (chargé en {:.1} ms)",
                l.track_count(),
                t_load.elapsed().as_secs_f64() * 1000.0
            );
            l
        }
        Err(_) => {
            println!("pas d'index précédent : scan complet");
            Library::default()
        }
    };

    // Lecture audio simultanée : vérifie que le scan ne provoque pas de coupure.
    let player = match crate::opt(opts, "--while-playing") {
        Some(f) => {
            let p = onde_audio::Player::new().map_err(|e| e.to_string())?;
            let _ = p.send(onde_audio::Command::SetVolume(0.05));
            let _ = p.send(onde_audio::Command::Load {
                queue: vec![PathBuf::from(f)],
                start: 0,
                start_secs: 0.0,
            });
            std::thread::sleep(Duration::from_millis(500));
            Some(p)
        }
        None => None,
    };
    let under0 = player.as_ref().map_or(0, |p| p.status().underruns);

    let threads: usize = crate::opt(opts, "--threads")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let scan_opts = ScanOptions {
        threads,
        ..ScanOptions::default()
    };
    let (lib, st) = scan(&previous, &roots, &scan_opts);
    let t_save = Instant::now();
    let bytes = store::save(&lib, db).map_err(|e| e.to_string())?;
    let save_ms = t_save.elapsed().as_secs_f64() * 1000.0;

    let read = st.added + st.modified;
    println!(
        "{} fichiers audio : {} inchangés, {} nouveaux, {} modifiés, {} supprimés, {} illisibles",
        st.files,
        st.unchanged,
        st.added,
        st.modified,
        st.removed,
        st.failed.len()
    );
    println!(
        "durées : parcours {:.0} ms, tags {:.0} ms ({:.0} fichiers/s), construction {:.0} ms, total {:.0} ms ; sauvegarde {save_ms:.0} ms ({:.2} Mo)",
        st.walk_ms,
        st.tags_ms,
        if st.tags_ms > 0.0 {
            read as f64 / (st.tags_ms / 1000.0)
        } else {
            0.0
        },
        st.build_ms,
        st.total_ms,
        bytes as f64 / 1_048_576.0
    );
    println!(
        "débit global : {:.0} fichiers/s ; index : {} morceaux, {} albums, {} artistes",
        st.files as f64 / (st.total_ms / 1000.0).max(1e-9),
        lib.track_count(),
        lib.album_count(),
        lib.artist_count()
    );
    for (p, e) in st.failed.iter().take(10) {
        println!("  ✗ {} : {e}", p.display());
    }
    if let Some(dir) = crate::opt(opts, "--covers") {
        let threads = std::thread::available_parallelism()
            .map_or(4, |n| n.get())
            .min(8);
        let cs = covers::generate_all(&lib, Path::new(dir), threads, None);
        println!(
            "pochettes : {} albums avec pochette, {} générées, {} déjà en cache, {} échecs, {:.0} ms",
            cs.albums_with_cover, cs.generated, cs.already_cached, cs.failed, cs.ms
        );
    }
    if let Some(p) = player {
        println!(
            "coupures audio pendant le scan : {}",
            p.status().underruns - under0
        );
    }
    Ok(())
}

fn pct(v: &mut [f64], p: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(f64::total_cmp);
    v[((v.len() - 1) as f64 * p).round() as usize]
}

fn cmd_bench(opts: &[(String, String)], db: &Path) -> Result<(), String> {
    let runs: usize = crate::opt(opts, "--runs")
        .and_then(|v| v.parse().ok())
        .unwrap_or(10);
    let ram_before = selfmeasure::private_ws_mb();
    let mut loads = Vec::new();
    let mut lib = Library::default();
    for _ in 0..runs.max(1) {
        let t0 = Instant::now();
        lib = store::load(db).map_err(|e| e.to_string())?;
        loads.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    let ram_after = selfmeasure::private_ws_mb();
    let file_mb = std::fs::metadata(db).map_or(0.0, |m| m.len() as f64 / 1_048_576.0);
    println!(
        "index : {} morceaux, {} albums, {} artistes ; fichier {file_mb:.2} Mo",
        lib.track_count(),
        lib.album_count(),
        lib.artist_count()
    );
    println!(
        "chargement ({} fois) : p50 {:.2} ms, max {:.2} ms",
        loads.len(),
        pct(&mut loads.clone(), 0.5),
        pct(&mut loads, 1.0)
    );
    println!(
        "RAM de l'index : {:.2} Mo (données) ; WS privé du processus {ram_before:.2} → {ram_after:.2} Mo",
        lib.heap_bytes() as f64 / 1_048_576.0
    );

    // Recherche « à chaque frappe » : on tape des noms d'albums et d'artistes réels de
    // l'index, une lettre à la fois.
    let mut queries: Vec<String> = Vec::new();
    let albums = lib.albums_by_title();
    for k in 0..20 {
        if let Some(&a) = albums.get(k * albums.len() / 20)
            && let Some(rec) = lib.album(a)
        {
            queries.push(lib.str(rec.title).to_lowercase());
        }
    }
    let artists = lib.artists_by_name();
    for k in 0..10 {
        if let Some(&a) = artists.get(k * artists.len() / 10) {
            queries.push(lib.str(lib.artists()[a as usize].name).to_lowercase());
        }
    }
    // Un seul `Searcher`, comme dans l'appli. Son index de vocabulaire (fautes de frappe) est
    // construit une fois ; on mesure ce coût à part.
    let mut s = Searcher::new();
    let t_vocab = Instant::now();
    s.prepare(&lib);
    println!(
        "index de vocabulaire (fautes de frappe) : construit en {:.1} ms, {:.2} Mo",
        t_vocab.elapsed().as_secs_f64() * 1000.0,
        s.vocabulary_bytes() as f64 / 1_048_576.0
    );
    let mut keystrokes = Vec::new();
    for q in &queries {
        // Champ de recherche effacé entre deux requêtes.
        let _ = s.search(&lib, "");
        let chars: Vec<char> = q.chars().collect();
        for n in 1..=chars.len() {
            let partial: String = chars[..n].iter().collect();
            let t0 = Instant::now();
            let r = s.search(&lib, &partial);
            keystrokes.push(t0.elapsed().as_secs_f64() * 1000.0);
            std::hint::black_box(r);
        }
    }
    let first_letter: Vec<f64> = {
        let mut v = Vec::new();
        for q in &queries {
            let c: String = q.chars().take(1).collect();
            let _ = s.search(&lib, "");
            let t0 = Instant::now();
            std::hint::black_box(s.search(&lib, &c));
            v.push(t0.elapsed().as_secs_f64() * 1000.0);
        }
        v
    };
    println!(
        "recherche par frappe ({} frappes, {} requêtes) : p50 {:.2} ms, p99 {:.2} ms, max {:.2} ms ; 1re lettre seule : p50 {:.2} ms, max {:.2} ms",
        keystrokes.len(),
        queries.len(),
        pct(&mut keystrokes.clone(), 0.5),
        pct(&mut keystrokes.clone(), 0.99),
        pct(&mut keystrokes, 1.0),
        pct(&mut first_letter.clone(), 0.5),
        pct(&mut first_letter.clone(), 1.0)
    );

    // Fautes de frappe : on inverse deux lettres d'un mot de 5+ lettres.
    let mut typo_times = Vec::new();
    let mut found = 0;
    let mut total = 0;
    for q in &queries {
        let Some(word) = q
            .split_whitespace()
            .find(|w| w.chars().count() >= 5 && w.is_ascii())
        else {
            continue;
        };
        let mut b: Vec<char> = word.chars().collect();
        b.swap(1, 2);
        let typo: String = b.into_iter().collect();
        let _ = s.search(&lib, "");
        let t0 = Instant::now();
        let r = s.search(&lib, &typo);
        typo_times.push(t0.elapsed().as_secs_f64() * 1000.0);
        total += 1;
        let hit = r.tracks.iter().any(|&id| {
            lib.track(id).is_some_and(|t| {
                let album = lib.album(t.album).map_or("", |a| lib.str(a.title));
                [lib.str(t.title), lib.str(t.artist), album]
                    .iter()
                    .any(|f| f.to_lowercase().contains(word))
            })
        });
        if hit {
            found += 1;
        }
    }
    println!(
        "fautes de frappe ({total} requêtes) : {found}/{total} retrouvées ; p50 {:.2} ms, max {:.2} ms",
        pct(&mut typo_times.clone(), 0.5),
        pct(&mut typo_times, 1.0)
    );
    let t0 = Instant::now();
    let n = lib.sorted(TrackSort::Artist).len();
    println!(
        "accès à un tri précalculé ({n} entrées) : {:.3} ms",
        t0.elapsed().as_secs_f64() * 1000.0
    );
    Ok(())
}

/// Compare les tags lus par le scanner au manifeste du générateur de bibliothèque de test.
fn cmd_verify(opts: &[(String, String)], db: &Path) -> Result<(), String> {
    let manifest = crate::opt(opts, "--manifest").ok_or("--manifest obligatoire")?;
    let lib = store::load(db).map_err(|e| e.to_string())?;
    let base = Path::new(manifest).parent().unwrap_or(Path::new("."));
    let text = std::fs::read_to_string(manifest).map_err(|e| e.to_string())?;
    let mut by_path = std::collections::HashMap::new();
    for id in 0..lib.track_count() as u32 {
        if let Some(p) = lib.path(id) {
            by_path.insert(p.to_string_lossy().replace('\\', "/").to_lowercase(), id);
        }
    }
    let (mut ok, mut missing, mut wrong) = (0, 0, Vec::new());
    for line in text.lines().skip(1) {
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() < 12 {
            continue;
        }
        let full = base
            .join(f[0])
            .to_string_lossy()
            .replace('\\', "/")
            .to_lowercase();
        let Some(&id) = by_path.get(&full) else {
            missing += 1;
            continue;
        };
        let Some(t) = lib.track(id) else { continue };
        let album = lib.album(t.album).map_or("", |a| lib.str(a.title));
        let got = [
            lib.str(t.title).to_string(),
            lib.str(t.artist).to_string(),
            lib.str(t.album_artist).to_string(),
            album.to_string(),
            t.disc_no.to_string(),
            t.track_no.to_string(),
            t.year.to_string(),
            lib.str(t.genre).to_string(),
        ];
        let want = [f[1], f[2], f[3], f[4], f[5], f[6], f[8], f[9]];
        if got.iter().zip(want.iter()).all(|(g, w)| g == w) {
            ok += 1;
        } else {
            wrong.push(format!("{} : lu {:?}, attendu {:?}", f[0], got, want));
        }
    }
    println!(
        "manifeste : {ok} morceaux conformes, {} différents, {missing} absents de l'index",
        wrong.len()
    );
    for w in wrong.iter().take(10) {
        println!("  ✗ {w}");
    }
    Ok(())
}

/// Liste des morceaux en texte (`durée_ms  titre  artiste  album  chemin`, séparés par des
/// tabulations), pour les outils de développement (`tools/fetch-lyrics.py`).
fn cmd_export(db: &Path) -> Result<(), String> {
    use std::io::Write;
    let lib = store::load(db).map_err(|e| e.to_string())?;
    let clean = |s: &str| s.replace(['\t', '\n', '\r'], " ");
    let out = std::io::stdout();
    let mut out = std::io::BufWriter::new(out.lock());
    for id in 0..lib.track_count() as u32 {
        let (Some(t), Some(path)) = (lib.track(id), lib.path(id)) else {
            continue;
        };
        let album = lib.album(t.album).map_or("", |a| lib.str(a.title));
        writeln!(
            out,
            "{}\t{}\t{}\t{}\t{}",
            t.duration_ms,
            clean(lib.str(t.title)),
            clean(lib.str(t.artist)),
            clean(album),
            path.to_string_lossy()
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}
