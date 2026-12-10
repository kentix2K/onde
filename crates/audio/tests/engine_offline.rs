//! Tests d'intégration du moteur **sans carte son** : décodage, gapless, seek, fichiers abîmés.
//! Les fichiers de test (1 s, 440 Hz à gauche, 660 Hz à droite) sont dans `tests/fixtures`,
//! générés par `tools/make-audio-fixtures.sh`.

// Fichier de test : un échec doit faire paniquer le test, y compris dans les fonctions d'aide.
#![allow(clippy::unwrap_used)]

use std::path::PathBuf;

use onde_audio::{OutputFormat, PipeEvent, Pipeline, TrackDecoder};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

/// Décode tout un fichier : (échantillons entrelacés, fréquence, canaux).
fn decode_all(name: &str) -> (Vec<f32>, u32, usize) {
    let mut d = TrackDecoder::open(&fixture(name)).unwrap();
    let mut out = Vec::new();
    while d.decode_next(&mut out).unwrap() {}
    (out, d.sample_rate, d.channels)
}

/// Lit un WAV de référence en f32.
fn read_wav(name: &str) -> (Vec<f32>, u32) {
    let mut r = hound::WavReader::open(fixture(name)).unwrap();
    let spec = r.spec();
    let v = match spec.sample_format {
        hound::SampleFormat::Float => r.samples::<f32>().map(|s| s.unwrap()).collect(),
        hound::SampleFormat::Int => r
            .samples::<i16>()
            .map(|s| s.unwrap() as f32 / 32768.0)
            .collect(),
    };
    (v, spec.sample_rate)
}

fn channel(v: &[f32], ch: usize, c: usize) -> Vec<f32> {
    v.chunks_exact(ch).map(|f| f[c]).collect()
}

/// Fréquence estimée par comptage des passages par zéro (montants).
fn freq(x: &[f32], rate: u32) -> f64 {
    let crossings = x.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
    crossings as f64 * f64::from(rate) / x.len() as f64
}

fn rms(x: &[f32]) -> f64 {
    (x.iter().map(|&s| f64::from(s) * f64::from(s)).sum::<f64>() / x.len().max(1) as f64).sqrt()
}

/// Rapport signal/bruit (dB) entre deux signaux de même longueur.
fn snr_db(reference: &[f32], test: &[f32]) -> f64 {
    let n = reference.len().min(test.len());
    let (mut sig, mut err) = (0.0f64, 0.0f64);
    for i in 0..n {
        sig += f64::from(reference[i]).powi(2);
        err += f64::from(reference[i] - test[i]).powi(2);
    }
    10.0 * (sig / err.max(1e-30)).log10()
}

/// Lit une file entière via le pipeline (comme le ferait la carte son), au format `fmt`.
fn play_offline(files: &[&str], fmt: OutputFormat) -> (Vec<f32>, Vec<PipeEvent>) {
    let mut p = Pipeline::new(fmt);
    let mut ev = Vec::new();
    p.load(files.iter().map(|f| fixture(f)).collect(), 0, 0.0, &mut ev);
    let mut out = Vec::new();
    while !p.is_finished() {
        p.fill(4096, &mut ev);
        let n = p.pending().len();
        out.extend_from_slice(p.pending());
        p.consume(n);
    }
    (out, ev)
}

