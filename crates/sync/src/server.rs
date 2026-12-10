//! Serveur de synchronisation (côté PC). Un thread attend les connexions (`accept`
//! bloquant : 0 % de CPU au repos) ; chaque téléphone connecté est servi par son propre thread
//! (4 au plus en même temps).

use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::manifest::Snapshot;
use crate::userdata::{PcState, PhoneChanges};
use crate::wire::{read_header, read_payload, write_msg};
use crate::{PROTOCOL, is_key, pairing_code, random_hex};

/// Un téléphone appairé.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub name: String,
    pub token: String,
}

/// Ce que l'appli du PC fournit au serveur.
pub trait Provider: Send + Sync + 'static {
    /// Nom affiché sur le téléphone (ex. : nom de l'ordinateur).
    fn name(&self) -> String;
    /// Liste des morceaux et emplacement des fichiers (mise à jour par l'appli).
    fn snapshot(&self) -> Arc<Snapshot>;
    /// Applique les changements du téléphone et renvoie l'état de référence du PC.
    fn exchange(&self, device: &str, changes: PhoneChanges) -> PcState;
    /// La liste des téléphones appairés a changé (à enregistrer).
    fn devices_changed(&self, devices: &[Device]);
    /// Journal de diagnostic envoyé par un téléphone (par défaut : ignoré).
    fn diag(&self, _device: &str, _text: &str) {}
}

struct Pairing {
    code: String,
    expires: Instant,
    attempts: u32,
}

struct Shared {
    provider: Arc<dyn Provider>,
    devices: Mutex<Vec<Device>>,
    pairing: Mutex<Option<Pairing>>,
    active: AtomicUsize,
    stop: AtomicBool,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Le service de synchronisation (côté PC) : téléphones associés, appairage, et service
/// d'une connexion, qu'elle vienne du réseau ([`Server`]) ou du câble USB.
#[derive(Clone)]
pub struct Service {
    shared: Arc<Shared>,
}

/// Écoute réseau (Wi-Fi) du service.
pub struct Server {
    shared: Arc<Shared>,
    port: u16,
}

/// Durée de validité d'un code d'appairage, et nombre d'essais autorisés.
const PAIRING_TTL: Duration = Duration::from_secs(300);
const PAIRING_ATTEMPTS: u32 = 5;
const MAX_CLIENTS: usize = 4;

impl Service {
    pub fn new(provider: Arc<dyn Provider>, devices: Vec<Device>) -> Service {
        Service {
            shared: Arc::new(Shared {
                provider,
                devices: Mutex::new(devices),
                pairing: Mutex::new(None),
                active: AtomicUsize::new(0),
                stop: AtomicBool::new(false),
            }),
        }
    }

    /// Sert une connexion déjà ouverte, jusqu'à sa fermeture (bloquant). `trusted` : nom du
    /// téléphone si la connexion est sûre par construction (câble USB vers un iPhone qui a
    /// déjà fait « Faire confiance à cet ordinateur ») ; il n'a alors pas besoin de jeton, et
    /// la connexion peut rester ouverte sans limite de temps.
    pub fn serve(&self, stream: TcpStream, trusted: Option<String>) -> io::Result<()> {
        serve(stream, &self.shared, trusted)
    }

    /// Ouvre l'appairage : renvoie le code à afficher (valable 5 minutes, 5 essais).
    pub fn begin_pairing(&self) -> Option<String> {
        let code = pairing_code()?;
        *lock(&self.shared.pairing) = Some(Pairing {
            code: code.clone(),
            expires: Instant::now() + PAIRING_TTL,
            attempts: 0,
        });
        Some(code)
    }

    pub fn cancel_pairing(&self) {
        *lock(&self.shared.pairing) = None;
    }

    /// Le code est-il encore valable ? (`false` une fois un téléphone appairé.)
    pub fn pairing_open(&self) -> bool {
        lock(&self.shared.pairing)
            .as_ref()
            .is_some_and(|p| p.expires > Instant::now() && p.attempts < PAIRING_ATTEMPTS)
    }

