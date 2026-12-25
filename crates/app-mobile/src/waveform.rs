//! Forme d'onde de « Lecture en cours » : un thread calcule le niveau de chaque tranche du
//! morceau (`onde-waveform`), le garde sur le disque (`waves.bin`, 88 octets par morceau) et
//! rend le tracé des barres, prêt pour l'élément `Path` de l'interface.
//!
//! Le thread dort sur son canal ; il ne calcule que pour le dernier morceau demandé, et
//! seulement quand le lecteur plein écran est ouvert (voir `App::refresh_wave`).

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use crossbeam_channel::{Receiver, Sender};

/// Nombre de barres (maquette).
pub const BARS: usize = 80;
/// Demi-hauteurs d'une barre dans la boîte de 32 de haut : minimum, et ce que le niveau ajoute
/// (le trait à bouts ronds dépasse de 1,2 de chaque côté).
const HALF_MIN: f32 = 0.6;
const HALF_SPAN: f32 = 13.6;

type Levels = [u8; BARS];

pub struct Request {
    pub track: PathBuf,
    pub duration: f64,
}

/// Démarre le thread. `deliver` reçoit le morceau et le tracé de ses barres.
pub fn spawn(file: PathBuf, deliver: impl Fn(PathBuf, String) + Send + 'static) -> Sender<Request> {
    let (tx, rx): (Sender<Request>, Receiver<Request>) = crossbeam_channel::unbounded();
    let _ = std::thread::Builder::new()
        .name("onde-wave".into())
        .spawn(move || {
            let mut known: Option<HashMap<u64, Levels>> = None;
            while let Ok(mut req) = rx.recv() {
                while let Ok(newer) = rx.try_recv() {
                    req = newer;
                }
                let known = known.get_or_insert_with(|| read_cache(&file));
                let Some(key) = key_of(&req.track) else {
                    continue;
                };
                let levels = known.get(&key).copied().or_else(|| {
                    let found = onde_waveform::levels(&req.track, req.duration, BARS)?;
                    let levels: Levels = found.try_into().ok()?;
                    known.insert(key, levels);
                    append(&file, key, &levels);
                    Some(levels)
                });
                if let Some(levels) = levels {
                    deliver(req.track, commands(&levels));
                }
            }
        });
    tx
}

/// Barres au repos, en attendant le calcul (ou si le fichier ne se décode pas).
pub fn flat() -> String {
    commands(&[0; BARS])
}

/// Tracé des barres : un trait vertical par tranche, dans une boîte de `BARS` × 4 par 32.
/// L'écart entre passages calmes et forts est étiré : la musique actuelle, très compressée,
/// donnerait sinon une bande presque plate.
fn commands(levels: &Levels) -> String {
    let high = f32::from(levels.iter().copied().max().unwrap_or(0));
    let mut sorted = *levels;
    sorted.sort_unstable();
    // Niveau calme : le dixième le plus faible (un silence au début ne fausse pas l'échelle).
    let low = f32::from(sorted[BARS / 10]) * 0.8;
    let mut out = String::with_capacity(BARS * 18);
    for (i, &l) in levels.iter().enumerate() {
        let v = if high > low {
            ((f32::from(l) - low) / (high - low)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let half = HALF_MIN + HALF_SPAN * v.powf(1.1);
        let x = i * 4 + 2;
        out.push_str(&format!("M{x} {:.1}V{:.1}", 16.0 - half, 16.0 + half));
    }
    out
}

/// Clé d'un fichier : nom, taille et date (pas le dossier, qui change sur iPhone à chaque mise
/// à jour de l'app).
fn key_of(track: &Path) -> Option<u64> {
    let meta = std::fs::metadata(track).ok()?;
    let when = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let name = track.file_name()?.to_string_lossy();
    for b in name
        .bytes()
        .chain(meta.len().to_le_bytes())
        .chain(when.to_le_bytes())
    {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    Some(h)
}

const RECORD: usize = 8 + BARS;

fn read_cache(file: &Path) -> HashMap<u64, Levels> {
    std::fs::read(file)
        .unwrap_or_default()
        .as_chunks::<RECORD>()
        .0
        .iter()
        .filter_map(|r| {
            let (key, levels) = r.split_at(8);
            Some((
                u64::from_le_bytes(key.try_into().ok()?),
                levels.try_into().ok()?,
            ))
        })
        .collect()
}

fn append(file: &Path, key: u64, levels: &Levels) {
    let mut record = Vec::with_capacity(RECORD);
    record.extend(key.to_le_bytes());
    record.extend(levels);
    // Un ajout interrompu décalerait les suivants : on repart d'un fichier neuf dans ce cas.
    let aligned = std::fs::metadata(file).map_or(true, |m| m.len() % RECORD as u64 == 0);
    let opened = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(aligned)
        .truncate(!aligned)
        .open(file);
    if let Ok(mut f) = opened {
        let _ = f.write_all(&record);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bars_are_drawn_within_the_box() {
        let mut levels = [120u8; BARS];
        levels[0] = 0;
        levels[79] = 255;
        let path = commands(&levels);
        assert_eq!(path.matches('M').count(), BARS);
        assert!(path.starts_with("M2 15.4V16.6"));
        assert!(path.ends_with("M318 1.8V30.2"), "{path}");
        assert_eq!(flat().matches("15.4V16.6").count(), BARS);
    }

    #[test]
    fn cache_survives_a_restart_and_a_torn_write() {
        let file = std::env::temp_dir().join(format!("onde-waves-{}.bin", std::process::id()));
        let _ = std::fs::remove_file(&file);
        append(&file, 7, &[3; BARS]);
        append(&file, 9, &[4; BARS]);
        let known = read_cache(&file);
        assert_eq!(known.get(&7), Some(&[3; BARS]));
        assert_eq!(known.len(), 2);
        let _ = std::fs::write(&file, [1, 2, 3]);
        append(&file, 9, &[5; BARS]);
        assert_eq!(read_cache(&file).get(&9), Some(&[5; BARS]));
        let _ = std::fs::remove_file(&file);
    }
}
