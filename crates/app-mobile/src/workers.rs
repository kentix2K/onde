//! Threads de fond : recherche, scan (avec les métadonnées eSound si présentes), miniatures.

use std::path::PathBuf;
use std::sync::Arc;

use crossbeam_channel::{Receiver, Sender};
use onde_import::external::External;
use onde_library::{AlbumId, Library, ScanOptions, Searcher, TrackId, covers, scan, store};
use onde_sync::manifest::Manifest;

pub enum SearchMsg {
    SetLibrary(Arc<Library>),
    Query { generation: u64, text: String },
}

/// Résultats d'une recherche, du plus pertinent au moins pertinent dans chaque liste.
#[derive(Debug, Clone, Default)]
pub struct Found {
    pub tracks: Vec<TrackId>,
    pub albums: Vec<AlbumId>,
    /// Artistes, prêts à afficher (nombre de titres, pochette).
    pub artists: Vec<crate::browse::Group>,
}

/// Thread de recherche : ne traite que la dernière requête reçue. `deliver` reçoit le numéro
/// de la requête, l'index sur lequel elle a porté et ce qui a été trouvé.
pub fn spawn_search(
    lib: Arc<Library>,
    deliver: impl Fn(u64, Arc<Library>, Found) + Send + 'static,
) -> Sender<SearchMsg> {
    let (tx, rx): (Sender<SearchMsg>, Receiver<SearchMsg>) = crossbeam_channel::unbounded();
    let _ = std::thread::Builder::new()
        .name("onde-search".into())
        .spawn(move || {
            let mut lib = lib;
            let mut searcher = Searcher::new();
            while let Ok(mut msg) = rx.recv() {
                while let Ok(newer) = rx.try_recv() {
                    if let SearchMsg::SetLibrary(l) = msg {
                        lib = l;
                        searcher.reset();
                    }
                    msg = newer;
                }
                match msg {
                    SearchMsg::SetLibrary(l) => {
                        lib = l;
                        searcher.reset();
                    }
                    SearchMsg::Query { generation, text } => {
                        // Index de vocabulaire construit à la première recherche seulement
                        // (pas de travail au démarrage si l'on ne cherche pas).
                        let tracks = searcher.search(&lib, &text).tracks;
                        // Albums et artistes : même correspondance floue, sur leurs noms.
                        let groups = searcher.search_groups(&lib, &text);
                        let found = Found {
                            tracks,
                            albums: groups.albums,
                            artists: crate::browse::artist_groups(&lib, &groups.artists),
                        };
                        deliver(generation, lib.clone(), found);
                    }
                }
            }
        });
    tx
}

pub enum LibEvent {
    /// Nouvel index, résumé, sources externes, dernière liste reçue du PC.
    Scanned(Arc<Library>, String, External, Option<Manifest>),
    CoversReady,
}

/// Scan incrémental du dossier de musique, sauvegarde de l'index, puis miniatures.
pub fn spawn_scan(
    previous: Arc<Library>,
    roots: Vec<PathBuf>,
    sync_dir: PathBuf,
    db: PathBuf,
    cover_dir: PathBuf,
    events: impl Fn(LibEvent) + Send + Sync + 'static,
) {
    let _ = std::thread::Builder::new()
        .name("onde-scan".into())
        .spawn(move || {
            let (mut overlay, external) = onde_import::external::collect(&roots);
            // Musique reçue du PC : titres, artistes, pochettes d'après la liste du PC.
            let mut manifest = None;
            if let Some((m, o)) = onde_sync::client::local_overlay(&sync_dir) {
                overlay.get_or_insert_with(Default::default).extend(o);
                manifest = Some(m);
            }
            let mut roots = roots;
            roots.push(sync_dir);
            let opts = ScanOptions {
                // Peu de threads : sur téléphone, finir un peu plus tard coûte moins que
                // réveiller tous les cœurs.
                threads: 2,
                on_worker_start: None,
                progress: None,
                overlay: overlay.map(Arc::new),
            };
            let (lib, st) = scan(&previous, &roots, &opts);
            if st.added + st.modified + st.removed > 0 || !db.exists() {
                let _ = store::save(&lib, &db);
            }
            let mut summary = format!("{} morceaux", lib.track_count());
            if st.hidden > 0 {
                summary.push_str(&format!(", {} doublons ignorés", st.hidden));
            }
            let lib = Arc::new(lib);
            events(LibEvent::Scanned(lib.clone(), summary, external, manifest));
            let cs = covers::generate_all(&lib, &cover_dir, 1, None);
            if cs.generated > 0 {
                events(LibEvent::CoversReady);
                // De nouvelles clés : celles d'avant (pochettes remplacées, ancien dossier de
                // l'app sur iPhone) ne servent plus.
                covers::prune(&lib, &cover_dir);
            }
        });
}
