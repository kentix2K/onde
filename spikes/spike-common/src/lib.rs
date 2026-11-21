//! Code partagé par les spikes UI de la phase 0 (jetable, hors produit final).
//!
//! - [`Library`] : une bibliothèque synthétique compacte (IDs `u32`, chaînes internées),
//!   identique pour tous les toolkits, pour que la comparaison soit honnête.
//! - [`BenchArgs`] / [`FrameRecorder`] : le protocole de mesure commun avec `tools/bench`.
//!
//! Protocole (lignes écrites sur stdout, lues par `tools/bench`) :
//! - `READY` : la première frame est dessinée (sert à mesurer le démarrage à froid) ;
//! - `FRAMES {json}` : statistiques de frames à la fin d'un défilement automatique.

use std::io::Write;
use std::time::{Duration, Instant};

/// Hauteur d'une ligne de la liste, en pixels logiques (identique dans tous les spikes).
pub const ROW_HEIGHT: f32 = 28.0;
/// Taille de fenêtre commune, en pixels logiques.
pub const WINDOW_WIDTH: f32 = 1280.0;
pub const WINDOW_HEIGHT: f32 = 800.0;

/// Une ligne de la liste : uniquement des indices dans les tables de chaînes internées.
/// 16 octets par morceau, quelle que soit la longueur des titres.
#[derive(Clone, Copy, Debug)]
pub struct Row {
    pub title: u32,
    pub artist: u32,
    pub album: u32,
    pub duration_secs: u32,
}

/// Bibliothèque synthétique : chaque chaîne distincte n'existe qu'une fois en mémoire.
pub struct Library {
    pub rows: Vec<Row>,
    pub titles: Vec<String>,
    pub artists: Vec<String>,
    pub albums: Vec<String>,
}

/// Générateur pseudo-aléatoire minimal (xorshift64*) : déterministe, sans dépendance.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}

const WORDS: &[&str] = &[
    "Midnight", "Echo", "Silver", "River", "Neon", "Ghost", "Velvet", "Thunder", "Paper", "Ocean",
    "Crystal", "Shadow", "Golden", "Electric", "Winter", "Summer", "Broken", "Wild", "Hollow",
    "Amber", "Northern", "Lights", "Heart", "Dream", "Fire", "Rain", "City", "Road", "Sky", "Star",
    "Mirror", "Garden", "Signal", "Static", "Horizon", "Desert", "Orbit", "Pulse", "Cascade",
    "Lumière", "Été", "Rêve", "Café", "Mélodie", "Nuit", "Ville", "Étoile", "Océan",
];

fn phrase(rng: &mut Rng, min_words: u64, max_words: u64) -> String {
    let n = min_words + rng.below(max_words - min_words + 1);
    let mut s = String::new();
    for i in 0..n {
        if i > 0 {
            s.push(' ');
        }
        s.push_str(WORDS[rng.below(WORDS.len() as u64) as usize]);
    }
    s
}

