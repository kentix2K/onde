//! Client de synchronisation (côté téléphone) : recherche du PC, appairage, synchronisation.
//!
//! Les fichiers reçus vont dans un dossier réservé à onde (`dir`) : `<clé>.<ext>` pour la
//! musique, `covers/<clé>.jpg` pour les pochettes, `manifest.tsv` pour la dernière liste
//! reçue (elle donne titres et artistes au scan). Seuls les fichiers de ce dossier qui
//! ressemblent à ces noms sont supprimés : jamais autre chose.

use std::collections::{HashMap, HashSet};
use std::io::{self, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use onde_library::{ExternalMeta, Overlay};

use crate::manifest::Manifest;
use crate::userdata::{PcState, PhoneChanges};
use crate::wire::{read_header, read_payload, write_msg};
use crate::{PROTOCOL, is_key};

#[derive(Debug)]
pub enum SyncError {
    Io(io::Error),
    /// Le PC a refusé (message du serveur).
    Refused(String),
    /// Le PC ne reconnaît plus ce téléphone : il faut refaire l'appairage.
    NotPaired,
    Cancelled,
    /// Garde-fou : la synchro retirerait d'un coup l'essentiel de la musique du téléphone
    /// (PC vide ou presque, après une réinstallation par exemple). Rien n'a été touché.
    WouldErase {
        remove: usize,
        total: usize,
    },
    /// Le PC attend une récupération (par câble seulement) : pas de synchro.
    RecoveryPending,
}

impl std::fmt::Display for SyncError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SyncError::Io(e) => write!(f, "connexion au PC impossible : {e}"),
            SyncError::Refused(m) => write!(f, "refusé par le PC : {m}"),
            SyncError::NotPaired => write!(f, "ce téléphone n'est plus associé au PC"),
            SyncError::Cancelled => write!(f, "synchronisation interrompue"),
            SyncError::WouldErase { remove, total } => write!(
                f,
                "le PC n'a pas {remove} des {total} morceaux de l'iPhone : rien n'a été retiré"
            ),
            SyncError::RecoveryPending => write!(
                f,
                "le PC attend de récupérer la musique de l'iPhone : branche-le par câble"
            ),
        }
    }
}

impl From<io::Error> for SyncError {
    fn from(e: io::Error) -> Self {
        SyncError::Io(e)
    }
}

/// Une connexion au serveur du PC.
pub struct Conn {
    reader: BufReader<TcpStream>,
    writer: TcpStream,
}

impl Conn {
    pub fn connect(addr: SocketAddr, timeout: Duration) -> io::Result<Conn> {
        Conn::from_stream(TcpStream::connect_timeout(&addr, timeout)?)
    }

    /// Connexion déjà ouverte (ex. : ouverte par le PC à travers le câble USB).
    pub fn from_stream(s: TcpStream) -> io::Result<Conn> {
        s.set_read_timeout(Some(Duration::from_secs(30)))?;
        s.set_write_timeout(Some(Duration::from_secs(30)))?;
        let _ = s.set_nodelay(true);
        Ok(Conn {
            reader: BufReader::with_capacity(256 * 1024, s.try_clone()?),
            writer: s,
        })
    }

    /// Le flux sous-jacent (pour le fermer depuis un autre thread).
    pub fn stream(&self) -> io::Result<TcpStream> {
        self.writer.try_clone()
    }

    /// Attend (sans limite, sans réveil) que l'autre côté ferme la connexion.
    pub fn wait_closed(&mut self) {
        let _ = self.writer.set_read_timeout(None);
        let mut buf = [0u8; 64];
        while matches!(self.reader.read(&mut buf), Ok(n) if n > 0) {}
    }

    /// Envoie une requête ; attend `OK` (données) ou `ERR` (message).
    fn request(&mut self, verb: &str, payload: &[u8]) -> Result<Vec<u8>, SyncError> {
        write_msg(&mut self.writer, verb, payload)?;
        let (status, len) = read_header(&mut self.reader)?;
        let data = read_payload(&mut self.reader, len)?;
        match status.as_str() {
            "OK" => Ok(data),
            _ => Err(SyncError::Refused(
                String::from_utf8_lossy(&data).into_owned(),
            )),
        }
    }

