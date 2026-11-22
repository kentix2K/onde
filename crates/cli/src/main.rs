//! `onde-cli` : lecteur en ligne de commande, pour tester et mesurer le moteur audio sans UI.
//!
//! ```text
//! onde-cli devices
//! onde-cli play [--device NOM] [--volume 0-100] <fichiers ou dossiers...>
//! onde-cli bench [--secs 30] [--stress THREADS] [--seeks N] <fichiers ou dossiers...>
//! ```

use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, select};
use onde_audio::{Command, Event, PlayState, Player};

mod libcmd;
mod selfmeasure;

const HELP: &str = "\
Commandes (puis Entrée) :
  p        pause / reprise          n  suivant        b  précédent
  f / r    +10 s / -10 s            s <secondes>      aller à une position
  v <0-100> volume                  + / -  volume ±10
  i        état actuel              d  liste des périphériques   d <nom>  changer
  q        quitter";

const EXTENSIONS: &[&str] = &[
    "mp3", "flac", "m4a", "mp4", "aac", "ogg", "oga", "opus", "wav", "aif", "aiff",
];

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let res = match args.first().map(String::as_str) {
        Some("devices") => {
            for name in onde_audio::output_device_names() {
                println!("{name}");
            }
            Ok(())
        }
        Some("play") => cmd_play(&args[1..]),
        Some("probe") => cmd_probe(&args[1..]),
        Some("speed") => cmd_speed(&args[1..]),
        Some("lib") => libcmd::run(&args[1..]),
        Some("bench") => cmd_bench(&args[1..]),
        _ => Err(
            "usage : onde-cli devices | play [--device NOM] [--volume 0-100] <fichiers...> | \
                  bench [--secs S] [--stress N] [--seeks N] <fichiers...>"
                .to_string(),
        ),
    };
    if let Err(e) = res {
        eprintln!("onde-cli : {e}");
        std::process::exit(1);
    }
}

/// Options `--cle valeur` + arguments positionnels.
fn split_args(args: &[String], keys: &[&str]) -> (Vec<(String, String)>, Vec<String>) {
    let mut opts = Vec::new();
    let mut rest = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if keys.contains(&args[i].as_str()) && i + 1 < args.len() {
            opts.push((args[i].clone(), args[i + 1].clone()));
            i += 2;
        } else {
            rest.push(args[i].clone());
            i += 1;
        }
    }
    (opts, rest)
}

fn opt<'a>(opts: &'a [(String, String)], key: &str) -> Option<&'a str> {
    opts.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

/// Fichiers audio passés en argument ; les dossiers sont parcourus récursivement (tri par nom).
fn collect_files(inputs: &[String]) -> Vec<PathBuf> {
    fn walk(p: &Path, out: &mut Vec<PathBuf>) {
        if p.is_dir() {
            let mut entries: Vec<PathBuf> = std::fs::read_dir(p)
                .map(|rd| rd.filter_map(|e| e.ok().map(|e| e.path())).collect())
                .unwrap_or_default();
            entries.sort();
            for e in entries {
                walk(&e, out);
            }
        } else if p
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| EXTENSIONS.contains(&e.to_lowercase().as_str()))
        {
            out.push(p.to_path_buf());
        }
    }
    let mut out = Vec::new();
    for i in inputs {
        walk(Path::new(i), &mut out);
    }
    out
}

