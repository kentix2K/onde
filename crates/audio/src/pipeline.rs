//! Pipeline de production audio, **indépendant de la carte son** (donc testable hors ligne) :
//! file de morceaux → décodage → rééchantillonnage → adaptation des canaux → tampon de sortie.
//!
//! Le passage au morceau suivant se fait dans le même flux d'échantillons, sans silence
//! ajouté : c'est ce qui rend la lecture gapless (si le format le permet). Quand deux morceaux
//! consécutifs ont la même fréquence, ils partagent le **même** rééchantillonneur : le signal
//! reste continu à la jonction (deux rééchantillonneurs séparés créeraient un petit saut).

use std::path::PathBuf;

use crate::decode::TrackDecoder;
use crate::eq::{EqSettings, Equalizer};
use crate::resample::Resampler;

/// Format de sortie imposé par le périphérique audio.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputFormat {
    pub rate: u32,
    pub channels: usize,
}

/// Événements produits par le pipeline, positionnés en trames de sortie depuis le dernier reset.
#[derive(Clone, Debug, PartialEq)]
pub enum PipeEvent {
    /// Le morceau `index` commence à la trame `at_frame`, à `offset_secs` dans le fichier.
    TrackStart {
        index: usize,
        at_frame: u64,
        offset_secs: f64,
        duration_secs: Option<f64>,
        /// Vitesse réelle de lecture de ce morceau (1.0 = normale).
        speed: f64,
    },
    /// Le morceau `index` est illisible : il est sauté.
    TrackError { index: usize, error: String },
    /// Plus rien à jouer après la trame `at_frame`.
    EndOfQueue { at_frame: u64 },
}

/// Rééchantillonneur actif + trame de sortie à laquelle il a commencé.
struct ActiveResampler {
    rs: Resampler,
    base_frame: u64,
    rate_in: u32,
    work_ch: usize,
}

struct Current {
    index: usize,
    dec: TrackDecoder,
    rs: Option<ActiveResampler>,
}

pub struct Pipeline {
    fmt: OutputFormat,
    queue: Vec<PathBuf>,
    next_index: usize,
    current: Option<Current>,
    /// Échantillons prêts, entrelacés au format de sortie.
    staged: Vec<f32>,
    staged_start: usize,
    frames_produced: u64,
    decoded: Vec<f32>,
    resampled: Vec<f32>,
    finished: bool,
    /// Dernier morceau qui a réellement produit du son (un fichier qui s'ouvre puis échoue
    /// au décodage ne compte pas).
    last_played: Option<usize>,
    eq: Equalizer,
    /// Vitesse de lecture demandée (nightcore > 1, daycore < 1), appliquée à l'ouverture
    /// de chaque morceau.
    speed: f64,
}

/// Fréquence « apparente » d'un fichier lu à la vitesse `speed` : on fait croire au
/// rééchantillonneur que le fichier est à cette fréquence, ce qui accélère (ou ralentit) la
/// lecture **et** décale la hauteur, comme un disque qui tourne plus vite. Arrondie à 300 Hz
/// pour que le rapport avec la fréquence de sortie reste simple (sinon le rééchantillonneur
/// aurait besoin de très grands blocs).
fn effective_rate(rate: u32, speed: f64) -> u32 {
    if (speed - 1.0).abs() < 0.005 {
        return rate;
    }
    (((f64::from(rate) * speed) / 300.0).round() as u32 * 300).max(300)
}

impl Pipeline {
    pub fn new(fmt: OutputFormat) -> Self {
        Pipeline {
            fmt,
            queue: Vec::new(),
            next_index: 0,
            current: None,
            staged: Vec::with_capacity(16 * 1024),
            staged_start: 0,
            frames_produced: 0,
            decoded: Vec::with_capacity(16 * 1024),
            resampled: Vec::with_capacity(16 * 1024),
            finished: true,
            last_played: None,
            eq: Equalizer::new(),
            speed: 1.0,
        }
    }

    /// Réglage de l'égaliseur (effet audible après le délai du tampon de sortie).
    pub fn set_eq(&mut self, s: EqSettings) {
        self.eq.set(s);
    }

