//! Partage de la bibliothèque avec le téléphone (côté PC) : fait le lien entre le service
//! d'`onde-sync` et l'appli, par deux chemins :
//!
//! - **câble USB** : un thread s'abonne aux branchements auprès du service d'Apple (lecture
//!   bloquante, 0 % de CPU) ; quand un iPhone est branché, on ouvre un tunnel vers l'app
//!   onde de l'iPhone et on sert la synchronisation. Tant que l'app n'est pas ouverte sur
//!   l'iPhone, on réessaie toutes les 3 s — **seulement pendant que l'iPhone est branché**
//!   (aucun événement ne signale l'ouverture de l'app).
//! - **Wi-Fi** : écoute réseau, active seulement si un téléphone est associé ou pendant un
//!   appairage.
//!
//! La liste des morceaux (`Snapshot`) n'est construite qu'**à la demande du téléphone** (dans
//! le thread qui le sert), puis gardée tant qu'il est branché : elle pèse plusieurs Mo et fait
//! préparer les pochettes, ce qui n'a pas à peser sur l'appli quand aucun téléphone n'est là.
//! Quand la bibliothèque change et qu'une liste existe, elle est reconstruite hors du thread
//! UI et les connexions USB sont fermées, ce qui fait resynchroniser l'iPhone branché.