fn fmt_time(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

fn print_event(e: &Event) {
    match e {
        Event::TrackStarted {
            index,
            path,
            duration_secs,
        } => println!(
            "▶ [{}] {} ({})",
            index + 1,
            path.file_name().map_or_else(
                || path.display().to_string(),
                |n| n.to_string_lossy().into_owned()
            ),
            duration_secs.map_or("durée inconnue".into(), fmt_time)
        ),
        Event::TrackFailed { index, path, error } => {
            println!("✗ [{}] {} ignoré : {error}", index + 1, path.display())
        }
        Event::EndOfQueue => println!("■ fin de la file"),
        Event::DeviceOpened {
            name,
            rate,
            channels,
            period_frames,
        } => println!(
            "♪ périphérique : {name} ({rate} Hz, {channels} canaux, blocs de {} trames)",
            period_frames.map_or("?".into(), |p| p.to_string())
        ),
        Event::DeviceError(m) => println!("! périphérique : {m}"),
        Event::Seeked {
            position_secs,
            latency_ms,
        } => {
            println!(
                "↷ {} (prêt en {latency_ms:.1} ms)",
                fmt_time(*position_secs)
            )
        }
    }
}

fn cmd_play(args: &[String]) -> Result<(), String> {
    let (opts, inputs) = split_args(args, &["--device", "--volume"]);
    let files = collect_files(&inputs);
    if files.is_empty() {
        return Err("aucun fichier audio trouvé".into());
    }
    let player = Player::new().map_err(|e| e.to_string())?;
    if let Some(d) = opt(&opts, "--device") {
        let _ = player.send(Command::SetDevice(Some(d.to_string())));
    }
    if let Some(v) = opt(&opts, "--volume").and_then(|v| v.parse::<f32>().ok()) {
        let _ = player.send(Command::SetVolume(v / 100.0));
    }
    println!("{} morceau(x) dans la file.\n{HELP}", files.len());
    player
        .send(Command::Load {
            queue: files,
            start: 0,
            start_secs: 0.0,
        })
        .map_err(|e| e.to_string())?;

    // Lecture du clavier sur un thread dédié (lecture bloquante, pas de polling).
    let (line_tx, line_rx) = crossbeam_channel::unbounded::<String>();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if line_tx.send(line).is_err() {
                break;
            }
        }
    });
    interactive_loop(&player, &line_rx);
    let st = player.status();
    println!("coupures audio détectées : {}", st.underruns);
    Ok(())
}

fn interactive_loop(player: &Player, lines: &Receiver<String>) {
    let events = player.events();
    loop {
        select! {
            recv(events) -> ev => match ev {
                Ok(e) => {
                    print_event(&e);
                    if e == Event::EndOfQueue {
                        return;
                    }
                }
                Err(_) => return,
            },
            recv(lines) -> line => {
                let Ok(line) = line else { return };
                let mut parts = line.split_whitespace();
                let cmd = parts.next().unwrap_or("");
                let arg = parts.collect::<Vec<_>>().join(" ");
                let vol = player.status().volume;
                let c = match cmd {
                    "p" => Some(Command::TogglePause),
                    "n" => Some(Command::Next),
                    "b" => Some(Command::Previous),
                    "f" => Some(Command::SeekBy(10.0)),
                    "r" => Some(Command::SeekBy(-10.0)),
                    "s" => arg.parse::<f64>().ok().map(Command::Seek),
                    "v" => arg.parse::<f32>().ok().map(|v| Command::SetVolume(v / 100.0)),
                    "+" => Some(Command::SetVolume((vol + 0.1).min(1.0))),
                    "-" => Some(Command::SetVolume((vol - 0.1).max(0.0))),
                    "d" if arg.is_empty() => {
                        for n in onde_audio::output_device_names() { println!("  {n}"); }
                        None
                    }
                    "d" => Some(Command::SetDevice(Some(arg.clone()))),
                    "i" => {
                        let st = player.status();
                        println!(
                            "{:?} — morceau {} — {} / {} — volume {:.0} % — coupures {} — {}",
                            st.state,
                            st.index.map_or("-".into(), |i| (i + 1).to_string()),
                            fmt_time(st.position_secs),
                            st.duration_secs.map_or("?".into(), fmt_time),
                            st.volume * 100.0,
                            st.underruns,
                            st.device.unwrap_or_default()
                        );
                        None
                    }
                    "q" => return,
                    "" => None,
                    _ => { println!("{HELP}"); None }
                };
                if let Some(c) = c {
                    let _ = player.send(c);
                }
            }
        }
    }
}