    pub fn devices(&self) -> Vec<String> {
        lock(&self.shared.devices)
            .iter()
            .map(|d| d.name.clone())
            .collect()
    }

    pub fn forget(&self, name: &str) {
        let mut d = lock(&self.shared.devices);
        d.retain(|x| x.name != name);
        self.shared.provider.devices_changed(&d);
    }
}

impl Server {
    /// Démarre l'écoute réseau du service sur `bind:port` (ou l'un des 4 ports suivants).
    /// `bind` = `0.0.0.0` pour le réseau local, `127.0.0.1` pour les tests.
    pub fn start(service: &Service, bind: IpAddr, port: u16) -> io::Result<Server> {
        let mut last_err = None;
        for p in port..port.saturating_add(5) {
            match TcpListener::bind((bind, p)) {
                Ok(listener) => {
                    let shared = service.shared.clone();
                    shared.stop.store(false, Ordering::SeqCst);
                    let s2 = shared.clone();
                    std::thread::Builder::new()
                        .name("onde-sync-server".into())
                        .spawn(move || accept_loop(listener, s2))?;
                    return Ok(Server { shared, port: p });
                }
                Err(e) => last_err = Some(e),
            }
        }
        Err(last_err.unwrap_or_else(|| io::Error::other("aucun port libre")))
    }

