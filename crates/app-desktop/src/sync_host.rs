//! Partage de la bibliothèque avec le téléphone (côté PC) : fait le lien entre le serveur
//! d'`onde-sync` et l'appli.
//!
//! - Le serveur n'écoute que si au moins un téléphone est associé, ou pendant un appairage.
//! - La liste des morceaux (`Snapshot`) est reconstruite hors du thread UI à chaque nouvel
//!   index et quand des pochettes ont été générées.
//! - L'échange des favoris / écoutes / playlists se fait sur le thread UI (c'est là que vivent
//!   ces données) : le thread du serveur y poste la demande et attend la réponse.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use onde_library::Library;
use onde_sync::manifest::{self, Snapshot};
use onde_sync::server::{Device, Provider, Server};
use onde_sync::userdata::{PcState, PhoneChanges};

pub struct PcProvider {
    name: String,
    snapshot: Mutex<Arc<Snapshot>>,
    devices_file: PathBuf,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Provider for PcProvider {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn snapshot(&self) -> Arc<Snapshot> {
        lock(&self.snapshot).clone()
    }

    fn exchange(&self, device: &str, changes: PhoneChanges) -> PcState {
        let (tx, rx) = crossbeam_channel::bounded(1);
        let device = device.to_string();
        crate::app::post(move |a| {
            let _ = tx.send(a.sync_exchange(&device, changes));
        });
        rx.recv_timeout(Duration::from_secs(20)).unwrap_or_default()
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

pub struct SyncHost {
    pub provider: Arc<PcProvider>,
    pub server: Option<Server>,
    pub error: Option<String>,
    pub code: Option<String>,
}

impl SyncHost {
    pub fn new(data_dir: &Path) -> SyncHost {
        let name = std::env::var("COMPUTERNAME")
            .or_else(|_| std::env::var("HOSTNAME"))
            .unwrap_or_else(|_| "PC".into());
        let provider = Arc::new(PcProvider {
            name,
            snapshot: Mutex::new(Arc::new(Snapshot::default())),
            devices_file: data_dir.join("sync-devices.tsv"),
        });
        let mut host = SyncHost {
            provider,
            server: None,
            error: None,
            code: None,
        };
        // Déjà un téléphone associé : on écoute dès le démarrage.
        if !load_devices(&host.provider.devices_file).is_empty() {
            host.ensure_server();
        }
        host
    }

    pub fn ensure_server(&mut self) -> bool {
        if self.server.is_some() {
            return true;
        }
        let devices = load_devices(&self.provider.devices_file);
        // Tests : `ONDE_SYNC_BIND=127.0.0.1` n'écoute que sur la machine (pas de pare-feu).
        let bind = std::env::var("ONDE_SYNC_BIND")
            .ok()
            .and_then(|b| b.parse().ok())
            .unwrap_or_else(|| [0, 0, 0, 0].into());
        match Server::start(
            self.provider.clone(),
            devices,
            bind,
            onde_sync::DEFAULT_PORT,
        ) {
            Ok(s) => {
                self.server = Some(s);
                self.error = None;
                true
            }
            Err(e) => {
                self.error = Some(format!("partage impossible : {e}"));
                false
            }
        }
    }

    /// Reconstruit la liste des morceaux en arrière-plan.
    pub fn rebuild(&self, lib: Arc<Library>, cover_dir: PathBuf) {
        let provider = self.provider.clone();
        let _ = std::thread::Builder::new()
            .name("onde-sync-manifest".into())
            .spawn(move || {
                crate::platform::lower_current_thread_priority();
                let snap = manifest::build(&lib, &cover_dir);
                *lock(&provider.snapshot) = Arc::new(snap);
            });
    }

    pub fn begin_pairing(&mut self) {
        if self.ensure_server() {
            self.code = self.server.as_ref().and_then(Server::begin_pairing);
        }
    }

    pub fn pairing_open(&self) -> bool {
        self.server.as_ref().is_some_and(Server::pairing_open)
    }

    pub fn devices(&self) -> Vec<String> {
        match &self.server {
            Some(s) => s.devices(),
            None => load_devices(&self.provider.devices_file)
                .into_iter()
                .map(|d| d.name)
                .collect(),
        }
    }

    pub fn forget(&mut self, name: &str) {
        if self.ensure_server()
            && let Some(s) = &self.server
        {
            s.forget(name);
            // Plus aucun téléphone : on arrête d'écouter.
            if s.devices().is_empty() && !s.pairing_open() {
                self.server = None;
            }
        }
    }

    /// Port d'écoute affiché à l'utilisateur (aide au dépannage). L'adresse IP n'est pas
    /// affichée : avec un VPN, la route par défaut ne donne pas celle du réseau local.
    pub fn address(&self) -> Option<String> {
        Some(self.server.as_ref()?.port().to_string())
    }
}