/// Vitesse de décodage pure (hors carte son) : × temps réel et % d'un cœur équivalent,
/// à la fréquence d'origine puis rééchantillonné à 48 kHz.
fn cmd_speed(inputs: &[String]) -> Result<(), String> {
    use onde_audio::{OutputFormat, Pipeline};
    for f in collect_files(inputs) {
        let native = onde_audio::TrackDecoder::open(&f)
            .map_err(|e| e.to_string())?
            .sample_rate;
        for rate in [native, 48_000] {
            if rate == native && rate == 48_000 && native != 48_000 {
                continue;
            }
            let mut p = Pipeline::new(OutputFormat { rate, channels: 2 });
            let mut ev = Vec::new();
            let t0 = Instant::now();
            let c0 = selfmeasure::cpu_time();
            p.load(vec![f.clone()], 0, 0.0, &mut ev);
            let mut samples = 0usize;
            while !p.is_finished() {
                p.fill(65_536, &mut ev);
                let n = p.pending().len();
                samples += n;
                p.consume(n);
            }
            let cpu = selfmeasure::cpu_time()
                .saturating_sub(c0)
                .as_secs_f64()
                .max(t0.elapsed().as_secs_f64());
            let audio = samples as f64 / 2.0 / f64::from(rate);
            println!(
                "{:<12} {} -> {} Hz : {:>6.0} × temps réel = {:.3} % d'un cœur en lecture",
                f.file_name()
                    .map_or(String::new(), |n| n.to_string_lossy().into_owned()),
                native,
                rate,
                audio / cpu,
                cpu / audio * 100.0
            );
            if rate == native && native == 48_000 {
                break;
            }
        }
    }
    Ok(())
}

/// Ouvre et décode le début de chaque fichier : vérifie qu'une bibliothèque est lisible.
fn cmd_probe(inputs: &[String]) -> Result<(), String> {
    let show_all = inputs.iter().any(|a| a == "--all");
    let files = collect_files(inputs);
    let t0 = Instant::now();
    let mut by_ext: std::collections::BTreeMap<String, (usize, usize)> = Default::default();
    let mut failures = Vec::new();
    for f in &files {
        let ext = f
            .extension()
            .map_or(String::new(), |e| e.to_string_lossy().to_lowercase());
        let entry = by_ext.entry(ext).or_default();
        let res = onde_audio::TrackDecoder::open(f).and_then(|mut d| {
            let mut buf = Vec::new();
            d.decode_next(&mut buf).map(|_| buf.len())
        });
        match res {
            Ok(n) if n > 0 => entry.0 += 1,
            Ok(_) => {
                entry.1 += 1;
                failures.push(format!("{} : aucun échantillon", f.display()));
            }
            Err(e) => {
                entry.1 += 1;
                failures.push(format!("{} : {e}", f.display()));
            }
        }
    }
    let secs = t0.elapsed().as_secs_f64();
    println!(
        "{} fichiers en {secs:.2} s ({:.0} fichiers/s)",
        files.len(),
        files.len() as f64 / secs.max(1e-9)
    );
    for (ext, (ok, ko)) in &by_ext {
        println!("  .{ext:<5} {ok:>6} lisibles  {ko:>4} illisibles");
    }
    let shown = if show_all { failures.len() } else { 30 };
    for f in failures.iter().take(shown) {
        println!("  ✗ {f}");
    }
    if failures.len() > shown {
        println!("  ... et {} autres", failures.len() - 30);
    }
    Ok(())
}