    /// `HELLO` : renvoie (nom du PC, ce téléphone est-il reconnu ?).
    pub fn hello(&mut self, token: &str, device: &str) -> Result<(String, bool), SyncError> {
        self.hello_full(token, device)
            .map(|h| (h.pc_name, h.authorized))
    }

    /// `HELLO`, avec la demande éventuelle de récupération du PC.
    pub fn hello_full(&mut self, token: &str, device: &str) -> Result<Hello, SyncError> {
        let reply = self.request(
            "HELLO",
            format!("{PROTOCOL}\n{token}\n{device}\n").as_bytes(),
        )?;
        let text = String::from_utf8_lossy(&reply);
        let mut l = text.lines();
        if l.next() != Some(PROTOCOL) {
            return Err(SyncError::Refused("version du protocole différente".into()));
        }
        let pc_name = l.next().unwrap_or("PC").to_string();
        let authorized = l.next() == Some("1");
        Ok(Hello {
            pc_name,
            authorized,
            recover: l.next() == Some("recover"),
        })
    }

    /// Envoie (récupération) la suite du fichier local `path` à partir de `offset`.
    fn send_file(
        &mut self,
        key: &str,
        offset: u64,
        path: &Path,
        cancel: &AtomicBool,
        mut progress: impl FnMut(u64),
    ) -> Result<(), SyncError> {
        let mut f = std::fs::File::open(path)?;
        let size = f.metadata()?.len();
        let offset = offset.min(size);
        std::io::Seek::seek(&mut f, std::io::SeekFrom::Start(offset))?;
        let line = format!("{key} {offset}\n");
        let remaining = size - offset;
        self.writer
            .write_all(format!("RFILE {}\n{line}", line.len() as u64 + remaining).as_bytes())?;
        let mut buf = vec![0u8; 256 * 1024];
        let mut left = remaining;
        while left > 0 {
            if cancel.load(Ordering::Relaxed) {
                return Err(SyncError::Cancelled);
            }
            let want = left.min(buf.len() as u64) as usize;
            let n = f.read(&mut buf[..want])?;
            if n == 0 {
                return Err(SyncError::Io(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "fichier raccourci pendant l'envoi",
                )));
            }
            self.writer.write_all(&buf[..n])?;
            left -= n as u64;
            progress(n as u64);
        }
        self.writer.flush()?;
        let (status, len) = read_header(&mut self.reader)?;
        let data = read_payload(&mut self.reader, len)?;
        match status.as_str() {
            "OK" => Ok(()),
            _ => Err(SyncError::Refused(
                String::from_utf8_lossy(&data).into_owned(),
            )),
        }
    }

    /// Appairage avec le code affiché par le PC ; renvoie le jeton à conserver.
    pub fn pair(&mut self, code: &str, device: &str) -> Result<String, SyncError> {
        let reply = self.request("PAIR", format!("{code}\n{device}\n").as_bytes())?;
        let token = String::from_utf8_lossy(&reply).trim().to_string();
        if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(SyncError::Refused("réponse inattendue".into()));
        }
        Ok(token)
    }

    pub fn manifest(&mut self) -> Result<Manifest, SyncError> {
        let data = self.request("MANIFEST", b"")?;
        Manifest::from_text(&String::from_utf8_lossy(&data))
            .ok_or_else(|| SyncError::Refused("liste illisible".into()))
    }

    /// Télécharge la suite d'un fichier (à partir de `offset`) dans `out`.
    fn file(
        &mut self,
        key: &str,
        offset: u64,
        out: &mut impl Write,
        cancel: &AtomicBool,
        mut progress: impl FnMut(u64),
    ) -> Result<u64, SyncError> {
        write_msg(
            &mut self.writer,
            "FILE",
            format!("{key}\n{offset}\n").as_bytes(),
        )?;
        let (status, len) = read_header(&mut self.reader)?;
        if status != "OK" {
            let msg = read_payload(&mut self.reader, len)?;
            return Err(SyncError::Refused(
                String::from_utf8_lossy(&msg).into_owned(),
            ));
        }
        let mut left = len;
        let mut buf = vec![0u8; 256 * 1024];
        while left > 0 {
            if cancel.load(Ordering::Relaxed) {
                return Err(SyncError::Cancelled);
            }
            let want = left.min(buf.len() as u64) as usize;
            let n = self.reader.read(&mut buf[..want])?;
            if n == 0 {
                return Err(SyncError::Io(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "transfert coupé",
                )));
            }
            out.write_all(&buf[..n])?;
            left -= n as u64;
            progress(n as u64);
        }
        Ok(len)
    }

    fn cover(&mut self, key: &str) -> Result<Vec<u8>, SyncError> {
        self.request("COVER", format!("{key}\n").as_bytes())
    }

    pub fn userdata(&mut self, changes: &PhoneChanges) -> Result<PcState, SyncError> {
        let data = self.request("USERDATA", changes.to_text().as_bytes())?;
        Ok(PcState::from_text(&String::from_utf8_lossy(&data)))
    }

    /// Envoie le journal de diagnostic du téléphone au PC (qui le range dans ses données).
    /// Un PC plus ancien ne connaît pas la commande : l'erreur est sans conséquence.
    pub fn diag(&mut self, text: &str) -> Result<(), SyncError> {
        self.request("DIAG", text.as_bytes()).map(|_| ())
    }

    pub fn bye(&mut self) {
        let _ = self.request("BYE", b"");
    }
}

