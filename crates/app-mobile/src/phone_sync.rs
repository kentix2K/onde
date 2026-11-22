//! Synchronisation avec le PC (côté téléphone) : état de l'association et threads de travail.
//! Tout le réseau se fait hors du thread UI ; les résultats repassent par `app::post`.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use onde_sync::client::{self, Conn, Found, Outcome, Progress, SyncError};
use onde_sync::userdata::PhoneChanges;

use crate::app::post;

/// Nom sous lequel ce téléphone apparaît sur le PC.
pub const DEVICE_NAME: &str = "iPhone";

/// Association avec un PC, enregistrée dans `sync.txt` (`clé=valeur`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncState {
    pub addr: Option<SocketAddr>,
    pub token: String,
    pub pc_name: String,
    /// Dernière synchronisation réussie (secondes Unix).
    pub last: u64,
}

impl SyncState {
    pub fn paired(&self) -> bool {
        !self.token.is_empty()
    }

    pub fn load(path: &Path) -> SyncState {
        let mut s = SyncState::default();
        if let Ok(text) = std::fs::read_to_string(path) {
            for line in text.lines() {
                match line.split_once('=') {
                    Some(("addr", v)) => s.addr = v.parse().ok(),
                    Some(("token", v)) => s.token = v.to_string(),
                    Some(("pc", v)) => s.pc_name = v.to_string(),
                    Some(("last", v)) => s.last = v.parse().unwrap_or(0),
                    _ => {}
                }
            }
        }
        s
    }

    pub fn to_text(&self) -> String {
        format!(
            "addr={}\ntoken={}\npc={}\nlast={}\n",
            self.addr.map(|a| a.to_string()).unwrap_or_default(),
            self.token,
            self.pc_name.replace('\n', " "),
            self.last
        )
    }
}

pub enum SyncMsg {
    Progress(String, f32),
    Done(Result<(Outcome, SocketAddr), String>),
    NotPaired,
    Found(Vec<Found>),
    Paired(Result<(SocketAddr, String, String), String>),
}

fn deliver(m: SyncMsg) {
    post(move |a| a.sync_msg(m));
}

fn fmt_mb(b: u64) -> String {
    if b >= 1 << 30 {
        format!("{:.1} Go", b as f64 / (1u64 << 30) as f64)
    } else {
        format!("{} Mo", b >> 20)
    }
}

/// Recherche des PC sur le Wi-Fi.
pub fn spawn_discover(hint: Option<SocketAddr>) {
    let _ = std::thread::Builder::new()
        .name("onde-discover".into())
        .spawn(move || {
            let hints: Vec<_> = hint.map(|a| a.ip()).into_iter().collect();
            let port = hint.map_or(onde_sync::DEFAULT_PORT, |a| a.port());
            deliver(SyncMsg::Found(client::discover(port, &hints)));
        });
}

/// Appairage avec le code affiché par le PC.
pub fn spawn_pair(addr: SocketAddr, code: String) {
    let _ = std::thread::Builder::new()
        .name("onde-pair".into())
        .spawn(move || {
            let r = (|| -> Result<(SocketAddr, String, String), SyncError> {
                let mut c = Conn::connect(addr, Duration::from_secs(3))?;
                let (name, _) = c.hello("", DEVICE_NAME)?;
                let token = c.pair(code.trim(), DEVICE_NAME)?;
                c.bye();
                Ok((addr, token, name))
            })();
            deliver(SyncMsg::Paired(r.map_err(|e| e.to_string())));
        });
}

/// Synchronisation complète. Si le PC n'est plus à son adresse (box redémarrée...), on le
/// recherche sur le réseau par son nom.
pub fn spawn_sync(state: SyncState, dir: PathBuf, changes: PhoneChanges, cancel: Arc<AtomicBool>) {
    let _ = std::thread::Builder::new()
        .name("onde-sync".into())
        .spawn(move || {
            let progress = |p: Progress| {
                let (text, f) = match p {
                    Progress::Connecting => ("Connexion au PC…".to_string(), 0.0),
                    Progress::Comparing => ("Comparaison des bibliothèques…".to_string(), 0.0),
                    Progress::Downloading {
                        file,
                        files,
                        bytes,
                        total_bytes,
                    } => (
                        format!(
                            "Téléchargement {file} / {files} ({} sur {})",
                            fmt_mb(bytes),
                            fmt_mb(total_bytes)
                        ),
                        if total_bytes > 0 {
                            bytes as f32 / total_bytes as f32
                        } else {
                            0.0
                        },
                    ),
                    Progress::Covers => ("Pochettes…".to_string(), 1.0),
                    Progress::Finishing => ("Finalisation…".to_string(), 1.0),
                };
                deliver(SyncMsg::Progress(text, f));
            };
            let Some(mut addr) = state.addr else {
                deliver(SyncMsg::Done(Err("PC inconnu".into())));
                return;
            };
            let mut result = client::sync(
                addr,
                &state.token,
                DEVICE_NAME,
                &dir,
                &changes,
                &cancel,
                progress,
            );
            if matches!(result, Err(SyncError::Io(_))) {
                // Adresse changée ? On cherche le même PC sur le réseau.
                let found = client::discover(addr.port(), &[addr.ip()]);
                if let Some(f) = found.iter().find(|f| f.name == state.pc_name) {
                    addr = f.addr;
                    result = client::sync(
                        addr,
                        &state.token,
                        DEVICE_NAME,
                        &dir,
                        &changes,
                        &cancel,
                        progress,
                    );
                }
            }
            match result {
                Ok(o) => deliver(SyncMsg::Done(Ok((o, addr)))),
                Err(SyncError::NotPaired) => deliver(SyncMsg::NotPaired),
                Err(e) => deliver(SyncMsg::Done(Err(e.to_string()))),
            }
        });
}