    /// Vitesse de lecture (prise en compte au prochain morceau ouvert ou au prochain
    /// `restart_at`).
    pub fn set_speed(&mut self, speed: f64) {
        self.speed = speed.clamp(0.5, 2.0);
    }

    pub fn format(&self) -> OutputFormat {
        self.fmt
    }

    pub fn queue(&self) -> &[PathBuf] {
        &self.queue
    }

    /// Index du morceau en cours de **décodage** (en avance sur ce qu'on entend).
    pub fn decoding_index(&self) -> Option<usize> {
        self.current.as_ref().map(|c| c.index)
    }

    /// Plus rien à décoder (il peut rester des échantillons prêts à envoyer).
    pub fn decoding_done(&self) -> bool {
        self.finished
    }

    pub fn is_finished(&self) -> bool {
        self.finished && self.pending().is_empty()
    }

    /// Remplace la file et démarre au morceau `start`, à `start_secs`.
    pub fn load(
        &mut self,
        queue: Vec<PathBuf>,
        start: usize,
        start_secs: f64,
        ev: &mut Vec<PipeEvent>,
    ) {
        self.queue = queue;
        self.restart_at(start, start_secs, ev);
    }

    /// Ajoute des morceaux en fin de file.
    pub fn append(&mut self, paths: Vec<PathBuf>) {
        self.queue.extend(paths);
        if self.finished && self.current.is_none() && self.next_index < self.queue.len() {
            self.finished = false;
        }
    }

    /// Remplace les morceaux qui suivent `after` (le morceau en cours) par `paths`, sans
    /// interrompre la lecture. Possible seulement si le suivant n'a pas encore été ouvert
    /// (c.-à-d. jusqu'à ~400 ms de la fin du morceau). Renvoie `false` sinon.
    ///
    /// Cas particulier : si les morceaux qui suivaient étaient tous illisibles (sautés, rien
    /// n'est ouvert après `after`), la suite peut encore être remplacée.
    pub fn set_upcoming(&mut self, after: usize, paths: Vec<PathBuf>) -> bool {
        let only_failures = self.finished
            && self.current.is_none()
            && self.next_index > after
            && self.last_played.is_none_or(|o| o <= after);
        if (self.next_index != after + 1 && !only_failures) || after >= self.queue.len() {
            return false;
        }
        self.next_index = after + 1;
        self.queue.truncate(after + 1);
        self.queue.extend(paths);
        if self.finished && self.current.is_none() && self.next_index < self.queue.len() {
            // La fin de file avait été atteinte côté décodage : on repart.
            self.finished = false;
        }
        true
    }

    /// Recommence au morceau `index` à `secs` (seek, suivant, précédent, changement de
    /// périphérique). Vide le tampon et remet le compteur de trames à zéro.
    pub fn restart_at(&mut self, index: usize, secs: f64, ev: &mut Vec<PipeEvent>) {
        self.staged.clear();
        self.staged_start = 0;
        self.frames_produced = 0;
        self.current = None;
        self.eq.reset();
        self.next_index = index;
        self.finished = false;
        self.last_played = None;
        self.open_next(secs, None, ev);
    }

    /// Change de format de sortie (nouveau périphérique) puis reprend à `index` / `secs`.
    pub fn reconfigure(
        &mut self,
        fmt: OutputFormat,
        index: usize,
        secs: f64,
        ev: &mut Vec<PipeEvent>,
    ) {
        self.fmt = fmt;
        self.restart_at(index, secs, ev);
    }

    /// Échantillons prêts à être envoyés à la carte son.
    pub fn pending(&self) -> &[f32] {
        &self.staged[self.staged_start..]
    }

    /// Indique que `n` échantillons de [`Self::pending`] ont été consommés.
    pub fn consume(&mut self, n: usize) {
        self.staged_start = (self.staged_start + n).min(self.staged.len());
        if self.staged_start == self.staged.len() {
            self.staged.clear();
            self.staged_start = 0;
        }
    }