impl Library {
    /// Génère `n` morceaux de façon déterministe : ~n/40 artistes, ~n/12 albums.
    pub fn synthetic(n: usize) -> Self {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let n_artists = (n / 40).max(1);
        let n_albums = (n / 12).max(1);
        let artists: Vec<String> = (0..n_artists)
            .map(|i| format!("{} {}", phrase(&mut rng, 1, 2), i))
            .collect();
        let albums: Vec<String> = (0..n_albums)
            .map(|i| format!("{} ({})", phrase(&mut rng, 1, 3), 1970 + i % 55))
            .collect();
        let mut titles = Vec::with_capacity(n);
        let mut rows = Vec::with_capacity(n);
        for i in 0..n {
            titles.push(format!("{} #{}", phrase(&mut rng, 1, 4), i));
            let album = rng.below(n_albums as u64) as u32;
            rows.push(Row {
                title: i as u32,
                // L'artiste dépend de l'album, comme dans une vraie bibliothèque.
                artist: (album as usize % n_artists) as u32,
                album,
                duration_secs: 90 + rng.below(420) as u32,
            });
        }
        Library {
            rows,
            titles,
            artists,
            albums,
        }
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn title(&self, r: &Row) -> &str {
        self.titles.get(r.title as usize).map_or("", String::as_str)
    }
    pub fn artist(&self, r: &Row) -> &str {
        self.artists
            .get(r.artist as usize)
            .map_or("", String::as_str)
    }
    pub fn album(&self, r: &Row) -> &str {
        self.albums.get(r.album as usize).map_or("", String::as_str)
    }
}

/// Formate une durée en `m:ss`.
pub fn format_duration(secs: u32) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// Arguments communs : `--rows N`, `--bench-scroll SECONDES`, `--speed PX_PAR_S`.
#[derive(Clone, Debug)]
pub struct BenchArgs {
    pub rows: usize,
    /// Si présent : défilement automatique pendant cette durée, puis retour au repos.
    pub bench_scroll: Option<Duration>,
    /// Vitesse du défilement automatique, en pixels logiques par seconde.
    pub speed: f32,
    /// Taille de fenêtre (logique). Surchargeable par `ONDE_SPIKE_SIZE=LxH` (ex. `1920x1040`).
    pub width: f32,
    pub height: f32,
}

impl BenchArgs {
    pub fn from_env() -> Self {
        let mut a = BenchArgs {
            rows: 10_000,
            bench_scroll: None,
            speed: 24_000.0,
            width: WINDOW_WIDTH,
            height: WINDOW_HEIGHT,
        };
        if let Some((w, h)) = std::env::var("ONDE_SPIKE_SIZE")
            .ok()
            .and_then(|v| {
                v.split_once('x')
                    .map(|(w, h)| (w.parse().ok(), h.parse().ok()))
            })
            .and_then(|(w, h)| Some((w?, h?)))
        {
            a.width = w;
            a.height = h;
        }
        let args: Vec<String> = std::env::args().skip(1).collect();
        let mut i = 0;
        while i < args.len() {
            let val = args.get(i + 1);
            match (args[i].as_str(), val) {
                ("--rows", Some(v)) => {
                    a.rows = v.parse().unwrap_or(a.rows);
                    i += 1;
                }
                ("--bench-scroll", Some(v)) => {
                    a.bench_scroll = v.parse::<f64>().ok().map(Duration::from_secs_f64);
                    i += 1;
                }
                ("--speed", Some(v)) => {
                    a.speed = v.parse().unwrap_or(a.speed);
                    i += 1;
                }
                _ => {}
            }
            i += 1;
        }
        a
    }
}

/// Position de défilement (en px, positive vers le bas) à l'instant `elapsed`
/// d'un défilement automatique à vitesse constante, en aller-retour dans la liste.
pub fn scroll_position(elapsed: Duration, speed: f32, content_h: f32, view_h: f32) -> f32 {
    let max = (content_h - view_h).max(1.0);
    let d = (elapsed.as_secs_f64() * speed as f64) % (2.0 * max as f64);
    let d = d as f32;
    if d <= max { d } else { 2.0 * max - d }
}

/// Signale à `tools/bench` que la première frame est dessinée.
pub fn signal_ready() {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "READY");
    let _ = out.flush();
}

/// Enregistre les temps de frame pendant le défilement automatique.
///
/// - `work` : durée du travail d'une frame (layout + rendu + présentation) quand le toolkit
///   permet de la mesurer ;
/// - `interval` : temps entre deux débuts de frame successifs (cadence réellement obtenue).
pub struct FrameRecorder {
    start: Option<Instant>,
    last_frame: Option<Instant>,
    work_us: Vec<u32>,
    interval_us: Vec<u32>,
    pub duration: Duration,
    done: bool,
}

impl FrameRecorder {
    pub fn new(duration: Duration) -> Self {
        FrameRecorder {
            start: None,
            last_frame: None,
            // Préalloué : pas d'allocation pendant la mesure (≈ 5 s à 500 i/s).
            work_us: Vec::with_capacity(8192),
            interval_us: Vec::with_capacity(8192),
            duration,
            done: false,
        }
    }