/// Réponse à `HELLO`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hello {
    pub pc_name: String,
    pub authorized: bool,
    /// Le PC demande à récupérer la musique du téléphone (câble USB seulement).
    pub recover: bool,
}

/// Un PC trouvé sur le réseau.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub addr: SocketAddr,
    pub name: String,
}

/// Adresse IPv4 locale de l'interface qui sert au réseau local (aucun paquet n'est envoyé :
/// `connect` sur UDP ne fait que choisir la route).
pub fn local_ipv4() -> Option<Ipv4Addr> {
    let s = UdpSocket::bind(("0.0.0.0", 0)).ok()?;
    s.connect(("192.168.0.1", 9)).ok()?;
    match s.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_unspecified() => Some(ip),
        _ => None,
    }
}

/// Le réseau ressemble-t-il à un réseau domestique (box) ? Sur un grand réseau (école,
/// entreprise, `10.x.x.x`), parcourir les adresses voisines ressemble à un balayage de ports
/// et peut être signalé par la sécurité du réseau : on ne le fait pas.
pub fn home_network(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    a == 192 && b == 168
}

/// Cherche les PC qui font tourner onde : d'abord les adresses données (`hints`), puis, sur
/// un réseau domestique seulement, le sous-réseau local (/24), en parallèle (environ 1 s).
pub fn discover(port: u16, hints: &[IpAddr]) -> Vec<Found> {
    let mut candidates: Vec<IpAddr> = hints.to_vec();
    if let Some(ip) = local_ipv4().filter(|ip| home_network(*ip)) {
        let [a, b, c, _] = ip.octets();
        candidates.extend((1..=254).map(|d| IpAddr::V4(Ipv4Addr::new(a, b, c, d))));
    }
    candidates.push(IpAddr::V4(Ipv4Addr::LOCALHOST));
    let mut seen = HashSet::new();
    candidates.retain(|ip| seen.insert(*ip));

    let found = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        // 4 adresses par thread : ~64 threads, environ 1 s pour tout le sous-réseau.
        for chunk in candidates.chunks(4) {
            let found = &found;
            s.spawn(move || {
                for &ip in chunk {
                    let addr = SocketAddr::new(ip, port);
                    if let Ok(mut c) = Conn::connect(addr, Duration::from_millis(300)) {
                        let _ = c.writer.set_read_timeout(Some(Duration::from_secs(2)));
                        if let Ok((name, _)) = c.hello("", "") {
                            c.bye();
                            if let Ok(mut f) = found.lock() {
                                f.push(Found { addr, name });
                            }
                        }
                    }
                }
            });
        }
    });
    let mut out = found.into_inner().unwrap_or_default();
    // Un même PC vu par 127.0.0.1 et par son adresse : on garde l'adresse réseau.
    out.sort_by_key(|f| f.addr.ip().is_loopback());
    let mut names = HashSet::new();
    out.retain(|f| names.insert(f.name.clone()));
    out
}

/// Avancement d'une synchronisation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Progress {
    Connecting,
    Comparing,
    Downloading {
        file: usize,
        files: usize,
        bytes: u64,
        total_bytes: u64,
    },
    Covers,
    Finishing,
    /// Récupération : envoi de la musique du téléphone vers le PC.
    Sending {
        file: usize,
        files: usize,
        bytes: u64,
        total_bytes: u64,
    },
}