#[test]
fn every_format_decodes_to_the_right_tone() {
    let lossless = ["tone.wav", "tone.flac", "tone.alac.m4a", "tone.aiff"];
    let lossy = ["tone.mp3", "tone.ogg", "tone.m4a", "tone.opus"];
    let (reference, _) = read_wav("tone.wav");
    for name in lossless.iter().chain(lossy.iter()) {
        let (pcm, rate, ch) = decode_all(name);
        assert_eq!(ch, 2, "{name} : canaux");
        let frames = pcm.len() / ch;
        let expected_rate = if *name == "tone.opus" { 48_000 } else { 44_100 };
        assert_eq!(rate, expected_rate, "{name} : fréquence");
        // Durée : exacte à 1 trame près, sauf AAC/M4A (symphonia ignore la liste d'édition
        // MP4 : amorce et remplissage de l'encodeur restent, ≈ +46 ms ici).
        let secs = frames as f64 / f64::from(rate);
        if *name == "tone.m4a" {
            assert!((secs - 1.0).abs() < 0.06, "{name} : durée {secs:.4} s");
        } else {
            assert!(
                (frames as i64 - i64::from(rate)).abs() <= 1,
                "{name} : {frames} trames au lieu de {rate}"
            );
        }
        // Mesures hors des bords (100 ms de chaque côté) pour ignorer amorces et fondus.
        let edge = rate as usize / 10;
        let core = &pcm[edge * 2..(frames - edge) * 2];
        let (l, r) = (channel(core, 2, 0), channel(core, 2, 1));
        let (fl, fr) = (freq(&l, rate), freq(&r, rate));
        assert!(
            (fl - 440.0).abs() < 5.0,
            "{name} : canal gauche à {fl:.1} Hz"
        );
        assert!(
            (fr - 660.0).abs() < 5.0,
            "{name} : canal droit à {fr:.1} Hz"
        );
        let level = rms(&l);
        assert!(
            (level - 0.3536).abs() < 0.03,
            "{name} : niveau RMS {level:.4}"
        );
        if lossless.contains(name) {
            assert_eq!(pcm.len(), reference.len(), "{name} : longueur exacte");
            assert!(
                pcm == reference,
                "{name} : doit être identique au WAV, bit à bit"
            );
        }
        println!(
            "{name:<16} {frames:>6} trames, {rate} Hz, gauche {fl:.1} Hz, droite {fr:.1} Hz, RMS {level:.4}"
        );
    }
}

#[test]
fn opus_matches_ffmpeg_reference() {
    let (ours, rate, ch) = decode_all("tone.opus");
    let (reference, ref_rate) = read_wav("tone_opus_ref.wav");
    assert_eq!(rate, ref_rate);
    assert_eq!(ch, 2);
    println!(
        "opus : nous {} échantillons, ffmpeg {}",
        ours.len(),
        reference.len()
    );
    assert_eq!(
        ours.len(),
        reference.len(),
        "même longueur que libopus (pré-skip appliqué)"
    );
    let snr = snr_db(&reference, &ours);
    println!("opus : SNR vs libopus (ffmpeg) = {snr:.1} dB");
    assert!(
        snr > 60.0,
        "décodage Opus trop éloigné de la référence : {snr:.1} dB"
    );
}

#[test]
fn gapless_lossless_is_bit_exact() {
    let (out, ev) = play_offline(
        &["gapless_a.flac", "gapless_b.flac"],
        OutputFormat {
            rate: 44_100,
            channels: 2,
        },
    );
    let (full, _) = read_wav("gapless_full.wav");
    assert_eq!(
        out.len(),
        full.len(),
        "aucune trame ajoutée ni perdue à la jonction"
    );
    assert!(
        out == full,
        "la jonction A→B doit être identique au fichier continu"
    );
    let starts: Vec<_> = ev
        .iter()
        .filter(|e| matches!(e, PipeEvent::TrackStart { .. }))
        .collect();
    assert_eq!(starts.len(), 2);
    if let PipeEvent::TrackStart { at_frame, .. } = starts[1] {
        assert_eq!(
            *at_frame,
            (0.7371f64 * 44_100.0).round() as u64,
            "repère du 2e morceau"
        );
    }
}

#[test]
fn gapless_mp3_keeps_exact_length_and_continuity() {
    let (out, _) = play_offline(
        &["gapless_a.mp3", "gapless_b.mp3"],
        OutputFormat {
            rate: 44_100,
            channels: 2,
        },
    );
    let (full, _) = read_wav("gapless_full.wav");
    let diff = out.len() as i64 / 2 - full.len() as i64 / 2;
    println!(
        "mp3 gapless : {} trames (référence {}), écart {diff}",
        out.len() / 2,
        full.len() / 2
    );
    assert!(
        diff.abs() <= 1,
        "la jonction MP3 ajoute ou perd {diff} trames"
    );
    // Autour de la jonction (± 50 ms), le signal doit rester fidèle au continu.
    let cut = (0.7371f64 * 44_100.0) as usize * 2;
    let w = 2205 * 2;
    let snr = snr_db(&full[cut - w..cut + w], &out[cut - w..cut + w]);
    println!("mp3 gapless : SNR autour de la jonction = {snr:.1} dB");
    assert!(snr > 20.0, "discontinuité à la jonction MP3 : {snr:.1} dB");
}

