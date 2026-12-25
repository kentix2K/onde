//! Garde-fous et récupération iPhone → PC, de bout en bout sur la machine (vrai serveur, vrai
//! client, vrais fichiers dans des dossiers temporaires). La connexion est servie comme celle
//! du câble USB (`trusted`).

#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use onde_sync::client::{self, Conn, RecoverSource, SyncError};
use onde_sync::manifest::{Entry, Manifest, Snapshot};
use onde_sync::recover::{Recovered, Target};
use onde_sync::server::{Device, Provider, Service};
use onde_sync::userdata::{PcState, PhoneChanges};

struct Fake {
    snap: Mutex<Arc<Snapshot>>,
    target: Mutex<Option<Target>>,
    done: Mutex<Option<Recovered>>,
}

impl Provider for Fake {
    fn name(&self) -> String {
        "PC de test".into()
    }
    fn snapshot(&self) -> Arc<Snapshot> {
        self.snap.lock().unwrap().clone()
    }
    fn exchange(&self, _device: &str, _changes: PhoneChanges) -> PcState {
        PcState::default()
    }
    fn devices_changed(&self, _devices: &[Device]) {}
    fn recovery(&self) -> Option<Target> {
        self.target.lock().unwrap().clone()
    }
    fn recovered(&self, r: Recovered) {
        *self.target.lock().unwrap() = None;
        *self.done.lock().unwrap() = Some(r);
    }
}

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("onde-recup-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Tous les fichiers d'un dossier (chemin relatif → contenu), pour vérifier que rien n'a bougé.
fn snapshot_dir(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                let rel = p.strip_prefix(dir).unwrap().to_string_lossy().into_owned();
                out.insert(rel, std::fs::read(&p).unwrap());
            }
        }
    }
    out
}

/// Un téléphone déjà synchronisé : `n` morceaux reçus du PC (avec liste, pochette, paroles)
/// et un fichier copié à la main dans ses documents.
fn make_phone(sync_dir: &Path, docs: &Path, n: usize) -> Vec<Entry> {
    std::fs::create_dir_all(sync_dir.join("covers")).unwrap();
    std::fs::create_dir_all(sync_dir.join("lyrics")).unwrap();
    let mut entries = Vec::new();
    for i in 0..n {
        let key = onde_sync::key_for_path(&format!("C:\\Ancien PC\\morceau {i}.flac"));
        let size = 1000 + i * 200_003;
        let data: Vec<u8> = (0..size).map(|j| ((j * 13 + i) % 251) as u8).collect();
        let e = Entry {
            key: key.clone(),
            ext: "flac".into(),
            size: size as u64,
            mtime_ns: 1_700_000_000_000_000_000 + i as i64 * 100,
            duration_ms: 1000,
            track_no: i as u16 + 1,
            cover: "00000000000000c0".into(),
            title: format!("Titre {i}"),
            artist: "Artiste".into(),
            album: "Album".into(),
            ..Default::default()
        };
        std::fs::write(sync_dir.join(e.file_name()), &data).unwrap();
        entries.push(e);
    }
    std::fs::write(
        sync_dir.join("covers").join("00000000000000c0.jpg"),
        b"jpeg",
    )
    .unwrap();
    std::fs::write(
        sync_dir
            .join("lyrics")
            .join(format!("{}.lrc", entries[0].key)),
        b"[00:01.00]la la",
    )
    .unwrap();
    std::fs::write(
        sync_dir.join("manifest.tsv"),
        Manifest {
            entries: entries.clone(),
        }
        .to_text(),
    )
    .unwrap();
    std::fs::create_dir_all(docs.join("Perso")).unwrap();
    std::fs::write(docs.join("Perso").join("démo.mp3"), b"mp3 a moi").unwrap();
    entries
}

/// Sert une connexion « câble USB » dans un thread ; renvoie la connexion côté téléphone.
fn usb_pair(service: &Service) -> (Conn, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let svc = service.clone();
    let h = std::thread::spawn(move || {
        let (s, _) = listener.accept().unwrap();
        let _ = svc.serve(s, Some("iPhone (câble USB)".into()));
    });
    let c = Conn::from_stream(TcpStream::connect(addr).unwrap()).unwrap();
    (c, h)
}