#[derive(Debug, Clone, Default)]
pub struct Outcome {
    pub pc_name: String,
    pub manifest: Manifest,
    pub pc: PcState,
    pub tracks: usize,
    pub downloaded: usize,
    pub removed: usize,
    pub bytes: u64,
}

const MANIFEST_FILE: &str = "manifest.tsv";

fn write_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, data)?;
    std::fs::rename(tmp, path)
}

/// Sous-dossier des paroles reçues du PC.
pub const LYRICS_DIR: &str = "lyrics";

/// Met le dossier des paroles au niveau de la liste du PC (`clé taille` par ligne) : reçoit
/// celles qui manquent ou dont la taille a changé, supprime celles que le PC n'a plus.
fn sync_lyrics(c: &mut Conn, dir: &Path, list: &str) -> Result<(), SyncError> {
    let wanted: HashMap<&str, u64> = list
        .lines()
        .filter_map(|l| {
            let (key, size) = l.split_once(' ')?;
            Some((key, size.parse().ok()?))
        })
        .filter(|(key, size)| is_key(key) && *size <= onde_core::lyrics::MAX_BYTES as u64)
        .collect();
    std::fs::create_dir_all(dir)?;
    let mut present: HashMap<String, u64> = HashMap::new();
    for e in std::fs::read_dir(dir)?.flatten() {
        let Some(name) = e.file_name().to_str().map(str::to_string) else {
            continue;
        };
        let Some(key) = name.strip_suffix(".lrc").filter(|k| is_key(k)) else {
            continue;
        };
        if wanted.contains_key(key) {
            present.insert(key.to_string(), e.metadata().map_or(0, |m| m.len()));
        } else {
            let _ = std::fs::remove_file(e.path());
        }
    }
    for (key, size) in &wanted {
        if present.get(*key) == Some(size) {
            continue;
        }
        match c.request("LYRIC", format!("{key}\n").as_bytes()) {
            Ok(bytes) if bytes.len() <= onde_core::lyrics::MAX_BYTES => {
                write_atomic(&dir.join(format!("{key}.lrc")), &bytes)?;
            }
            Ok(_) | Err(SyncError::Refused(_)) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Fichier de paroles d'un morceau synchronisé (`<dossier>/lyrics/<nom sans extension>.lrc`).
pub fn lyrics_path(track: &Path) -> Option<PathBuf> {
    let stem = track.file_stem()?;
    let mut name = stem.to_os_string();
    name.push(".lrc");
    Some(track.parent()?.join(LYRICS_DIR).join(name))
}

/// Nom d'un fichier géré par la synchronisation (`<clé>.<ext>` ou `<clé>.<ext>.part`) ?
fn is_managed(name: &str) -> Option<&str> {
    let key = name.split('.').next()?;
    is_key(key).then_some(key)
}

/// Synchronise le dossier `dir` avec le PC `addr` (réseau).
#[allow(clippy::too_many_arguments)]
pub fn sync(
    addr: SocketAddr,
    token: &str,
    device: &str,
    dir: &Path,
    changes: &PhoneChanges,
    allow_removal: bool,
    cancel: &AtomicBool,
    mut progress: impl FnMut(Progress),
) -> Result<Outcome, SyncError> {
    progress(Progress::Connecting);
    let mut c = Conn::connect(addr, Duration::from_secs(3))?;
    let out = sync_conn(
        &mut c,
        token,
        device,
        dir,
        changes,
        allow_removal,
        cancel,
        progress,
    )?;
    c.bye();
    Ok(out)
}

/// Synchronisation sur une connexion déjà ouverte (réseau ou câble USB). La connexion reste
/// ouverte ensuite (USB : on la garde jusqu'à ce que le PC la ferme). `allow_removal` :
/// l'utilisateur a confirmé que le PC n'a vraiment plus ces morceaux (lève le garde-fou).
#[allow(clippy::too_many_arguments)]
pub fn sync_conn(
    c: &mut Conn,
    token: &str,
    device: &str,
    dir: &Path,
    changes: &PhoneChanges,
    allow_removal: bool,
    cancel: &AtomicBool,
    progress: impl FnMut(Progress),
) -> Result<Outcome, SyncError> {
    let hello = c.hello_full(token, device)?;
    if !hello.authorized {
        return Err(SyncError::NotPaired);
    }
    if hello.recover {
        return Err(SyncError::RecoveryPending);
    }
    sync_after_hello(
        c,
        hello.pc_name,
        dir,
        changes,
        allow_removal,
        cancel,
        progress,
    )
}

/// Garde-fou : combien de nos fichiers la synchro retirerait, et faut-il refuser ?
/// Refus si le PC n'a plus rien, ou s'il n'a plus plus de la moitié des morceaux du téléphone.
fn erase_check(present: &HashMap<String, u64>, wanted: &HashSet<String>) -> Option<(usize, usize)> {
    let ours: Vec<&String> = present
        .keys()
        .filter(|n| is_managed(n).is_some() && !n.ends_with(".part"))
        .collect();
    let total = ours.len();
    let remove = ours.iter().filter(|n| !wanted.contains(n.as_str())).count();
    let suspicious = remove > 0 && (wanted.is_empty() || remove * 2 > total);
    suspicious.then_some((remove, total))
}

/// Suite de la synchronisation, une fois `HELLO` passé.
pub fn sync_after_hello(
    c: &mut Conn,
    pc_name: String,
    dir: &Path,
    changes: &PhoneChanges,
    allow_removal: bool,
    cancel: &AtomicBool,
    mut progress: impl FnMut(Progress),
) -> Result<Outcome, SyncError> {
    progress(Progress::Comparing);
    let manifest = c.manifest()?;
    let covers_dir = dir.join("covers");
    std::fs::create_dir_all(&covers_dir)?;
    let previous: HashMap<String, (u64, i64)> = std::fs::read_to_string(dir.join(MANIFEST_FILE))
        .ok()
        .and_then(|t| Manifest::from_text(&t))
        .map(|m| {
            m.entries
                .into_iter()
                .map(|e| (e.key, (e.size, e.mtime_ns)))
                .collect()
        })
        .unwrap_or_default();

    // Fichiers déjà présents (taille), et ce qui doit être (re)téléchargé.
    let mut present: HashMap<String, u64> = HashMap::new();
    for e in std::fs::read_dir(dir)?.flatten() {
        if let (Some(name), Ok(meta)) = (e.file_name().to_str().map(str::to_string), e.metadata())
            && meta.is_file()
        {
            present.insert(name, meta.len());
        }
    }
    // Garde-fou, avant tout téléchargement ou suppression : un PC vide ou presque (réinstallé,
    // bibliothèque pas encore rescannée...) ne doit pas vider le téléphone.
    let wanted: HashSet<String> = manifest.entries.iter().map(|e| e.file_name()).collect();
    if !allow_removal && let Some((remove, total)) = erase_check(&present, &wanted) {
        return Err(SyncError::WouldErase { remove, total });
    }
    let todo: Vec<&crate::manifest::Entry> = manifest
        .entries
        .iter()
        .filter(|e| {
            let done = present.get(&e.file_name()) == Some(&e.size);
            // Même taille mais fichier modifié sur le PC (tags réécrits...) : on le reprend.
            let unchanged = previous
                .get(&e.key)
                .is_none_or(|p| *p == (e.size, e.mtime_ns));
            !(done && unchanged)
        })
        .collect();
    let total_bytes: u64 = todo.iter().map(|e| e.size).sum();
    let mut bytes = 0u64;
    let files = todo.len();
    for (i, e) in todo.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err(SyncError::Cancelled);
        }
        let final_path = dir.join(e.file_name());
        let part_path = dir.join(format!("{}.part", e.file_name()));
        let changed = previous
            .get(&e.key)
            .is_some_and(|p| *p != (e.size, e.mtime_ns));
        if changed {
            let _ = std::fs::remove_file(&final_path);
            let _ = std::fs::remove_file(&part_path);
        }
        // Reprise : on repart de la taille déjà reçue.
        let offset = std::fs::metadata(&part_path)
            .map_or(0, |m| m.len())
            .min(e.size);
        let mut out = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&part_path)?;
        bytes += offset;
        progress(Progress::Downloading {
            file: i + 1,
            files,
            bytes,
            total_bytes,
        });
        let mut last_report = bytes;
        c.file(&e.key, offset, &mut out, cancel, |n| {
            bytes += n;
            if bytes - last_report > 1024 * 1024 {
                last_report = bytes;
                progress(Progress::Downloading {
                    file: i + 1,
                    files,
                    bytes,
                    total_bytes,
                });
            }
        })?;
        out.flush()?;
        drop(out);
        if std::fs::metadata(&part_path).map_or(0, |m| m.len()) == e.size {
            std::fs::rename(&part_path, &final_path)?;
        } else {
            // Taille inattendue (fichier changé sur le PC) : on recommencera la prochaine fois.
            let _ = std::fs::remove_file(&part_path);
        }
    }

    // Pochettes manquantes.
    progress(Progress::Covers);
    let wanted_covers: HashSet<&str> = manifest
        .entries
        .iter()
        .map(|e| e.cover.as_str())
        .filter(|k| !k.is_empty())
        .collect();
    for k in &wanted_covers {
        let p = covers_dir.join(format!("{k}.jpg"));
        if !p.exists()
            && let Ok(bytes) = c.cover(k)
        {
            write_atomic(&p, &bytes)?;
        }
    }

    // Miroir : ce que le PC n'a plus est supprimé (seulement nos propres fichiers).
    progress(Progress::Finishing);
    let mut removed = 0;
    for e in std::fs::read_dir(dir)?.flatten() {
        let Some(name) = e.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if e.path().is_file()
            && is_managed(&name).is_some()
            && !wanted.contains(&name)
            && !name.ends_with(".part")
        {
            if std::fs::remove_file(e.path()).is_ok() {
                removed += 1;
            }
        } else if name.ends_with(".part")
            && is_managed(&name).is_some()
            && !wanted.contains(name.trim_end_matches(".part"))
        {
            let _ = std::fs::remove_file(e.path());
        }
    }
    for e in std::fs::read_dir(&covers_dir)?.flatten() {
        if let Some(name) = e.file_name().to_str()
            && let Some(key) = name.strip_suffix(".jpg")
            && is_key(key)
            && !wanted_covers.contains(key)
        {
            let _ = std::fs::remove_file(e.path());
        }
    }

    // Paroles synchronisées (`lyrics/<clé>.lrc`). Un PC plus ancien ne connaît pas la
    // commande : on ne touche alors à rien.
    match c.request("LYRICS", b"") {
        Ok(list) => sync_lyrics(c, &dir.join(LYRICS_DIR), &String::from_utf8_lossy(&list))?,
        Err(SyncError::Refused(_)) => {}
        Err(e) => return Err(e),
    }

    let pc = c.userdata(changes)?;
    write_atomic(&dir.join(MANIFEST_FILE), manifest.to_text().as_bytes())?;
    Ok(Outcome {
        pc_name,
        pc,
        manifest: manifest.clone(),
        tracks: manifest.entries.len(),
        downloaded: files,
        removed,
        bytes,
    })
}

