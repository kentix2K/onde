//! Synchronisation de bout en bout sur la machine : un vrai serveur TCP (127.0.0.1) et le
//! vrai client, avec de vrais fichiers dans des dossiers temporaires.

#![allow(clippy::unwrap_used)]

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use onde_sync::client::{self, Conn, SyncError};
use onde_sync::manifest::{Entry, Manifest, Snapshot};
use onde_sync::server::{Device, Provider, Server, Service};
use onde_sync::userdata::{PcState, PhoneChanges};

struct Fake {
    snap: Mutex<Arc<Snapshot>>,
    favorites: Mutex<Vec<String>>,
    devices: Mutex<Vec<Device>>,
}

impl Provider for Fake {
    fn name(&self) -> String {
        "PC de test".into()
    }
    fn snapshot(&self) -> Arc<Snapshot> {
        self.snap.lock().unwrap().clone()
    }
    fn exchange(&self, _device: &str, changes: PhoneChanges) -> PcState {
        let mut f = self.favorites.lock().unwrap();
        for (k, on) in changes.favorites {
            f.retain(|x| *x != k);
            if on {
                f.push(k);
            }
        }
        PcState {
            favorites: f.clone(),
            playlists: vec![(1, "Liste".into(), f.clone())],
        }
    }
    fn devices_changed(&self, devices: &[Device]) {
        *self.devices.lock().unwrap() = devices.to_vec();
    }
}

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("onde-sync-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Fichiers « audio » du PC (contenu pseudo-aléatoire de tailles variées).
fn make_pc_files(dir: &Path, n: usize) -> Snapshot {
    let mut snap = Snapshot::default();
    let mut entries = Vec::new();
    for i in 0..n {
        let path = dir.join(format!("morceau {i}.flac"));
        let size = 1000 + i * 300_007;
        let data: Vec<u8> = (0..size).map(|j| ((j * 31 + i * 7) % 251) as u8).collect();
        std::fs::write(&path, &data).unwrap();
        let key = onde_sync::key_for_path(&path.to_string_lossy());
        entries.push(Entry {
            key: key.clone(),
            ext: "flac".into(),
            size: size as u64,
            mtime_ns: 1,
            duration_ms: 1000,
            title: format!("Titre {i}"),
            artist: "Artiste".into(),
            ..Default::default()
        });
        snap.files.insert(key.clone(), path.clone());
        snap.paths.insert(key, path.to_string_lossy().into_owned());
    }
    snap.manifest_text = Manifest { entries }.to_text();
    snap
}

#[test]
fn pair_download_resume_mirror_and_exchange() {
    let pc = temp("pc");
    let phone = temp("phone");
    let snap = make_pc_files(&pc, 4);
    let keys: Vec<String> = Manifest::from_text(&snap.manifest_text)
        .unwrap()
        .entries
        .iter()
        .map(|e| e.key.clone())
        .collect();
    let fake = Arc::new(Fake {
        snap: Mutex::new(Arc::new(snap)),
        favorites: Mutex::new(Vec::new()),
        devices: Mutex::new(Vec::new()),
    });
    // Port de test différent du port par défaut (une vraie appli peut tourner à côté).
    let service = Service::new(fake.clone(), Vec::new());
    let server = Server::start(&service, [127, 0, 0, 1].into(), 47_480).unwrap();
    let addr = SocketAddr::from(([127, 0, 0, 1], server.port()));

    // 1. Sans appairage : le nom seulement, rien d'autre.
    let mut c = Conn::connect(addr, Duration::from_secs(2)).unwrap();
    let (name, ok) = c.hello("", "iPhone").unwrap();
    assert_eq!((name.as_str(), ok), ("PC de test", false));
    assert!(c.manifest().is_err());
    // Appairage fermé : refusé ; ouvert : un mauvais code est refusé, le bon accepté.
    assert!(c.pair("000000", "iPhone").is_err());
    let code = service.begin_pairing().unwrap();
    let wrong = if code == "111111" { "222222" } else { "111111" };
    assert!(c.pair(wrong, "iPhone").is_err());
    let token = c.pair(&code, "iPhone").unwrap();
    assert!(!service.pairing_open());
    assert_eq!(fake.devices.lock().unwrap()[0].token, token);
    c.bye();

    // 2. Faux jeton : refusé.
    let cancel = AtomicBool::new(false);
    let r = client::sync(
        addr,
        "deadbeef",
        "iPhone",
        &phone,
        &PhoneChanges::default(),
        &cancel,
        |_| {},
    );
    assert!(matches!(r, Err(SyncError::NotPaired)));

    // 3. Reprise : un téléchargement interrompu (fichier .part à moitié) est complété.
    let first = Manifest::from_text(&fake.snapshot().manifest_text)
        .unwrap()
        .entries[3]
        .clone();
    let full = std::fs::read(&fake.snapshot().files[&first.key]).unwrap();
    std::fs::write(
        phone.join(format!("{}.part", first.file_name())),
        &full[..full.len() / 2],
    )
    .unwrap();

    let mut changes = PhoneChanges::default();
    changes.favorite(&keys[1], true);
    let out = client::sync(addr, &token, "iPhone", &phone, &changes, &cancel, |_| {}).unwrap();
    assert_eq!(out.downloaded, 4);
    assert_eq!(out.pc.favorites, vec![keys[1].clone()]);
    for (k, p) in &fake.snapshot().files {
        let local = client::local_path(
            &phone,
            &Manifest::from_text(&fake.snapshot().manifest_text).unwrap(),
            k,
        )
        .unwrap();
        assert_eq!(std::fs::read(local).unwrap(), std::fs::read(p).unwrap());
    }
    // Les métadonnées du PC sont disponibles pour le scan du téléphone.
    let (_, overlay) = client::local_overlay(&phone).unwrap();
    assert_eq!(overlay.len(), 4);

    // 4. Deuxième synchronisation : rien à télécharger.
    let out = client::sync(
        addr,
        &token,
        "iPhone",
        &phone,
        &PhoneChanges::default(),
        &cancel,
        |_| {},
    )
    .unwrap();
    assert_eq!(out.downloaded, 0);

    // 5. Un morceau retiré du PC disparaît du téléphone ; un fichier étranger reste.
    std::fs::write(phone.join("note perso.txt"), b"a moi").unwrap();
    let mut m = Manifest::from_text(&fake.snapshot().manifest_text).unwrap();
    let gone = m.entries.remove(0);
    {
        let mut s = (*fake.snapshot()).clone();
        s.manifest_text = m.to_text();
        s.files.remove(&gone.key);
        *fake.snap.lock().unwrap() = Arc::new(s);
    }
    let out = client::sync(
        addr,
        &token,
        "iPhone",
        &phone,
        &PhoneChanges::default(),
        &cancel,
        |_| {},
    )
    .unwrap();
    assert_eq!(out.removed, 1);
    assert!(!phone.join(gone.file_name()).exists());
    assert!(phone.join("note perso.txt").exists());

    // 6. Le téléphone trouve le PC sur 127.0.0.1.
    let found = client::discover(server.port(), &[]);
    assert!(found.iter().any(|f| f.name == "PC de test"));

    drop(server);
    let _ = std::fs::remove_dir_all(&pc);
    let _ = std::fs::remove_dir_all(&phone);
}