#[test]
fn empty_pc_never_erases_the_phone() {
    let root = temp("garde");
    let (sync_dir, docs) = (root.join("phone"), root.join("docs"));
    make_phone(&sync_dir, &docs, 3);
    let before = snapshot_dir(&sync_dir);
    let fake = Arc::new(Fake {
        snap: Mutex::new(Arc::new(Snapshot::default())),
        target: Mutex::new(None),
        done: Mutex::new(None),
    });
    let service = Service::new(fake.clone(), Vec::new());
    let cancel = AtomicBool::new(false);

    // 1. PC vide : il refuse d'envoyer sa liste (protège aussi les anciennes apps iPhone).
    let (mut c, h) = usb_pair(&service);
    let r = client::sync_conn(
        &mut c,
        "",
        "iPhone",
        &sync_dir,
        &PhoneChanges::default(),
        false,
        &cancel,
        |_| {},
    );
    assert!(
        matches!(&r, Err(SyncError::Refused(m)) if m.contains("vide")),
        "{r:?}"
    );
    c.bye();
    h.join().unwrap();
    assert_eq!(snapshot_dir(&sync_dir), before);

    // 2. PC qui n'a qu'un morceau étranger : le téléphone refuse lui-même de tout retirer.
    let other = root.join("autre.flac");
    std::fs::write(&other, b"x").unwrap();
    let mut snap = Snapshot::default();
    let key = onde_sync::key_for_path(&other.to_string_lossy());
    snap.manifest_text = Manifest {
        entries: vec![Entry {
            key: key.clone(),
            ext: "flac".into(),
            size: 1,
            ..Default::default()
        }],
    }
    .to_text();
    snap.files.insert(key, other);
    *fake.snap.lock().unwrap() = Arc::new(snap);
    let (mut c, h) = usb_pair(&service);
    let r = client::sync_conn(
        &mut c,
        "",
        "iPhone",
        &sync_dir,
        &PhoneChanges::default(),
        false,
        &cancel,
        |_| {},
    );
    assert!(
        matches!(
            r,
            Err(SyncError::WouldErase {
                remove: 3,
                total: 3
            })
        ),
        "{r:?}"
    );
    c.bye();
    h.join().unwrap();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn phone_with_many_tracks_refuses_mass_removal() {
    let root = temp("masse");
    let (sync_dir, docs) = (root.join("phone"), root.join("docs"));
    let entries = make_phone(&sync_dir, &docs, 30);
    let before = snapshot_dir(&sync_dir);
    // Le PC n'a plus que 5 des 30 morceaux (mêmes clés) : 25 seraient retirés.
    let mut snap = Snapshot {
        manifest_text: Manifest {
            entries: entries[..5].to_vec(),
        }
        .to_text(),
        ..Default::default()
    };
    for e in &entries[..5] {
        snap.files
            .insert(e.key.clone(), sync_dir.join(e.file_name()));
    }
    let fake = Arc::new(Fake {
        snap: Mutex::new(Arc::new(snap)),
        target: Mutex::new(None),
        done: Mutex::new(None),
    });
    let service = Service::new(fake, Vec::new());
    let cancel = AtomicBool::new(false);
    let (mut c, h) = usb_pair(&service);
    let r = client::sync_conn(
        &mut c,
        "",
        "iPhone",
        &sync_dir,
        &PhoneChanges::default(),
        false,
        &cancel,
        |_| {},
    );
    assert!(
        matches!(
            r,
            Err(SyncError::WouldErase {
                remove: 25,
                total: 30
            })
        ),
        "{r:?}"
    );
    c.bye();
    h.join().unwrap();
    assert_eq!(snapshot_dir(&sync_dir), before);

    // Confirmé par l'utilisateur : la synchro retire les 25 morceaux.
    let (mut c, h) = usb_pair(&service);
    let out = client::sync_conn(
        &mut c,
        "",
        "iPhone",
        &sync_dir,
        &PhoneChanges::default(),
        true,
        &cancel,
        |_| {},
    )
    .unwrap();
    assert_eq!(out.removed, 25);
    c.bye();
    h.join().unwrap();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn recovery_copies_everything_and_touches_nothing_on_the_phone() {
    let root = temp("copie");
    let (sync_dir, docs) = (root.join("phone"), root.join("docs"));
    let pc_music = root.join("Musique PC");
    let pc_lyrics = root.join("paroles PC");
    let entries = make_phone(&sync_dir, &docs, 4);
    let phone_before = (snapshot_dir(&sync_dir), snapshot_dir(&docs));
    // Un fichier de l'utilisateur déjà là, au même nom qu'un morceau : jamais écrasé.
    std::fs::create_dir_all(pc_music.join("Artiste").join("Album")).unwrap();
    std::fs::write(
        pc_music
            .join("Artiste")
            .join("Album")
            .join("02 Titre 1.flac"),
        b"a moi",
    )
    .unwrap();
    // Reprise : le premier morceau était à moitié reçu lors d'une tentative précédente.
    let first = std::fs::read(sync_dir.join(entries[0].file_name())).unwrap();
    std::fs::write(
        pc_music
            .join("Artiste")
            .join("Album")
            .join("01 Titre 0.flac.part"),
        &first[..first.len() / 2],
    )
    .unwrap();

    let fake = Arc::new(Fake {
        snap: Mutex::new(Arc::new(Snapshot::default())),
        target: Mutex::new(Some(Target {
            music: pc_music.clone(),
            lyrics: pc_lyrics.clone(),
        })),
        done: Mutex::new(None),
    });
    let service = Service::new(fake.clone(), Vec::new());
    let cancel = AtomicBool::new(false);

    // Une ancienne app iPhone (synchro normale) est refusée sans rien toucher.
    let (mut c, h) = usb_pair(&service);
    let r = client::sync_conn(
        &mut c,
        "",
        "iPhone",
        &sync_dir,
        &PhoneChanges::default(),
        false,
        &cancel,
        |_| {},
    );
    assert!(matches!(r, Err(SyncError::RecoveryPending)), "{r:?}");
    assert!(c.manifest().is_err());
    c.bye();
    h.join().unwrap();

    // Récupération.
    let fav = sync_dir
        .join(entries[2].file_name())
        .to_string_lossy()
        .into_owned();
    let doc = docs
        .join("Perso")
        .join("démo.mp3")
        .to_string_lossy()
        .into_owned();
    let src = RecoverSource {
        docs_dir: Some(docs.clone()),
        favorites: vec![fav],
        playlists: vec![("Soirée".into(), vec![doc])],
    };
    let (mut c, h) = usb_pair(&service);
    let hello = c.hello_full("", "iPhone").unwrap();
    assert!(hello.recover);
    let out = client::recover_after_hello(&mut c, hello.pc_name, &sync_dir, &src, &cancel, |_| {})
        .unwrap();
    assert_eq!((out.tracks, out.missing, out.sent), (5, 0, 5));
    c.bye();
    h.join().unwrap();

    // Rien n'a changé sur le téléphone.
    assert_eq!((snapshot_dir(&sync_dir), snapshot_dir(&docs)), phone_before);

    // Sur le PC : fichiers identiques sous des noms lisibles, l'ancien fichier intact.
    let album = pc_music.join("Artiste").join("Album");
    assert_eq!(std::fs::read(album.join("01 Titre 0.flac")).unwrap(), first);
    assert_eq!(
        std::fs::read(album.join("02 Titre 1.flac")).unwrap(),
        b"a moi"
    );
    assert_eq!(
        std::fs::read(album.join("02 Titre 1 (2).flac")).unwrap(),
        std::fs::read(sync_dir.join(entries[1].file_name())).unwrap()
    );
    assert_eq!(
        std::fs::read(
            pc_music
                .join("Fichiers de l'iPhone")
                .join("Perso")
                .join("démo.mp3")
        )
        .unwrap(),
        b"mp3 a moi"
    );
    assert!(
        pc_music
            .join("Pochettes")
            .join("00000000000000c0.jpg")
            .is_file()
    );
    // Même date qu'à l'origine (le téléphone reconnaîtra le fichier).
    let m = std::fs::metadata(album.join("01 Titre 0.flac")).unwrap();
    let ns = m
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos() as i64;
    assert_eq!(ns, entries[0].mtime_ns);
    // Paroles rangées avec celles du PC, sous la clé du nouveau chemin.
    let lrc = pc_lyrics.join(format!(
        "{}.lrc",
        onde_sync::key_for_path(&album.join("01 Titre 0.flac").to_string_lossy())
    ));
    assert_eq!(std::fs::read(lrc).unwrap(), b"[00:01.00]la la");

    // Index, favoris et playlists traduits en chemins du PC.
    let idx = onde_import::iphone::load(&pc_music);
    assert_eq!(idx.len(), 5);
    let rec = fake.done.lock().unwrap().clone().unwrap();
    assert_eq!(
        rec.favorites,
        vec![album.join("03 Titre 2.flac").to_string_lossy().into_owned()]
    );
    assert_eq!(rec.playlists[0].0, "Soirée");
    assert_eq!(rec.playlists[0].1.len(), 1);
    assert!(fake.recovery().is_none());

    // L'overlay du scan reprend les titres, et la clé du téléphone est gardée.
    let (overlay, ext) = onde_import::external::collect(std::slice::from_ref(&pc_music));
    let overlay = overlay.unwrap();
    assert_eq!(
        overlay.get(&album.join("01 Titre 0.flac")).unwrap().title,
        "Titre 0"
    );
    assert!(
        ext.phone_keys
            .contains(&(album.join("01 Titre 0.flac"), Some(entries[0].key.clone())))
    );
    assert!(
        ext.phone_keys.contains(&(
            pc_music
                .join("Fichiers de l'iPhone")
                .join("Perso")
                .join("démo.mp3"),
            None
        ))
    );

    // Une deuxième récupération ne renvoie rien de plus.
    *fake.target.lock().unwrap() = Some(Target {
        music: pc_music.clone(),
        lyrics: pc_lyrics.clone(),
    });
    let (mut c, h) = usb_pair(&service);
    let hello = c.hello_full("", "iPhone").unwrap();
    let out = client::recover_after_hello(&mut c, hello.pc_name, &sync_dir, &src, &cancel, |_| {})
        .unwrap();
    assert_eq!((out.tracks, out.sent), (5, 0));
    c.bye();
    h.join().unwrap();
    let _ = std::fs::remove_dir_all(&root);
}