    /// Décode jusqu'à avoir au moins `min_samples` échantillons prêts (ou fin de file).
    pub fn fill(&mut self, min_samples: usize, ev: &mut Vec<PipeEvent>) {
        // Compactage : on retire la partie déjà consommée avant d'en ajouter. Sans cela, le
        // tampon gardait tout l'historique décodé dès qu'un reste subsistait (fuite mémoire).
        if self.staged_start > 0 {
            self.staged.drain(..self.staged_start);
            self.staged_start = 0;
        }
        while self.pending().len() < min_samples && !self.finished {
            self.step(ev);
        }
    }

    fn step(&mut self, ev: &mut Vec<PipeEvent>) {
        let Some(cur) = self.current.as_mut() else {
            self.open_next(0.0, None, ev);
            return;
        };
        self.decoded.clear();
        match cur.dec.decode_next(&mut self.decoded) {
            Ok(true) => {
                self.last_played = Some(cur.index);
                let src_ch = cur.dec.channels;
                if src_ch > 2 {
                    // On travaille en stéréo : on garde les 2 premiers canaux.
                    let frames = self.decoded.len() / src_ch;
                    for f in 0..frames {
                        self.decoded[2 * f] = self.decoded[f * src_ch];
                        self.decoded[2 * f + 1] = self.decoded[f * src_ch + 1];
                    }
                    self.decoded.truncate(frames * 2);
                }
                let work_ch = work_channels(src_ch);
                // Égaliseur à la fréquence du fichier (sans effet s'il est inactif).
                self.eq.process(
                    &mut self.decoded,
                    work_ch,
                    cur.rs.as_ref().map_or(cur.dec.sample_rate, |r| r.rate_in),
                );
                if let Some(active) = cur.rs.as_mut() {
                    self.resampled.clear();
                    if let Err(e) = active.rs.process(&self.decoded, &mut self.resampled) {
                        ev.push(PipeEvent::TrackError {
                            index: cur.index,
                            error: e.to_string(),
                        });
                        self.current = None;
                        return;
                    }
                    let work_ch = active.work_ch;
                    let buf = std::mem::take(&mut self.resampled);
                    self.stage(&buf, work_ch);
                    self.resampled = buf;
                } else {
                    let buf = std::mem::take(&mut self.decoded);
                    self.stage(&buf, work_ch);
                    self.decoded = buf;
                }
            }
            Ok(false) => {
                // Fin du morceau : le rééchantillonneur est transmis au suivant (gapless).
                let carry = self.current.take().and_then(|c| c.rs);
                self.open_next(0.0, carry, ev);
            }
            Err(e) => {
                ev.push(PipeEvent::TrackError {
                    index: cur.index,
                    error: e.to_string(),
                });
                // Le rééchantillonneur contient encore la fin du morceau précédent (il a été
                // transmis pour l'enchaînement sans blanc) : on le passe au suivant, qui le
                // réutilise ou le vide. Le jeter perdait cette fin, et le début annoncé du
                // morceau suivant n'était jamais atteint : le moteur restait muet, « en
                // lecture », sans plus jamais rien annoncer.
                let carry = self.current.take().and_then(|c| c.rs);
                self.open_next(0.0, carry, ev);
            }
        }
    }

