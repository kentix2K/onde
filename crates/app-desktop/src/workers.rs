//! Threads de fond : recherche et bibliothèque (scan, miniatures, sauvegarde).
//! Ils ne touchent jamais à l'UI : leurs résultats repartent vers le thread UI par
//! `slint::invoke_from_event_loop`.

use std::path::PathBuf;
use std::sync::Arc;

use crossbeam_channel::{Receiver, Sender};
use onde_library::{
    ExternalMeta, Library, Overlay, ScanOptions, ScanProgress, Searcher, TrackId, covers, scan,
    store,
};

pub enum SearchMsg {
    SetLibrary(Arc<Library>),
    Query { generation: u64, text: String },
}

/// Thread de recherche : ne traite que la **dernière** requête reçue (frappe rapide).
pub fn spawn_search(
    lib: Arc<Library>,
    deliver: impl Fn(u64, Vec<TrackId>) + Send + 'static,
) -> Sender<SearchMsg> {
    let (tx, rx): (Sender<SearchMsg>, Receiver<SearchMsg>) = crossbeam_channel::unbounded();
    let _ = std::thread::Builder::new()
        .name("onde-search".into())
        .spawn(move || {
            let mut lib = lib;
            let mut searcher = Searcher::new();
            // Index de vocabulaire construit d'avance, en tâche de fond.
            searcher.prepare(&lib);
            while let Ok(mut msg) = rx.recv() {
                // On saute les requêtes déjà dépassées par une plus récente.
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
                        searcher.prepare(&lib);
                    }
                    SearchMsg::Query { generation, text } => {
                        let r = searcher.search(&lib, &text);
                        deliver(generation, r.tracks);
                    }
                }
            }
        });
    tx
}

pub enum LibEvent {
    Progress(String),
    /// Nouvel index, résumé, données externes (playlists eSound, doublons).
    Scanned(Arc<Library>, String, External),
    CoversReady,
}

/// Métadonnées externes des dossiers ajoutés : aujourd'hui, la base d'eSound (lue sans rien y
/// écrire) pour ses fichiers `tracks\*.mp4` qui n'ont aucun tag. `None` si aucune source n'est
/// trouvée ou lisible : les morceaux déjà enrichis gardent alors leurs informations.
/// Ce que l'appli reçoit des sources externes, en plus de l'index.
#[derive(Default)]
pub struct External {
    /// Playlists eSound : (nom, chemins).
    pub playlists: Vec<(String, Vec<String>)>,
    /// Doublons ignorés : (chemin ignoré, chemin gardé).
    pub aliases: Vec<(String, String)>,
}

fn external_metadata(roots: &[PathBuf]) -> (Option<Overlay>, External) {
    let mut overlay = Overlay::new();
    let mut ext = External::default();
    let mut found = false;
    for root in roots {
        let Some(es_root) = onde_import::esound::find_root(root) else {
            continue;
        };
        match onde_import::esound::load(&es_root) {
            Ok(data) => {
                found = true;
                // Chemins identiques à ceux que produit le parcours du dossier ajouté.
                let base = if es_root == *root {
                    root.join("tracks")
                } else {
                    root.clone()
                };
                for p in data.playlists {
                    let paths = p
                        .files
                        .iter()
                        .map(|f| base.join(f).to_string_lossy().into_owned())
                        .collect();
                    ext.playlists.push((p.name, paths));
                }
                for (dup, kept) in data.duplicates {
                    let (dup, kept) = (base.join(dup), base.join(kept));
                    ext.aliases.push((
                        dup.to_string_lossy().into_owned(),
                        kept.to_string_lossy().into_owned(),
                    ));
                    overlay.hide(dup, kept);
                }
                for t in data.tracks {
                    overlay.insert(
                        base.join(&t.file_name),
                        ExternalMeta {
                            title: t.title,
                            artist: t.artist,
                            album: t.album,
                            album_artist: t.album_artist,
                            track_no: t.track_no,
                            year: t.year,
                            cover: t.cover,
                        },
                    );
                }
            }
            Err(e) => eprintln!("onde : base eSound illisible ({}) : {e}", es_root.display()),
        }
    }
    (found.then_some(overlay), ext)
}

/// Lance un scan (priorité basse) puis la génération des miniatures et la sauvegarde.
pub fn spawn_scan(
    previous: Arc<Library>,
    roots: Vec<PathBuf>,
    db: PathBuf,
    cover_dir: PathBuf,
    events: impl Fn(LibEvent) + Send + Sync + 'static,
) {
    let _ = std::thread::Builder::new()
        .name("onde-scan".into())
        .spawn(move || {
            crate::platform::lower_current_thread_priority();
            let events = Arc::new(events);
            let (ptx, prx) = crossbeam_channel::unbounded();
            let ev2 = events.clone();
            let progress_thread = std::thread::spawn(move || {
                while let Ok(p) = prx.recv() {
                    let text = match p {
                        ScanProgress::Walking { found } => {
                            format!("Recherche des fichiers… {found}")
                        }
                        ScanProgress::Reading { done, total } => {
                            format!("Lecture des tags… {done} / {total}")
                        }
                        ScanProgress::Building => "Construction de l'index…".to_string(),
                    };
                    ev2(LibEvent::Progress(text));
                }
            });
            let (overlay, external) = external_metadata(&roots);
            let opts = ScanOptions {
                threads: 0,
                on_worker_start: Some(Arc::new(crate::platform::lower_current_thread_priority)),
                progress: Some(ptx),
                overlay: overlay.map(Arc::new),
            };
            let (lib, st) = scan(&previous, &roots, &opts);
            drop(opts);
            let _ = progress_thread.join();
            let _ = store::save(&lib, &db);
            let mut summary = format!("{} morceaux", lib.track_count());
            if st.added + st.modified + st.removed > 0 {
                summary.push_str(&format!(
                    " (+{} / ~{} / −{})",
                    st.added, st.modified, st.removed
                ));
            }
            if st.hidden > 0 {
                summary.push_str(&format!(", {} doublons ignorés", st.hidden));
            }
            if !st.failed.is_empty() {
                summary.push_str(&format!(", {} fichier(s) illisible(s)", st.failed.len()));
            }
            let lib = Arc::new(lib);
            events(LibEvent::Scanned(lib.clone(), summary, external));
            let threads = std::thread::available_parallelism()
                .map_or(2, |n| n.get() / 2)
                .clamp(1, 4);
            let cs = covers::generate_all(
                &lib,
                &cover_dir,
                threads,
                Some(Arc::new(crate::platform::lower_current_thread_priority)),
            );
            if cs.generated > 0 {
                events(LibEvent::CoversReady);
            }
        });
}