/// Ce que le téléphone envoie au PC pendant une récupération, en plus de sa musique.
#[derive(Debug, Clone, Default)]
pub struct RecoverSource {
    /// Fichiers copiés à la main dans l'app (dossier « Documents » de l'iPhone).
    pub docs_dir: Option<PathBuf>,
    /// Favoris et playlists du téléphone, en chemins locaux.
    pub favorites: Vec<String>,
    pub playlists: Vec<(String, Vec<String>)>,
}

/// Bilan d'une récupération, côté téléphone.
#[derive(Debug, Clone, Default)]
pub struct RecoverOutcome {
    pub pc_name: String,
    /// Fichiers présents sur le PC à la fin / non reçus.
    pub tracks: usize,
    pub missing: usize,
    pub sent: usize,
    pub bytes: u64,
}

/// Récupération (le PC l'a demandée dans sa réponse à `HELLO`) : envoie au PC la musique,
/// les pochettes, les paroles, les favoris et les playlists du téléphone. **Lecture seule** :
/// rien n'est modifié ni supprimé sur le téléphone. Reprend là où elle s'était arrêtée.
pub fn recover_after_hello(
    c: &mut Conn,
    pc_name: String,
    dir: &Path,
    src: &RecoverSource,
    cancel: &AtomicBool,
    mut progress: impl FnMut(Progress),
) -> Result<RecoverOutcome, SyncError> {
    progress(Progress::Comparing);
    let (items, files, keys) = crate::recover::phone_items(dir, src.docs_dir.as_deref());
    let sizes: HashMap<&str, u64> = items.iter().map(|i| (i.key(), i.size())).collect();
    let reply = c.request("RLIST", crate::recover::list_to_text(&items).as_bytes())?;
    let wanted = crate::recover::Wanted::from_text(&String::from_utf8_lossy(&reply));
    let total_bytes: u64 = wanted
        .files
        .iter()
        .map(|(k, off)| sizes.get(k.as_str()).map_or(0, |s| s.saturating_sub(*off)))
        .sum();
    let n = wanted.files.len();
    let mut bytes = 0u64;
    let mut sent = 0;
    for (i, (key, offset)) in wanted.files.iter().enumerate() {
        let Some(path) = files.get(key) else { continue };
        progress(Progress::Sending {
            file: i + 1,
            files: n,
            bytes,
            total_bytes,
        });
        let mut last_report = bytes;
        c.send_file(key, *offset, path, cancel, |k| {
            bytes += k;
            if bytes - last_report > 1024 * 1024 {
                last_report = bytes;
                progress(Progress::Sending {
                    file: i + 1,
                    files: n,
                    bytes,
                    total_bytes,
                });
            }
        })?;
        sent += 1;
    }
    progress(Progress::Covers);
    let send_small =
        |c: &mut Conn, verb: &str, key: &str, file: PathBuf| -> Result<(), SyncError> {
            let Ok(bytes) = std::fs::read(&file) else {
                return Ok(()); // absent sur le téléphone : rien à envoyer
            };
            let mut payload = format!("{key}\n").into_bytes();
            payload.extend_from_slice(&bytes);
            match c.request(verb, &payload) {
                Ok(_) | Err(SyncError::Refused(_)) => Ok(()),
                Err(e) => Err(e),
            }
        };
    for k in &wanted.covers {
        if cancel.load(Ordering::Relaxed) {
            return Err(SyncError::Cancelled);
        }
        send_small(c, "RCOVER", k, dir.join("covers").join(format!("{k}.jpg")))?;
    }
    for k in &wanted.lyrics {
        if cancel.load(Ordering::Relaxed) {
            return Err(SyncError::Cancelled);
        }
        send_small(
            c,
            "RLYRIC",
            k,
            dir.join(LYRICS_DIR).join(format!("{k}.lrc")),
        )?;
    }
    progress(Progress::Finishing);
    let to_keys = |paths: &[String]| -> Vec<String> {
        paths.iter().filter_map(|p| keys.get(p).cloned()).collect()
    };
    let state = PcState {
        favorites: to_keys(&src.favorites),
        playlists: src
            .playlists
            .iter()
            .enumerate()
            .map(|(i, (name, items))| (i as u64 + 1, name.clone(), to_keys(items)))
            .collect(),
    };
    c.request("RUSER", state.to_text().as_bytes())?;
    let done = c.request("RDONE", b"")?;
    let text = String::from_utf8_lossy(&done);
    let mut l = text.lines();
    let tracks = l.next().and_then(|v| v.parse().ok()).unwrap_or(0);
    let missing = l.next().and_then(|v| v.parse().ok()).unwrap_or(0);
    Ok(RecoverOutcome {
        pc_name,
        tracks,
        missing,
        sent,
        bytes,
    })
}