use std::collections::HashMap;
use std::net::{Shutdown, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use onde_library::Library;
use onde_sync::manifest::{self, PhoneKeys, Snapshot};
use onde_sync::recover::{Recovered, Target};
use onde_sync::server::{Device, Provider, Server, Service};
use onde_sync::usbmux::{self, DeviceEvent};
use onde_sync::userdata::{PcState, PhoneChanges};

pub struct PcProvider {
    name: String,
    /// Liste construite (vide tant qu'aucun téléphone ne l'a demandée).
    snapshot: Mutex<Option<Arc<Snapshot>>>,
    /// De quoi la construire : bibliothèque courante et dossier des pochettes.
    source: Mutex<Option<(Arc<Library>, PathBuf)>>,
    /// Musique récupérée d'un iPhone : clés à garder (voir `manifest::build`).
    phone_keys: Mutex<Arc<PhoneKeys>>,
    /// Récupération demandée (bouton « Récupérer depuis l'iPhone ») : dossier de destination.
    recovery: Mutex<Option<Target>>,
    /// Un message a été affiché pendant la connexion USB (refus, récupération) : on ne le
    /// remplace pas par « à jour » quand elle se termine.
    notice: Arc<AtomicBool>,
    devices_file: PathBuf,
}

impl PcProvider {
    /// Oublie la liste (plus aucun téléphone branché) : la mémoire est rendue.
    fn forget_snapshot(&self) {
        *lock(&self.snapshot) = None;
    }
}

/// Dossier des paroles : `lyrics`, à côté de celui des pochettes (dans les données d'onde).
fn lyrics_dir(cover_dir: &std::path::Path) -> PathBuf {
    cover_dir.with_file_name("lyrics")
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Provider for PcProvider {
    fn name(&self) -> String {
        self.name.clone()
    }

    /// Appelé par le thread qui sert un téléphone : construit la liste si besoin.
    fn snapshot(&self) -> Arc<Snapshot> {
        if let Some(s) = lock(&self.snapshot).as_ref() {
            return s.clone();
        }
        let source = lock(&self.source).clone();
        let snap = Arc::new(match source {
            Some((lib, cover_dir)) => {
                let keys = lock(&self.phone_keys).clone();
                manifest::build(&lib, &cover_dir, &lyrics_dir(&cover_dir), &keys)
            }
            None => Snapshot::default(),
        });
        *lock(&self.snapshot) = Some(snap.clone());
        snap
    }

    fn exchange(&self, device: &str, changes: PhoneChanges) -> PcState {
        let (tx, rx) = crossbeam_channel::bounded(1);
        let device = device.to_string();
        crate::app::post(move |a| {
            let _ = tx.send(a.sync_exchange(&device, changes));
        });
        rx.recv_timeout(Duration::from_secs(20)).unwrap_or_default()
    }

    /// Journal de diagnostic de l'iPhone : rangé à côté des autres données d'onde, pour
    /// comprendre un problème de lecture survenu sur le téléphone.
    fn diag(&self, _device: &str, text: &str) {
        if let Some(dir) = self.devices_file.parent() {
            onde_appdata::persist::save(
                dir.join("iphone-diagnostic.log"),
                text.as_bytes().to_vec(),
            );
        }
    }

    fn recovery(&self) -> Option<Target> {
        lock(&self.recovery).clone()
    }

    fn recovery_progress(&self, text: String) {
        self.notice.store(true, Ordering::SeqCst);
        post_usb_status(text);
    }

    /// Récupération terminée : on n'en attend plus, et l'appli ajoute le dossier, les favoris
    /// et les playlists.
    fn recovered(&self, r: Recovered) {
        *lock(&self.recovery) = None;
        crate::app::post(move |a| a.sync_recovered(r));
    }

    fn devices_changed(&self, devices: &[Device]) {
        let text: String = devices
            .iter()
            .map(|d| format!("{}\t{}\n", d.name.replace(['\t', '\n'], " "), d.token))
            .collect();
        onde_appdata::persist::save(self.devices_file.clone(), text.into_bytes());
        crate::app::post(|a| a.sync_refresh_ui());
    }
}

fn load_devices(file: &Path) -> Vec<Device> {
    std::fs::read_to_string(file)
        .map(|t| {
            t.lines()
                .filter_map(|l| {
                    let (name, token) = l.split_once('\t')?;
                    (token.len() == 64).then(|| Device {
                        name: name.to_string(),
                        token: token.to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Nom d'un iPhone relié par câble (il n'a pas besoin d'être associé : brancher un iPhone qui
/// a fait « Faire confiance à cet ordinateur » suffit).
pub const USB_DEVICE: &str = "iPhone (câble USB)";

/// Connexions USB en cours (pour les fermer quand la bibliothèque change), et état affiché.
#[derive(Default)]
struct UsbState {
    streams: Mutex<HashMap<u32, TcpStream>>,
    attached: Mutex<HashMap<u32, Arc<AtomicBool>>>,
    /// Voir `PcProvider::notice`.
    notice: Arc<AtomicBool>,
}

pub struct SyncHost {
    pub provider: Arc<PcProvider>,
    pub service: Service,
    pub server: Option<Server>,
    pub error: Option<String>,
    pub code: Option<String>,
    usb: Arc<UsbState>,
    /// État du câble, affiché dans la vue « iPhone ».
    pub usb_status: String,
}

fn post_usb_status(s: String) {
    crate::app::post(move |a| a.sync_usb_status(s));
}

impl SyncHost {
    pub fn new(data_dir: &Path) -> SyncHost {
        let name = std::env::var("COMPUTERNAME")
            .or_else(|_| std::env::var("HOSTNAME"))
            .unwrap_or_else(|_| "PC".into());
        let provider = Arc::new(PcProvider {
            name,
            snapshot: Mutex::new(None),
            source: Mutex::new(None),
            phone_keys: Mutex::new(Arc::new(PhoneKeys::new())),
            recovery: Mutex::new(None),
            notice: Arc::new(AtomicBool::new(false)),
            devices_file: data_dir.join("sync-devices.tsv"),
        });
        let devices = load_devices(&provider.devices_file);
        let paired = !devices.is_empty();
        let service = Service::new(provider.clone(), devices);
        let usb = Arc::new(UsbState {
            notice: provider.notice.clone(),
            ..UsbState::default()
        });
        let mut host = SyncHost {
            provider,
            service,
            server: None,
            error: None,
            code: None,
            usb,
            usb_status: String::new(),
        };
        // Déjà un téléphone associé par Wi-Fi : on écoute dès le démarrage.
        if paired {
            host.ensure_server();
        }
        host.start_usb();
        host
    }

    // ------------------------------------------------------------------ USB

    /// Démarre l'écoute des branchements (sans effet si le service d'Apple est absent).
    pub fn start_usb(&mut self) {
        let service = self.service.clone();
        let usb = self.usb.clone();
        let provider = self.provider.clone();
        // Tests sans iPhone : `ONDE_USB_DIRECT=127.0.0.1:47381` joue le rôle d'un iPhone
        // branché en permanence (connexion TCP directe au lieu du tunnel d'Apple).
        if let Some(addr) = std::env::var("ONDE_USB_DIRECT")
            .ok()
            .and_then(|a| a.parse::<std::net::SocketAddr>().ok())
        {
            let flag = Arc::new(AtomicBool::new(true));
            spawn_device(0, flag, service, usb, move || {
                TcpStream::connect_timeout(&addr, Duration::from_secs(1))
            });
            return;
        }
        let _ = std::thread::Builder::new()
            .name("onde-usb".into())
            .spawn(move || {
                crate::platform::lower_current_thread_priority();
                let mut listener = match usbmux::Listener::start() {
                    Ok(l) => l,
                    Err(_) => {
                        post_usb_status(
                            "Câble USB : service d'Apple introuvable. Installe iTunes depuis le site d'Apple (pas le Microsoft Store), puis relance onde."
                                .into(),
                        );
                        return;
                    }
                };
                post_usb_status("Câble USB : branche ton iPhone et ouvre onde dessus.".into());
                while let Ok(ev) = listener.next_event() {
                    match ev {
                        DeviceEvent::Attached(id, kind) if kind == "USB" => {
                            let flag = Arc::new(AtomicBool::new(true));
                            lock(&usb.attached).insert(id, flag.clone());
                            spawn_device(id, flag, service.clone(), usb.clone(), move || {
                                usbmux::connect(id, onde_sync::PHONE_USB_PORT)
                            });
                        }
                        DeviceEvent::Attached(..) => {} // Wi-Fi d'iTunes : non utilisé
                        DeviceEvent::Detached(id) => {
                            if let Some(f) = lock(&usb.attached).remove(&id) {
                                f.store(false, Ordering::SeqCst);
                            }
                            if let Some(s) = lock(&usb.streams).remove(&id) {
                                let _ = s.shutdown(Shutdown::Both);
                            }
                            if lock(&usb.attached).is_empty() {
                                provider.forget_snapshot();
                            }
                            post_usb_status("Câble USB : iPhone débranché.".into());
                        }
                    }
                }
            });
    }

    /// La bibliothèque ou les favoris / playlists ont changé : on ferme les connexions USB,
    /// l'iPhone branché se resynchronise aussitôt (nouvelle connexion).
    pub fn kick_usb(&self) {
        for s in lock(&self.usb.streams).values() {
            let _ = s.shutdown(Shutdown::Both);
        }
    }

    // ------------------------------------------------------------------ Wi-Fi

    pub fn ensure_server(&mut self) -> bool {
        if self.server.is_some() {
            return true;
        }
        // Tests : `ONDE_SYNC_BIND=127.0.0.1` n'écoute que sur la machine (pas de pare-feu).
        let bind = std::env::var("ONDE_SYNC_BIND")
            .ok()
            .and_then(|b| b.parse().ok())
            .unwrap_or_else(|| [0, 0, 0, 0].into());
        match Server::start(&self.service, bind, onde_sync::DEFAULT_PORT) {
            Ok(s) => {
                self.server = Some(s);
                self.error = None;
                true
            }
            Err(e) => {
                self.error = Some(format!("partage Wi-Fi impossible : {e}"));
                false
            }
        }
    }

    /// La bibliothèque a changé. Si un téléphone a déjà demandé la liste, elle est reconstruite
    /// en arrière-plan et la synchro USB relancée ; sinon on note seulement de quoi la
    /// construire le jour où un téléphone se présente.
    pub fn rebuild(&self, lib: Arc<Library>, cover_dir: PathBuf) {
        *lock(&self.provider.source) = Some((lib.clone(), cover_dir.clone()));
        let Some(old) = lock(&self.provider.snapshot).clone() else {
            return;
        };
        let provider = self.provider.clone();
        let usb = self.usb.clone();
        let _ = std::thread::Builder::new()
            .name("onde-sync-manifest".into())
            .spawn(move || {
                crate::platform::lower_current_thread_priority();
                let keys = lock(&provider.phone_keys).clone();
                let snap = manifest::build(&lib, &cover_dir, &lyrics_dir(&cover_dir), &keys);
                let changed =
                    old.manifest_text != snap.manifest_text || old.lyrics_text != snap.lyrics_text;
                {
                    // Oubliée entre-temps (téléphone débranché) : on ne la recrée pas.
                    let mut slot = lock(&provider.snapshot);
                    if slot.is_some() {
                        *slot = Some(Arc::new(snap));
                    }
                }
                if changed {
                    for s in lock(&usb.streams).values() {
                        let _ = s.shutdown(Shutdown::Both);
                    }
                }
            });
    }

    /// Clés des fichiers récupérés d'un iPhone (à appeler avant `rebuild`).
    pub fn set_phone_keys(&self, keys: Vec<(PathBuf, Option<String>)>) {
        *lock(&self.provider.phone_keys) = Arc::new(keys.into_iter().collect());
    }

    /// Demande la récupération de la musique de l'iPhone dans `target` : l'iPhone branché (ou
    /// le prochain) l'envoie au lieu de se synchroniser. La connexion en cours est relancée.
    pub fn begin_recovery(&self, target: Target) {
        *lock(&self.provider.recovery) = Some(target);
        self.kick_usb();
    }

    pub fn cancel_recovery(&self) {
        *lock(&self.provider.recovery) = None;
        self.kick_usb();
    }

    pub fn recovering(&self) -> Option<PathBuf> {
        lock(&self.provider.recovery)
            .as_ref()
            .map(|t| t.music.clone())
    }

    pub fn begin_pairing(&mut self) {
        if self.ensure_server() {
            self.code = self.service.begin_pairing();
        }
    }

    pub fn pairing_open(&self) -> bool {
        self.service.pairing_open()
    }

    pub fn devices(&self) -> Vec<String> {
        self.service.devices()
    }

    pub fn forget(&mut self, name: &str) {
        self.service.forget(name);
        // Plus aucun téléphone associé : on arrête d'écouter le réseau.
        if self.service.devices().is_empty() && !self.service.pairing_open() {
            self.server = None;
        }
    }

    /// Port d'écoute Wi-Fi affiché à l'utilisateur (aide au dépannage).
    pub fn address(&self) -> Option<String> {
        Some(self.server.as_ref()?.port().to_string())
    }
}

/// Thread d'un iPhone branché : ouvre le tunnel dès que l'app onde y est ouverte, sert la
/// synchronisation, et recommence après chaque fermeture, tant que l'iPhone reste branché.
fn spawn_device(
    id: u32,
    attached: Arc<AtomicBool>,
    service: Service,
    usb: Arc<UsbState>,
    connect: impl Fn() -> std::io::Result<TcpStream> + Send + 'static,
) {
    let _ = std::thread::Builder::new()
        .name("onde-usb-device".into())
        .spawn(move || {
            let mut waiting_shown = false;
            while attached.load(Ordering::SeqCst) {
                match connect() {
                    Ok(stream) => {
                        waiting_shown = false;
                        if let Ok(c) = stream.try_clone() {
                            lock(&usb.streams).insert(id, c);
                        }
                        post_usb_status("Câble USB : synchronisation avec l'iPhone…".into());
                        let started = std::time::Instant::now();
                        usb.notice.store(false, Ordering::SeqCst);
                        let _ = service.serve(stream, Some(USB_DEVICE.into()));
                        lock(&usb.streams).remove(&id);
                        if attached.load(Ordering::SeqCst) && !usb.notice.load(Ordering::SeqCst) {
                            post_usb_status("Câble USB : iPhone branché, à jour.".into());
                        }
                        // Petite pause avant de rouvrir (plus longue si la connexion a été
                        // refusée tout de suite, par exemple pendant une autre synchro).
                        let pause = if started.elapsed() < Duration::from_secs(2) { 3 } else { 1 };
                        std::thread::sleep(Duration::from_secs(pause));
                    }
                    Err(_) => {
                        if !waiting_shown {
                            waiting_shown = true;
                            post_usb_status(
                                "Câble USB : iPhone branché. Ouvre onde sur l'iPhone pour synchroniser."
                                    .into(),
                            );
                        }
                        // Aucun événement ne signale l'ouverture de l'app : nouvel essai dans
                        // 3 s (un simple appel local), seulement tant que l'iPhone est branché.
                        std::thread::sleep(Duration::from_secs(3));
                    }
                }
            }
        });
}
