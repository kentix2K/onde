//! Journal de diagnostic de la lecture : les décisions du lecteur (chargement, enchaînement,
//! fin de file, reprise, interruptions, erreurs d'Apple) avec leur heure.
//!
//! Sur iPhone, on ne peut ni brancher un débogueur ni lire la console sans Mac : ce journal est
//! le seul moyen de savoir **pourquoi** la lecture s'est arrêtée chez l'utilisateur. Il est
//! écrit dans `onde-diagnostic.log` (dossier de l'app, visible dans l'app Fichiers) et envoyé au
//! PC à chaque synchronisation (`iphone-diagnostic.log` dans les données d'onde).
//!
//! Coût : quelques lignes par changement de morceau ; l'écriture se fait hors du thread UI
//! (`persist`), et le journal est plafonné (les lignes les plus anciennes sont oubliées).

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, OnceLock};

/// Nombre de lignes gardées (~40 Ko).
const MAX_LINES: usize = 500;

static LINES: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());
static FILE: OnceLock<PathBuf> = OnceLock::new();

fn lines() -> MutexGuard<'static, VecDeque<String>> {
    LINES.lock().unwrap_or_else(|p| p.into_inner())
}

/// Fichier du journal. Le journal de la session précédente est relu en arrière-plan (il
/// contient souvent ce qui s'est passé juste avant que l'app soit fermée par le système).
pub fn init(file: PathBuf) {
    if FILE.set(file.clone()).is_err() {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("onde-diag".into())
        .spawn(move || {
            let Ok(old) = std::fs::read_to_string(&file) else {
                return;
            };
            let mut l = lines();
            let current: Vec<String> = l.drain(..).collect();
            l.extend(old.lines().map(str::to_string));
            l.push_back("---- nouvelle session ----".to_string());
            l.extend(current);
            while l.len() > MAX_LINES {
                l.pop_front();
            }
        });
}

/// Ajoute une ligne (horodatée, heure UTC).
pub fn log(msg: impl AsRef<str>) {
    let line = format!("{} {}", stamp(), msg.as_ref());
    let text = {
        let mut l = lines();
        l.push_back(line);
        while l.len() > MAX_LINES {
            l.pop_front();
        }
        join(&l)
    };
    if let Some(f) = FILE.get() {
        onde_appdata::persist::save(f.clone(), text.into_bytes());
    }
}

/// Tout le journal (envoyé au PC à la synchronisation).
pub fn text() -> String {
    join(&lines())
}

fn join(l: &VecDeque<String>) -> String {
    let mut s = String::with_capacity(l.len() * 80);
    for line in l {
        s.push_str(line);
        s.push('\n');
    }
    s
}

/// `2026-12-10 13:05:22Z`.
fn stamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let (y, m, d) = civil_from_days((secs / 86_400) as i64);
    let t = secs % 86_400;
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}Z",
        t / 3600,
        t / 60 % 60,
        t % 60
    )
}

/// Jours depuis le 1er janvier 1970 → (année, mois, jour), calendrier grégorien
/// (algorithme de Howard Hinnant).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

/// Nom court d'un fichier pour le journal.
pub fn name(p: &std::path::Path) -> String {
    p.file_name()
        .map_or_else(|| "?".into(), |n| n.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_797), (2026, 12, 10));
        assert_eq!(civil_from_days(11_016), (2000, 2, 29));
    }
}