#[test]
fn gapless_with_resampling_has_no_hole() {
    let fmt = OutputFormat {
        rate: 48_000,
        channels: 2,
    };
    let (out, _) = play_offline(&["gapless_a.flac", "gapless_b.flac"], fmt);
    let frames = out.len() / 2;
    let a = (0.7371f64 * 44_100.0).round();
    let expected = (a * 48_000.0 / 44_100.0).ceil() + ((88_200.0 - a) * 48_000.0 / 44_100.0).ceil();
    assert!(
        (frames as f64 - expected).abs() <= 1.0,
        "{frames} trames au lieu de {expected}"
    );
    // Pas de saut à la jonction : la plus grande variation d'un échantillon au suivant y reste
    // du même ordre que dans le reste du signal.
    let l = channel(&out, 2, 0);
    let cut = (a * 48_000.0 / 44_100.0) as usize;
    let step = |range: std::ops::Range<usize>| {
        l[range]
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0f32, f32::max)
    };
    let at_cut = step(cut - 64..cut + 64);
    let elsewhere = step(4800..cut - 4800);
    println!("rééchantillonnage : saut max à la jonction {at_cut:.4}, ailleurs {elsewhere:.4}");
    assert!(at_cut < elsewhere * 1.5, "saut audible à la jonction");
}

#[test]
fn seek_is_sample_accurate_on_flac_and_close_on_mp3() {
    let (reference, _) = read_wav("tone.wav");
    let target = 22_050usize; // 0,5 s
    let mut d = TrackDecoder::open(&fixture("tone.flac")).unwrap();
    let pos = d.seek(0.5).unwrap();
    assert!((pos - 0.5).abs() < 1e-6, "position annoncée {pos}");
    let mut out = Vec::new();
    while out.len() < 2048 && d.decode_next(&mut out).unwrap() {}
    assert_eq!(
        &out[..2048],
        &reference[target * 2..target * 2 + 2048],
        "FLAC : seek exact à l'échantillon"
    );

    let mut d = TrackDecoder::open(&fixture("tone.mp3")).unwrap();
    d.seek(0.5).unwrap();
    let mut out = Vec::new();
    while out.len() < 8820 && d.decode_next(&mut out).unwrap() {}
    let snr = snr_db(&reference[target * 2..target * 2 + 8820], &out[..8820]);
    println!("mp3 : SNR après seek à 0,5 s = {snr:.1} dB");
    assert!(snr > 20.0, "MP3 : seek imprécis ({snr:.1} dB)");
}