    pub fn port(&self) -> u16 {
        self.port
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        // Débloque `accept` par une connexion locale, puis le thread s'arrête.
        self.shared.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect_timeout(
            &SocketAddr::from(([127, 0, 0, 1], self.port)),
            Duration::from_millis(200),
        );
    }
}

fn accept_loop(listener: TcpListener, shared: Arc<Shared>) {
    for conn in listener.incoming() {
        if shared.stop.load(Ordering::SeqCst) {
            break;
        }
        let Ok(stream) = conn else { continue };
        if shared.active.fetch_add(1, Ordering::SeqCst) >= MAX_CLIENTS {
            shared.active.fetch_sub(1, Ordering::SeqCst);
            continue; // trop de connexions : celle-ci est fermée
        }
        let s2 = shared.clone();
        let spawned = std::thread::Builder::new()
            .name("onde-sync-client".into())
            .spawn(move || {
                let _ = serve(stream, &s2, None);
                s2.active.fetch_sub(1, Ordering::SeqCst);
            });
        if spawned.is_err() {
            shared.active.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

fn ok(w: &mut impl Write, payload: &[u8]) -> io::Result<()> {
    write_msg(w, "OK", payload)
}

fn err(w: &mut impl Write, msg: &str) -> io::Result<()> {
    write_msg(w, "ERR", msg.as_bytes())
}

fn serve(stream: TcpStream, shared: &Shared, trusted: Option<String>) -> io::Result<()> {
    // Réseau : une connexion muette est fermée au bout d'une minute. USB : le téléphone garde
    // la connexion ouverte entre deux synchronisations (aucun trafic, aucun réveil).
    let idle = if trusted.is_some() {
        None
    } else {
        Some(Duration::from_secs(60))
    };
    stream.set_read_timeout(idle)?;
    stream.set_write_timeout(Some(Duration::from_secs(60)))?;
    let _ = stream.set_nodelay(true);
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut w = stream;
    let mut device: Option<String> = trusted.clone();
    loop {
        let (verb, len) = read_header(&mut reader)?;
        let payload = read_payload(&mut reader, len)?;
        let text = String::from_utf8_lossy(&payload);
        let mut lines = text.lines();
        match verb.as_str() {
            "HELLO" => {
                let proto = lines.next().unwrap_or("");
                let token = lines.next().unwrap_or("");
                if proto != PROTOCOL {
                    err(&mut w, "version du protocole différente : mets à jour onde")?;
                    continue;
                }
                device = trusted.clone().or_else(|| {
                    lock(&shared.devices)
                        .iter()
                        .find(|d| !token.is_empty() && d.token == token)
                        .map(|d| d.name.clone())
                });
                let reply = format!(
                    "{PROTOCOL}\n{}\n{}\n",
                    shared.provider.name(),
                    u8::from(device.is_some())
                );
                ok(&mut w, reply.as_bytes())?;
            }
            "PAIR" => {
                let code = lines.next().unwrap_or("").trim().to_string();
                let name = lines.next().unwrap_or("téléphone").trim().to_string();
                let accepted = {
                    let mut p = lock(&shared.pairing);
                    match p.as_mut() {
                        Some(pr)
                            if pr.expires > Instant::now() && pr.attempts < PAIRING_ATTEMPTS =>
                        {
                            pr.attempts += 1;
                            pr.code == code
                        }
                        _ => false,
                    }
                };
                if !accepted {
                    err(&mut w, "code incorrect ou expiré")?;
                    continue;
                }
                let Some(token) = random_hex(32) else {
                    err(&mut w, "générateur aléatoire indisponible")?;
                    continue;
                };
                *lock(&shared.pairing) = None;
                {
                    let mut d = lock(&shared.devices);
                    d.retain(|x| x.name != name);
                    d.push(Device {
                        name: name.clone(),
                        token: token.clone(),
                    });
                    shared.provider.devices_changed(&d);
                }
                device = Some(name);
                ok(&mut w, token.as_bytes())?;
            }
            "BYE" => {
                ok(&mut w, b"")?;
                return Ok(());
            }
            _ if device.is_none() => err(&mut w, "téléphone non appairé")?,
            "MANIFEST" => {
                let snap = shared.provider.snapshot();
                ok(&mut w, snap.manifest_text.as_bytes())?;
            }
            "FILE" => {
                let key = lines.next().unwrap_or("");
                let offset: u64 = lines.next().and_then(|o| o.parse().ok()).unwrap_or(0);
                let snap = shared.provider.snapshot();
                let path = is_key(key).then(|| snap.files.get(key)).flatten();
                let Some(mut f) = path.and_then(|p| std::fs::File::open(p).ok()) else {
                    err(&mut w, "fichier introuvable")?;
                    continue;
                };
                let size = f.metadata()?.len();
                let offset = offset.min(size);
                f.seek(SeekFrom::Start(offset))?;
                let remaining = size - offset;
                w.write_all(format!("OK {remaining}\n").as_bytes())?;
                let copied = io::copy(&mut f.take(remaining), &mut w)?;
                if copied != remaining {
                    // Fichier raccourci pendant l'envoi : on coupe, le téléphone réessaiera.
                    return Err(io::Error::other("fichier modifié pendant l'envoi"));
                }
                w.flush()?;
            }
            "COVER" => {
                let key = lines.next().unwrap_or("");
                let snap = shared.provider.snapshot();
                match is_key(key)
                    .then(|| snap.covers.get(key))
                    .flatten()
                    .and_then(|p| std::fs::read(p).ok())
                {
                    Some(bytes) => ok(&mut w, &bytes)?,
                    None => err(&mut w, "pochette introuvable")?,
                }
            }
            "LYRICS" => {
                let snap = shared.provider.snapshot();
                ok(&mut w, snap.lyrics_text.as_bytes())?;
            }
            "LYRIC" => {
                let key = lines.next().unwrap_or("");
                let snap = shared.provider.snapshot();
                match is_key(key)
                    .then(|| snap.lyrics.get(key))
                    .flatten()
                    .and_then(|p| std::fs::read(p).ok())
                {
                    Some(bytes) => ok(&mut w, &bytes)?,
                    None => err(&mut w, "paroles introuvables")?,
                }
            }
            "DIAG" => {
                shared
                    .provider
                    .diag(device.as_deref().unwrap_or_default(), &text);
                ok(&mut w, b"")?;
            }
            "USERDATA" => {
                let changes = PhoneChanges::from_text(&text);
                let name = device.clone().unwrap_or_default();
                let state = shared.provider.exchange(&name, changes);
                ok(&mut w, state.to_text().as_bytes())?;
            }
            _ => err(&mut w, "commande inconnue")?,
        }
    }
}