/// Métadonnées des fichiers synchronisés (pour le scan), d'après la dernière liste reçue.
pub fn local_overlay(dir: &Path) -> Option<(Manifest, Overlay)> {
    let manifest = Manifest::from_text(&std::fs::read_to_string(dir.join(MANIFEST_FILE)).ok()?)?;
    let mut o = Overlay::new();
    for e in &manifest.entries {
        let cover = (!e.cover.is_empty())
            .then(|| dir.join("covers").join(format!("{}.jpg", e.cover)))
            .filter(|p| p.exists());
        o.insert(
            dir.join(e.file_name()),
            ExternalMeta {
                title: e.title.clone(),
                artist: e.artist.clone(),
                album: e.album.clone(),
                album_artist: e.album_artist.clone(),
                track_no: e.track_no,
                year: e.year,
                cover,
            },
        );
    }
    Some((manifest, o))
}

/// Chemin local d'un morceau synchronisé (pour traduire favoris et playlists).
pub fn local_path(dir: &Path, manifest: &Manifest, key: &str) -> Option<PathBuf> {
    manifest
        .entries
        .iter()
        .find(|e| e.key == key)
        .map(|e| dir.join(e.file_name()))
}

/// Clé d'un fichier synchronisé à partir de son chemin local.
pub fn key_of_local(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    is_managed(name).map(str::to_string)
}
