//! Suivi des paroles du morceau en cours, commun au PC et au téléphone.
//!
//! Principe (aucune boucle de polling) : l'appli charge le fichier `.lrc` **hors du thread UI**
//! ([`load`]) seulement quand les paroles sont affichées, puis demande à chaque changement de
//! position quelle ligne montrer ([`LyricsPane::update`]) et dans combien de temps la ligne
//! suivante commence ([`LyricsPane::next_delay`]) pour armer un timer à un coup.

use std::path::{Path, PathBuf};
use std::time::Duration;

use onde_core::Lyrics;
use onde_core::lyrics::MAX_BYTES;

/// Nombre de lignes montrées avant et après la ligne en cours.
pub const RADIUS: usize = 3;

/// Lit un fichier de paroles (I/O : jamais sur le thread UI). `None` s'il est absent,
/// trop gros ou illisible.
pub fn load(file: &Path) -> Option<Lyrics> {
    let meta = std::fs::metadata(file).ok()?;
    if !meta.is_file() || meta.len() > MAX_BYTES as u64 {
        return None;
    }
    Lyrics::parse(&String::from_utf8_lossy(&std::fs::read(file).ok()?))
}

/// État des paroles pour l'affichage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Rien à montrer (pas de morceau, ou chargement en cours).
    Idle,
    Ready,
    /// Ce morceau n'a pas de paroles.
    Missing,
}

#[derive(Debug, Default)]
pub struct LyricsPane {
    /// Morceau dont on veut les paroles (`None` : paroles non affichées).
    track: Option<PathBuf>,
    lyrics: Option<Lyrics>,
    loaded: bool,
    /// Dernière ligne remise à l'affichage (`Some(None)` : avant la première ligne).
    shown: Option<Option<usize>>,
}

impl LyricsPane {
    /// Change de morceau (ou `None` pour tout relâcher). Renvoie `true` si le morceau a
    /// changé : l'appli doit alors lancer le chargement et vider l'affichage.
    pub fn set_track(&mut self, track: Option<PathBuf>) -> bool {
        if self.track == track {
            return false;
        }
        *self = LyricsPane {
            track,
            ..LyricsPane::default()
        };
        true
    }

    /// Résultat du chargement. `false` si le morceau a changé entre-temps (résultat ignoré).
    pub fn loaded(&mut self, track: &Path, lyrics: Option<Lyrics>) -> bool {
        if self.track.as_deref() != Some(track) {
            return false;
        }
        self.lyrics = lyrics;
        self.loaded = true;
        self.shown = None;
        true
    }

    pub fn state(&self) -> State {
        match (&self.lyrics, self.loaded) {
            (Some(_), _) => State::Ready,
            (None, true) if self.track.is_some() => State::Missing,
            _ => State::Idle,
        }
    }

    /// Les paroles chargées, pour qui les affiche toutes (téléphone).
    pub fn lyrics(&self) -> Option<&Lyrics> {
        self.lyrics.as_ref()
    }

    /// Ligne en cours (`Some(None)` : avant la première) **si elle a changé** depuis le dernier
    /// appel ; `None` sinon.
    pub fn line_changed(&mut self, pos_ms: u32) -> Option<Option<usize>> {
        let line = self.lyrics.as_ref()?.line_at(pos_ms);
        if self.shown == Some(line) {
            return None;
        }
        self.shown = Some(line);
        Some(line)
    }

    /// Lignes à afficher (`2 × RADIUS + 1`, la ligne en cours au milieu) **si la ligne en
    /// cours a changé** depuis le dernier appel ; `None` sinon (rien à redessiner).
    pub fn update(&mut self, pos_ms: u32) -> Option<Vec<String>> {
        let line = self.line_changed(pos_ms)?;
        let lyrics = self.lyrics.as_ref()?;
        let center = line.map_or(-1, |l| l as i64);
        let radius = RADIUS as i64;
        Some(
            (center - radius..=center + radius)
                .map(|i| {
                    if i < 0 {
                        String::new()
                    } else {
                        lyrics.text(i as usize).to_string()
                    }
                })
                .collect(),
        )
    }

    /// Temps réel avant le début de la ligne suivante, à la vitesse de lecture `speed`.
    pub fn next_delay(&self, pos_ms: u32, speed: f32) -> Option<Duration> {
        let next = self.lyrics.as_ref()?.next_change_ms(pos_ms)?;
        let speed = f64::from(speed.clamp(0.25, 4.0));
        let ms = f64::from(next.saturating_sub(pos_ms)) / speed;
        // Petite marge : le timer ne doit pas sonner juste avant la ligne.
        Some(Duration::from_millis(ms as u64 + 20))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_lines() {
        let mut p = LyricsPane::default();
        assert_eq!(p.state(), State::Idle);
        assert!(p.set_track(Some(PathBuf::from("a.mp4"))));
        assert!(!p.set_track(Some(PathBuf::from("a.mp4"))));
        assert!(!p.loaded(Path::new("b.mp4"), None));
        assert!(p.loaded(Path::new("a.mp4"), None));
        assert_eq!(p.state(), State::Missing);
        let l = Lyrics::parse("[00:01.00]un\n[00:02.00]deux\n[00:04.00]trois\n");
        assert!(p.loaded(Path::new("a.mp4"), l));
        assert_eq!(p.state(), State::Ready);

        let w = p.update(0).unwrap_or_default();
        assert_eq!(w.len(), 2 * RADIUS + 1);
        assert_eq!(w[RADIUS], "");
        assert_eq!(w[RADIUS + 1], "un");
        assert_eq!(p.update(500), None);
        let w = p.update(2500).unwrap_or_default();
        assert_eq!((w[RADIUS - 1].as_str(), w[RADIUS].as_str()), ("un", "deux"));
        assert_eq!(w[RADIUS + 1], "trois");
        assert_eq!(w[RADIUS + 2], "");

        assert_eq!(p.next_delay(2500, 1.0), Some(Duration::from_millis(1520)));
        assert_eq!(p.next_delay(2500, 1.25), Some(Duration::from_millis(1220)));
        assert_eq!(p.next_delay(4000, 1.0), None);
        assert!(p.set_track(None));
        assert_eq!(p.state(), State::Idle);
        assert_eq!(p.update(2500), None);
    }
}