#[test]
fn broken_files_are_skipped_without_crash() {
    let dir = std::env::temp_dir().join(format!("onde-audio-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let empty = dir.join("vide.mp3");
    let garbage = dir.join("pas-audio.ogg");
    let truncated = dir.join("tronque.flac");
    std::fs::write(&empty, b"").unwrap();
    std::fs::write(&garbage, b"ceci n'est pas un fichier audio").unwrap();
    let flac = std::fs::read(fixture("tone.flac")).unwrap();
    std::fs::write(&truncated, &flac[..flac.len() / 3]).unwrap();

    assert!(TrackDecoder::open(&empty).is_err());
    assert!(TrackDecoder::open(&garbage).is_err());
    // Un fichier tronqué se lit jusqu'où il peut, puis s'arrête proprement.
    let mut d = TrackDecoder::open(&truncated).unwrap();
    let mut out = Vec::new();
    while let Ok(true) = d.decode_next(&mut out) {}
    assert!(!out.is_empty() && out.len() < 88_200);

    // Dans une file : les fichiers illisibles sont sautés, le suivant est joué.
    let mut p = Pipeline::new(OutputFormat {
        rate: 44_100,
        channels: 2,
    });
    let mut ev = Vec::new();
    p.load(vec![empty, garbage, fixture("tone.flac")], 0, 0.0, &mut ev);
    let errors = ev
        .iter()
        .filter(|e| matches!(e, PipeEvent::TrackError { .. }))
        .count();
    assert_eq!(errors, 2);
    assert!(
        ev.iter()
            .any(|e| matches!(e, PipeEvent::TrackStart { index: 2, .. }))
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Régression : un fichier qui s'ouvre mais dont le décodage échoue en cours de route
/// (fichier tronqué), au milieu d'une file avec rééchantillonnage. Le moteur doit jouer
/// toute la fin du morceau précédent puis enchaîner : chaque début de morceau annoncé doit
/// tomber dans ce qui a réellement été produit (sinon le moteur reste muet « en lecture »).
#[test]
fn decode_error_midway_keeps_the_queue_going() {
    let fmt = OutputFormat {
        rate: 48_000,
        channels: 2,
    };
    // Fichier cassé en dernier : la fin du morceau précédent doit être jouée en entier, et
    // rien ne doit être annoncé au-delà de ce qui a été produit.
    let (out, ev) = play_offline(&["tone.flac", "broken_midway.m4a"], fmt);
    let produced = (out.len() / 2) as u64;
    for e in &ev {
        match e {
            PipeEvent::TrackStart {
                index, at_frame, ..
            } => assert!(
                *at_frame <= produced,
                "début du morceau {index} annoncé à la trame {at_frame}, jamais produite ({produced})"
            ),
            PipeEvent::EndOfQueue { at_frame } => assert_eq!(*at_frame, produced),
            _ => {}
        }
    }
    assert!(produced >= 48_000 - 64, "{produced} trames seulement");
    // Fichier cassé au milieu : le suivant est joué.
    let (out, ev) = play_offline(
        &["tone.flac", "broken_midway.m4a", "tone.flac"],
        OutputFormat {
            rate: 48_000,
            channels: 2,
        },
    );
    let produced = (out.len() / 2) as u64;
    let starts: Vec<(usize, u64)> = ev
        .iter()
        .filter_map(|e| match e {
            PipeEvent::TrackStart {
                index, at_frame, ..
            } => Some((*index, *at_frame)),
            _ => None,
        })
        .collect();
    assert!(
        starts.iter().any(|&(i, _)| i == 2),
        "le morceau après le fichier cassé doit démarrer : {ev:?}"
    );
    for (i, at) in &starts {
        assert!(
            *at <= produced,
            "début du morceau {i} annoncé à la trame {at}, jamais produite ({produced})"
        );
    }
    // Deux morceaux d'une seconde à 48 kHz, plus ce qui a pu être lu du fichier cassé.
    assert!(produced >= 2 * 48_000 - 64, "{produced} trames seulement");
}

/// Si tous les morceaux qui suivaient étaient illisibles, l'appli peut encore donner la suite.
#[test]
fn upcoming_can_be_replaced_after_skipped_failures() {
    let dir = std::env::temp_dir().join(format!("onde-audio-up-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let garbage = dir.join("pas-audio.mp3");
    std::fs::write(&garbage, b"rien").unwrap();
    let mut p = Pipeline::new(OutputFormat {
        rate: 44_100,
        channels: 2,
    });
    let mut ev = Vec::new();
    p.load(vec![fixture("tone.flac"), garbage], 0, 0.0, &mut ev);
    let mut out = Vec::new();
    while !p.is_finished() {
        p.fill(4096, &mut ev);
        let n = p.pending().len();
        out.extend_from_slice(p.pending());
        p.consume(n);
    }
    assert!(ev.iter().any(|e| matches!(e, PipeEvent::EndOfQueue { .. })));
    // Le fichier illisible a été sauté : l'appli donne le morceau d'après.
    assert!(p.set_upcoming(0, vec![fixture("tone.wav")]));
    while !p.is_finished() {
        p.fill(4096, &mut ev);
        let n = p.pending().len();
        out.extend_from_slice(p.pending());
        p.consume(n);
    }
    assert!(
        ev.iter()
            .any(|e| matches!(e, PipeEvent::TrackStart { index: 1, .. }))
    );
    assert_eq!(out.len(), 2 * 44_100 * 2);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn channel_mapping_mono_and_surround_devices() {
    // Sortie mono : moyenne de G et D ; sortie 6 canaux : G, D puis 4 silences.
    let (mono, _) = play_offline(
        &["tone.wav"],
        OutputFormat {
            rate: 44_100,
            channels: 1,
        },
    );
    assert_eq!(mono.len(), 44_100);
    let (six, _) = play_offline(
        &["tone.wav"],
        OutputFormat {
            rate: 44_100,
            channels: 6,
        },
    );
    assert_eq!(six.len(), 44_100 * 6);
    assert!(
        six.as_chunks::<6>()
            .0
            .iter()
            .all(|f| f[2..].iter().all(|&s| s == 0.0))
    );
}

#[test]
fn upcoming_tracks_can_be_replaced_without_interrupting() {
    let mut p = Pipeline::new(OutputFormat {
        rate: 44_100,
        channels: 2,
    });
    let mut ev = Vec::new();
    p.load(
        vec![fixture("tone.flac"), fixture("tone.mp3")],
        0,
        0.0,
        &mut ev,
    );
    // Le 2e morceau n'est pas encore ouvert : on le remplace par deux autres.
    assert!(p.set_upcoming(0, vec![fixture("tone.ogg"), fixture("tone.wav")]));
    let mut out = Vec::new();
    while !p.is_finished() {
        p.fill(4096, &mut ev);
        let n = p.pending().len();
        out.extend_from_slice(p.pending());
        p.consume(n);
    }
    let started: Vec<usize> = ev
        .iter()
        .filter_map(|e| {
            if let PipeEvent::TrackStart { index, .. } = e {
                Some(*index)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(started, vec![0, 1, 2]);
    assert_eq!(p.queue()[1], fixture("tone.ogg"));
    assert_eq!(
        out.len(),
        3 * 44_100 * 2,
        "trois morceaux d'une seconde, rien de perdu"
    );
    // Une fois le suivant ouvert, le remplacement est refusé.
    assert!(!p.set_upcoming(0, vec![]));
}

#[test]
fn speed_changes_length_and_pitch_together() {
    // Nightcore (×1,25) : plus court et plus aigu ; daycore (×0,8) : plus long et plus grave.
    let fmt = OutputFormat {
        rate: 48_000,
        channels: 2,
    };
    for (speed, name) in [(1.25, "tone.flac"), (0.8, "tone.mp3"), (1.25, "tone.wav")] {
        let mut p = Pipeline::new(fmt);
        p.set_speed(speed);
        let mut ev = Vec::new();
        p.load(vec![fixture(name)], 0, 0.0, &mut ev);
        let mut out = Vec::new();
        while !p.is_finished() {
            p.fill(4096, &mut ev);
            let n = p.pending().len();
            out.extend_from_slice(p.pending());
            p.consume(n);
        }
        let frames = out.len() / 2;
        let expected = 48_000.0 / speed;
        assert!(
            (frames as f64 - expected).abs() < expected * 0.03,
            "{name} ×{speed} : {frames} trames, attendu ~{expected}"
        );
        let left = channel(&out, 2, 0);
        let mid = &left[left.len() / 4..left.len() * 3 / 4];
        let f = freq(mid, 48_000);
        assert!(
            (f - 440.0 * speed).abs() < 440.0 * speed * 0.03,
            "{name} ×{speed} : {f} Hz, attendu ~{}",
            440.0 * speed
        );
        // La vitesse réelle est annoncée avec le début du morceau (pour la position).
        assert!(ev.iter().any(|e| matches!(e,
            PipeEvent::TrackStart { speed: s, .. } if (s - speed).abs() < 0.01)));
    }
}
