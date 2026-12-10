//! Synchronisation avec le PC (côté téléphone) : état de l'association et threads de travail.
//! Tout le réseau se fait hors du thread UI ; les résultats repassent par `app::post`.

use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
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
    /// Synchronisation terminée ; adresse du PC si elle s'est faite par le réseau
    /// (`None` : par câble USB).
    Done(Result<(Outcome, Option<SocketAddr>), String>),
    /// Le PC ouvre une connexion à travers le câble USB.
    UsbConnection(TcpStream),
    /// Synchro USB terminée : la connexion reste ouverte (fermer ce flux relance une synchro).
    UsbIdle(TcpStream),
    UsbClosed,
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

/// Recherche des PC sur le Wi-Fi : l'adresse tapée (`manual`) et la dernière connue, puis le
/// sous-réseau seulement sur un réseau domestique (voir `client::home_network`).
pub fn spawn_discover(hint: Option<SocketAddr>, manual: Option<IpAddr>) {
    let _ = std::thread::Builder::new()
        .name("onde-discover".into())
        .spawn(move || {
            let mut hints: Vec<IpAddr> = manual.into_iter().collect();
            hints.extend(hint.map(|a| a.ip()));
            let port = hint.map_or(onde_sync::DEFAULT_PORT, |a| a.port());
            deliver(SyncMsg::Found(client::discover(port, &hints)));
        });
}

/// Attend le PC à travers le câble USB : le service d'Apple, côté PC, ouvre une connexion
/// vers ce port de la boucle locale de l'iPhone (jamais joignable depuis le réseau).
pub fn spawn_usb_listener() {
    let _ = std::thread::Builder::new()
        .name("onde-usb-listen".into())
        .spawn(move || {
            // iOS invalide les sockets d'une app suspendue : au réveil, `accept` échoue sans
            // fin. On recrée alors l'écoute après une pause (surtout pas de boucle serrée :
            // elle occuperait un cœur à 100 % et iOS fermerait l'app).
            loop {
                if let Ok(listener) = TcpListener::bind(("127.0.0.1", onde_sync::PHONE_USB_PORT)) {
                    while let Ok((stream, _)) = listener.accept() {
                        deliver(SyncMsg::UsbConnection(stream));
                    }
                }
                std::thread::sleep(Duration::from_secs(5));
            }
        });
}

/// Synchronisation par câble : le téléphone pose les questions sur la connexion ouverte par
/// le PC, puis la garde ouverte (sans trafic) jusqu'à ce que l'un des deux la ferme.
pub fn spawn_usb_sync(
    stream: TcpStream,
    dir: PathBuf,
    changes: PhoneChanges,
    cancel: Arc<AtomicBool>,
) {
    let _ = std::thread::Builder::new()
        .name("onde-usb-sync".into())
        .spawn(move || {
            let mut conn = match Conn::from_stream(stream) {
                Ok(c) => c,
                Err(e) => {
                    deliver(SyncMsg::Done(Err(e.to_string())));
                    return;
                }
            };
            let r = client::sync_conn(
                &mut conn,
                "",
                DEVICE_NAME,
                &dir,
                &changes,
                &cancel,
                progress,
            );
            match r {
                Ok(o) => {
                    let _ = conn.diag(&crate::diag::text());
                    deliver(SyncMsg::Done(Ok((o, None))));
                    if let Ok(s) = conn.stream() {
                        deliver(SyncMsg::UsbIdle(s));
                    }
                    conn.wait_closed();
                    deliver(SyncMsg::UsbClosed);
                }
                Err(e) => deliver(SyncMsg::Done(Err(e.to_string()))),
            }
        });
}

fn progress(p: Progress) {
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

/// Synchronisation complète par le réseau, à la dernière adresse connue du PC. (Pas de
/// recherche automatique en cas d'échec : sur un grand réseau, ce serait un balayage.)
pub fn spawn_sync(state: SyncState, dir: PathBuf, changes: PhoneChanges, cancel: Arc<AtomicBool>) {
    let _ = std::thread::Builder::new()
        .name("onde-sync".into())
        .spawn(move || {
            let Some(addr) = state.addr else {
                deliver(SyncMsg::Done(Err("PC inconnu".into())));
                return;
            };
            let result = client::sync(
                addr,
                &state.token,
                DEVICE_NAME,
                &dir,
                &changes,
                &cancel,
                progress,
            );
            match result {
                Ok(o) => deliver(SyncMsg::Done(Ok((o, Some(addr))))),
                Err(SyncError::NotPaired) => deliver(SyncMsg::NotPaired),
                Err(e) => deliver(SyncMsg::Done(Err(e.to_string()))),
            }
        });
}