    /// Ouvre le prochain morceau lisible de la file (les fichiers illisibles sont sautés).
    /// `carry` : rééchantillonneur du morceau précédent, réutilisé si la fréquence est la même.
    fn open_next(
        &mut self,
        start_secs: f64,
        mut carry: Option<ActiveResampler>,
        ev: &mut Vec<PipeEvent>,
    ) {
        let mut secs = start_secs;
        while self.next_index < self.queue.len() {
            let index = self.next_index;
            self.next_index += 1;
            let opened = TrackDecoder::open(&self.queue[index])
                .map_err(|e| e.to_string())
                .and_then(|mut dec| {
                    let offset = if secs > 0.0 {
                        dec.seek(secs).map_err(|e| e.to_string())?
                    } else {
                        0.0
                    };
                    Ok((dec, offset))
                });
            secs = 0.0;
            let (dec, offset) = match opened {
                Ok(v) => v,
                Err(error) => {
                    ev.push(PipeEvent::TrackError { index, error });
                    continue;
                }
            };
            let work_ch = work_channels(dec.channels);
            let rate_in = effective_rate(dec.sample_rate, self.speed);
            let needs_rs = rate_in != self.fmt.rate;
            let compatible = carry
                .as_ref()
                .is_some_and(|c| needs_rs && c.rate_in == rate_in && c.work_ch == work_ch);
            let mut at_frame = self.frames_produced;
            let rs = if compatible {
                // Même fréquence : on garde le flux continu. Le début exact du morceau suivant
                // = début du flux + trames d'entrée déjà fournies × ratio.
                let c = carry.take();
                if let Some(c) = c.as_ref() {
                    at_frame = c.base_frame + c.rs.expected_out(c.rs.frames_in());
                }
                c
            } else {
                self.flush_carry(carry.take());
                at_frame = self.frames_produced;
                if needs_rs {
                    match Resampler::new(rate_in, self.fmt.rate, work_ch) {
                        Ok(rs) => Some(ActiveResampler {
                            rs,
                            base_frame: self.frames_produced,
                            rate_in,
                            work_ch,
                        }),
                        Err(e) => {
                            ev.push(PipeEvent::TrackError {
                                index,
                                error: e.to_string(),
                            });
                            continue;
                        }
                    }
                } else {
                    None
                }
            };
            ev.push(PipeEvent::TrackStart {
                index,
                at_frame,
                offset_secs: offset,
                duration_secs: dec.duration_secs,
                speed: f64::from(rate_in) / f64::from(dec.sample_rate.max(1)),
            });
            self.current = Some(Current { index, dec, rs });
            return;
        }
        self.flush_carry(carry);
        self.finished = true;
        ev.push(PipeEvent::EndOfQueue {
            at_frame: self.frames_produced,
        });
    }

    /// Vide un rééchantillonneur qui ne servira plus (sa queue de signal part en sortie).
    fn flush_carry(&mut self, carry: Option<ActiveResampler>) {
        if let Some(mut c) = carry {
            self.resampled.clear();
            if c.rs.flush(&mut self.resampled).is_ok() {
                let buf = std::mem::take(&mut self.resampled);
                self.stage(&buf, c.work_ch);
                self.resampled = buf;
            }
        }
    }

    /// Adapte les canaux (`in_ch` → sortie) et ajoute au tampon prêt.
    fn stage(&mut self, data: &[f32], in_ch: usize) {
        let in_ch = in_ch.max(1);
        let out_ch = self.fmt.channels.max(1);
        let frames = data.len() / in_ch;
        self.staged.reserve(frames * out_ch);
        if in_ch == out_ch {
            self.staged.extend_from_slice(&data[..frames * in_ch]);
        } else {
            for f in 0..frames {
                let frame = &data[f * in_ch..(f + 1) * in_ch];
                let (l, r) = match in_ch {
                    1 => (frame[0], frame[0]),
                    _ => (frame[0], frame[1]),
                };
                match out_ch {
                    1 => self.staged.push(0.5 * (l + r)),
                    _ => {
                        self.staged.push(l);
                        self.staged.push(r);
                        for _ in 2..out_ch {
                            self.staged.push(0.0);
                        }
                    }
                }
            }
        }
        self.frames_produced += frames as u64;
    }
}

/// Canaux de travail : mono reste mono, tout le reste est ramené aux deux premiers canaux.
pub fn work_channels(src: usize) -> usize {
    if src <= 1 { 1 } else { 2 }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Régression : avec le schéma d'accès du moteur (remplir N, n'en consommer qu'une partie),
    /// le tampon intermédiaire doit rester borné au lieu de grossir indéfiniment.
    #[test]
    fn staged_buffer_stays_bounded_during_long_playback() {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/gapless_full.wav");
        let mut p = Pipeline::new(OutputFormat {
            rate: 44_100,
            channels: 2,
        });
        let mut ev = Vec::new();
        // 30 fois le même fichier de 2 s = 60 s de lecture continue.
        p.load(vec![path; 30], 0, 0.0, &mut ev);
        let mut max_len = 0;
        while !p.is_finished() {
            p.fill(7_000, &mut ev);
            max_len = max_len.max(p.staged.len());
            let n = p.pending().len().min(5_000);
            p.consume(n);
        }
        assert!(
            max_len < 64 * 1024,
            "tampon intermédiaire monté à {max_len} échantillons"
        );
    }
}