/// Mesures du moteur : CPU et RAM en lecture, latence de seek, coupures sous charge CPU.
fn cmd_bench(args: &[String]) -> Result<(), String> {
    let (opts, inputs) = split_args(
        args,
        &[
            "--secs", "--stress", "--seeks", "--volume", "--paused", "--eq",
        ],
    );
    let files = collect_files(&inputs);
    if files.is_empty() {
        return Err("aucun fichier audio trouvé".into());
    }
    let secs: f64 = opt(&opts, "--secs")
        .and_then(|v| v.parse().ok())
        .unwrap_or(30.0);
    let stress: usize = opt(&opts, "--stress")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let seeks: usize = opt(&opts, "--seeks")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);

    let volume: f32 = opt(&opts, "--volume")
        .and_then(|v| v.parse().ok())
        .unwrap_or(30.0);

    let player = Player::new().map_err(|e| e.to_string())?;
    let _ = player.send(Command::SetVolume(volume / 100.0));
    // `--eq Rock` : mesure avec un préréglage de l'égaliseur.
    if let Some(name) = opt(&opts, "--eq") {
        let (_, gains) = onde_audio::EQ_PRESETS
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .ok_or_else(|| format!("préréglage inconnu : {name}"))?;
        let _ = player.send(Command::SetEq(onde_audio::EqSettings {
            enabled: true,
            gains_db: *gains,
        }));
    }
    player
        .send(Command::Load {
            queue: files,
            start: 0,
            start_secs: 0.0,
        })
        .map_err(|e| e.to_string())?;
    // Laisse le moteur démarrer (ouverture du périphérique, premier remplissage).
    drain_events_for(&player, Duration::from_millis(500));
    // `--paused 1` : mesure en pause (le flux audio doit être suspendu : 0 % attendu).
    let paused = opt(&opts, "--paused").is_some_and(|v| v == "1");
    if paused {
        let _ = player.send(Command::Pause);
        drain_events_for(&player, Duration::from_millis(200));
    }

    // Charge CPU artificielle : des threads qui calculent sans arrêt pendant la mesure.
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let workers: Vec<_> = (0..stress)
        .map(|_| {
            let stop = stop.clone();
            std::thread::spawn(move || {
                let mut x = 0u64;
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    for i in 0..10_000u64 {
                        x = std::hint::black_box(
                            x.wrapping_mul(6364136223846793005).wrapping_add(i),
                        );
                    }
                }
                x
            })
        })
        .collect();

    let under0 = player.status().underruns;
    let cpu0 = selfmeasure::cpu_time();
    let t0 = Instant::now();
    let mut seek_lat = Vec::new();
    if seeks > 0 {
        // Seeks répartis régulièrement, à des positions variées dans le morceau.
        let interval = Duration::from_secs_f64(secs / seeks as f64);
        for k in 0..seeks {
            let target = 5.0 + (k * 37 % 120) as f64;
            let _ = player.send(Command::Seek(target));
            let deadline = Instant::now() + interval;
            while let Ok(e) = player
                .events()
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                if let Event::Seeked { latency_ms, .. } = e {
                    seek_lat.push(latency_ms);
                }
            }
        }
    } else {
        drain_events_for(&player, Duration::from_secs_f64(secs));
    }
    let wall = t0.elapsed().as_secs_f64();
    let cpu = selfmeasure::cpu_time().saturating_sub(cpu0).as_secs_f64();
    let mem = selfmeasure::private_ws_mb();
    let st = player.status();
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    for w in workers {
        let _ = w.join();
    }

    println!(
        "durée de mesure      : {wall:.1} s, état {:?}, périphérique {}",
        st.state,
        st.device.unwrap_or_default()
    );
    if stress == 0 {
        println!(
            "CPU du processus     : {:.3} % d'un cœur",
            cpu / wall * 100.0
        );
    } else {
        println!(
            "CPU                  : non significatif ({stress} threads de charge dans le processus)"
        );
    }
    println!("RAM (WS privé)       : {mem:.2} Mo");
    println!("coupures audio       : {}", st.underruns - under0);
    if !seek_lat.is_empty() {
        seek_lat.sort_by(f64::total_cmp);
        let p50 = seek_lat[seek_lat.len() / 2];
        let max = seek_lat[seek_lat.len() - 1];
        println!(
            "seek (moteur prêt)   : {} seeks, p50 {p50:.2} ms, max {max:.2} ms",
            seek_lat.len()
        );
    }
    if st.state != PlayState::Playing && !paused {
        println!("attention : la lecture n'était plus en cours à la fin de la mesure");
    }
    Ok(())
}

fn drain_events_for(player: &Player, d: Duration) {
    let deadline = Instant::now() + d;
    while let Ok(e) = player
        .events()
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
    {
        print_event(&e);
    }
}