    /// Temps écoulé depuis le début du défilement (le démarre au premier appel).
    pub fn elapsed(&mut self) -> Duration {
        let now = Instant::now();
        let start = *self.start.get_or_insert(now);
        now - start
    }

    pub fn is_running(&self) -> bool {
        !self.done
    }

    /// À appeler au début de chaque frame. Renvoie `false` quand la mesure est terminée.
    pub fn frame_start(&mut self) -> bool {
        if self.done {
            return false;
        }
        let now = Instant::now();
        if let Some(prev) = self.last_frame.replace(now) {
            self.interval_us.push(micros(now - prev));
        }
        if self.elapsed() >= self.duration {
            self.finish();
            return false;
        }
        true
    }

    /// Durée de travail d'une frame (si mesurable par le toolkit).
    pub fn record_work(&mut self, d: Duration) {
        if !self.done {
            self.work_us.push(micros(d));
        }
    }

    /// Termine la mesure et écrit la ligne `FRAMES {json}` sur stdout.
    pub fn finish(&mut self) {
        if self.done {
            return;
        }
        self.done = true;
        let secs = self.start.map_or(0.0, |s| s.elapsed().as_secs_f64());
        let frames = self.interval_us.len() + 1;
        let json = format!(
            "{{\"frames\":{},\"secs\":{:.3},\"fps\":{:.1},\"work\":{},\"interval\":{}}}",
            frames,
            secs,
            frames as f64 / secs.max(1e-9),
            stats_json(&mut self.work_us, false),
            stats_json(&mut self.interval_us, true),
        );
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "FRAMES {json}");
        let _ = out.flush();
    }
}

fn micros(d: Duration) -> u32 {
    u32::try_from(d.as_micros()).unwrap_or(u32::MAX)
}

/// p50 / p99 / max (en ms) + dépassements.
/// - travail (`interval == false`) : frames dont le travail dépasse 2,5 ms (400 Hz) / 6,94 ms (144 Hz) ;
/// - intervalle (`interval == true`) : frames **perdues**, c.-à-d. intervalle > 1,5 période
///   (3,75 ms à 400 Hz, 10,4 ms à 144 Hz) : l'écran a réaffiché l'image précédente.
fn stats_json(v: &mut [u32], interval: bool) -> String {
    if v.is_empty() {
        return "null".to_string();
    }
    v.sort_unstable();
    let pct = |p: f64| v[((v.len() - 1) as f64 * p).round() as usize] as f64 / 1000.0;
    let over = |limit_us: u32| v.iter().filter(|&&x| x > limit_us).count();
    let (k400, k144, l400, l144) = if interval {
        ("dropped_400hz", "dropped_144hz", 3_750, 10_417)
    } else {
        ("over_2_5ms", "over_6_94ms", 2_500, 6_944)
    };
    format!(
        "{{\"n\":{},\"p50\":{:.3},\"p99\":{:.3},\"max\":{:.3},\"{k400}\":{},\"{k144}\":{}}}",
        v.len(),
        pct(0.50),
        pct(0.99),
        v[v.len() - 1] as f64 / 1000.0,
        over(l400),
        over(l144),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthetic_is_deterministic_and_interned() {
        let a = Library::synthetic(1000);
        let b = Library::synthetic(1000);
        assert_eq!(a.len(), 1000);
        assert_eq!(a.title(&a.rows[500]), b.title(&b.rows[500]));
        assert!(a.artists.len() < a.albums.len());
    }

    #[test]
    fn scroll_position_bounces() {
        let p = scroll_position(Duration::from_secs(1), 100.0, 1000.0, 200.0);
        assert!((p - 100.0).abs() < 1e-3);
        let p = scroll_position(Duration::from_secs(9), 100.0, 1000.0, 200.0);
        assert!((p - 700.0).abs() < 1e-3);
    }

    #[test]
    fn format_duration_works() {
        assert_eq!(format_duration(65), "1:05");
    }
}
