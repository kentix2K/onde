//! État de l'appli mobile (thread UI uniquement) et réactions aux actions.
//!
//! Économie de batterie : aucun timer quand l'app est en arrière-plan ou à l'arrêt. Le seul
//! timer (position affichée) ne tourne que si l'écran montre la lecture en cours. Pendant la
//! lecture en arrière-plan, l'app ne se réveille qu'à chaque fin de morceau.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use onde_appdata::lyrics::{self, LyricsPane};
use onde_appdata::pathindex::PathIndex;
use onde_appdata::userdata::{self, UserData};
use onde_core::{PlayQueue, Repeat};
use onde_library::{Library, TrackId, TrackSort};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::covers_ui::{CoverUi, LARGE, Loaded, SMALL, Subject};
use crate::generated::{LyricLine, MobileWindow, PlayerState};
use crate::models::{TracksModel, fmt_duration, or_unknown};
use crate::paths::MobilePaths;
use crate::phone_sync::{
    SyncMsg, SyncState, spawn_discover, spawn_pair, spawn_sync, spawn_usb_sync,
};
use crate::playback::{NowPlaying, Playback, PlaybackEvent, Remote};
use crate::toast::Toast;
use crate::workers::{LibEvent, SearchMsg, spawn_scan};
use onde_sync::manifest::Manifest;
use onde_sync::userdata::PhoneChanges;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

mod home;
mod library_view;
mod nav;
mod queue_view;
mod search_view;
mod settings;

use nav::{Detail, Tab};
pub use search_view::RECENT_SEARCHES;

pub struct App {
    ui: slint::Weak<MobileWindow>,
    lib: Arc<Library>,
    paths: MobilePaths,
    playback: Option<Playback>,
    queue: PlayQueue<TrackId>,
    now: Option<TrackId>,
    playing: bool,
    tab: Tab,
    detail: Option<Detail>,
    /// Position de la liste de l'écran quitté pour une vue détail, et demande de la remettre
    /// (retour de la vue détail) : voir `app/nav.rs`.
    scroll_saved: f32,
    scroll_restore: bool,
    query: String,
    tracks: Rc<TracksModel>,
    covers: Rc<RefCell<CoverUi>>,
    search_tx: crossbeam_channel::Sender<SearchMsg>,
    search_generation: u64,
    user: UserData,
    path_index: PathIndex,
    aliases: HashMap<String, String>,
    fav: Rc<RefCell<Vec<bool>>>,
    position_timer: slint::Timer,
    foreground: bool,
    player_open: bool,
    /// Morceaux glissés « à lire ensuite » : (première position, position après le dernier,
    /// longueur de la file à ce moment). Sert à garder l'ordre des ajouts successifs.
    queued_next: Option<(usize, usize, usize)>,
    /// Forme d'onde : thread de calcul, morceau dont elle est affichée ou demandée.
    wave_tx: crossbeam_channel::Sender<crate::waveform::Request>,
    wave_for: Option<PathBuf>,
    /// Paroles du morceau en cours (chargées seulement quand le lecteur est ouvert).
    lyrics: RefCell<LyricsPane>,
    /// Timer à un coup : sonne au début de la ligne suivante.
    lyrics_timer: slint::Timer,
    scanning: bool,
    sync_state: SyncState,
    pending: PhoneChanges,
    syncing: bool,
    sync_cancel: Arc<AtomicBool>,
    sync_found: Vec<onde_sync::client::Found>,
    sync_found_model: Rc<VecModel<SharedString>>,
    sync_status: String,
    /// Dernière liste reçue du PC (clé ↔ fichier local).
    manifest: Option<Manifest>,
    auto_synced: bool,
    counting: Option<(TrackId, Duration, Option<Instant>)>,
    count_timer: slint::Timer,
    /// Connexion USB ouverte par le PC (gardée entre deux synchros).
    usb_stream: Option<std::net::TcpStream>,
    /// Nom du PC relié par câble, s'il y en a un.
    usb_pc: Option<String>,
    /// Garde-fou déclenché (la synchro aurait retiré l'essentiel de la musique), et
    /// confirmation de l'utilisateur pour la prochaine synchro.
    erase_blocked: bool,
    allow_removal: bool,
    /// Morceau repris de la dernière session, pas encore relancé : position où reprendre.
    resume_at: Option<f64>,
    /// Dernière position connue du morceau (pour le recharger si le lecteur ne répond plus).
    last_pos: std::cell::Cell<f64>,
    /// Vérification, deux secondes après une reprise, que le son est vraiment reparti.
    resume_check: slint::Timer,
    /// La lecture était en cours quand le système l'a interrompue (appel...) : on reprendra
    /// si, à la fin de l'interruption, il nous y invite.
    interrupted_playing: bool,
    /// Mode nightcore / daycore : activé ?, et vitesse choisie (0,70 à 1,40).
    speed_enabled: bool,
    speed: f32,
    /// Confirmation discrète en bas de l'écran (`show_toast`).
    toast: Toast,
    /// Écran « File d'attente » (voir `app/queue_view.rs`).
    queue_view: queue_view::QueueView,
    /// Écran Réglages (voir `app/settings.rs`).
    settings_view: settings::SettingsView,
    /// Accueil, onglet Bibliothèque, onglet Recherche (voir `app/home.rs`,
    /// `app/library_view.rs`, `app/search_view.rs`).
    home: home::HomeView,
    library: library_view::LibraryPane,
    search: search_view::SearchView,
}

thread_local! {
    pub static APP: RefCell<Option<Rc<RefCell<App>>>> = const { RefCell::new(None) };
}

/// Exécute `f` sur l'état de l'appli (thread UI).
pub fn with_app(f: impl FnOnce(&mut App)) {
    let app = APP.with(|a| a.borrow().clone());
    if let Some(app) = app
        && let Ok(mut a) = app.try_borrow_mut()
    {
        f(&mut a);
    }
}

/// Planifie `f` sur le thread UI depuis n'importe quel thread.
pub fn post(f: impl FnOnce(&mut App) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || with_app(f));
}

/// Rappels du lecteur (pointeurs de fonction, appelables de partout).
pub fn on_playback_event(ev: PlaybackEvent) {
    post(move |a| a.playback_event(ev));
}

pub fn on_remote(r: Remote) {
    post(move |a| a.remote(r));
}

fn seed() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(42, |d| d.as_nanos() as u64)
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl App {
    pub fn new(
        ui: &MobileWindow,
        lib: Arc<Library>,
        paths: MobilePaths,
        covers: Rc<RefCell<CoverUi>>,
        search_tx: crossbeam_channel::Sender<SearchMsg>,
    ) -> App {
        let fav = Rc::new(RefCell::new(Vec::new()));
        let tracks = Rc::new(TracksModel::new(lib.clone(), fav.clone(), covers.clone()));
        ui.set_tracks(ModelRc::from(tracks.clone()));
        let user = UserData::load(&paths.data_dir);
        let playback = Playback::new(on_playback_event, on_remote);
        paths.prepare_sync_dir();
        let sync_state = SyncState::load(&paths.sync_state());
        let pending = std::fs::read_to_string(paths.sync_pending())
            .map(|t| PhoneChanges::from_text(&t))
            .unwrap_or_default();
        let sync_found_model = Rc::new(VecModel::default());
        ui.set_sync_found(ModelRc::from(sync_found_model.clone()));
        let queue_view = queue_view::QueueView::new(ui, lib.clone());
        let settings_view = settings::SettingsView::new(ui);
        let places = crate::browse::Places {
            music_dir: paths.music_dir.clone(),
            sync_dir: paths.sync_dir(),
        };
        let home = home::HomeView::new(ui, lib.clone(), covers.clone());
        let library = library_view::LibraryPane::new(
            ui,
            lib.clone(),
            covers.clone(),
            places,
            &paths.data_dir,
        );
        let search = search_view::SearchView::new(
            ui,
            lib.clone(),
            covers.clone(),
            fav.clone(),
            &paths.data_dir,
        );
        ui.global::<PlayerState>()
            .set_wave_bars(crate::waveform::BARS as i32);
        let wave_tx = crate::waveform::spawn(paths.data_dir.join("waves.bin"), |track, path| {
            post(move |a| a.wave_ready(&track, &path))
        });
        App {
            ui: ui.as_weak(),
            lib,
            paths,
            playback,
            queue: PlayQueue::new().with_seed(seed()),
            now: None,
            playing: false,
            tab: Tab::Home,
            detail: None,
            scroll_saved: 0.0,
            scroll_restore: false,
            query: String::new(),
            tracks,
            covers,
            search_tx,
            search_generation: 0,
            user,
            path_index: PathIndex::default(),
            aliases: HashMap::new(),
            fav,
            position_timer: slint::Timer::default(),
            foreground: true,
            player_open: false,
            queued_next: None,
            wave_tx,
            wave_for: None,
            lyrics: RefCell::new(LyricsPane::default()),
            lyrics_timer: slint::Timer::default(),
            scanning: false,
            sync_state,
            pending,
            syncing: false,
            sync_cancel: Arc::new(AtomicBool::new(false)),
            sync_found: Vec::new(),
            sync_found_model,
            sync_status: String::new(),
            manifest: None,
            auto_synced: false,
            counting: None,
            count_timer: slint::Timer::default(),
            last_pos: std::cell::Cell::new(0.0),
            resume_check: slint::Timer::default(),
            interrupted_playing: false,
            usb_stream: None,
            usb_pc: None,
            erase_blocked: false,
            allow_removal: false,
            resume_at: None,
            speed_enabled: false,
            speed: 1.0,
            toast: Toast::default(),
            queue_view,
            settings_view,
            home,
            library,
            search,
        }
    }

    /// Affiche une confirmation discrète (fondu, ~1,8 s, ne bloque aucun toucher).
    pub fn show_toast(&self, text: &str) {
        if let Some(ui) = self.ui() {
            self.toast.show(&ui, text);
        }
    }

    fn ui(&self) -> Option<MobileWindow> {
        self.ui.upgrade()
    }

    fn set_status(&self, s: String) {
        if let Some(ui) = self.ui() {
            ui.set_status_text(s.into());
        }
    }

    // ------------------------------------------------------------------ bibliothèque

    pub fn set_library(&mut self, lib: Arc<Library>) {
        let old = self.lib.clone();
        let mut index = PathIndex::build(&lib);
        index.set_aliases(self.aliases.clone());
        let remap = |id: &TrackId| {
            old.path(*id)
                .and_then(|p| index.get(&lib, p.to_string_lossy().as_ref()))
        };
        self.queue.remap(remap);
        self.now = self.now.and_then(|id| remap(&id));
        self.path_index = index;
        self.lib = lib.clone();
        let mut fav = vec![false; lib.track_count()];
        for p in self.user.favorites.items() {
            if let Some(id) = self.path_index.get(&lib, p) {
                fav[id as usize] = true;
            }
        }
        *self.fav.borrow_mut() = fav;
        let _ = self.search_tx.send(SearchMsg::SetLibrary(lib.clone()));
        self.covers.borrow_mut().clear();
        self.library_changed();
        self.search_library_changed();
        self.refresh_home_collections();
        self.refresh_list();
        self.refresh_now_playing();
        if let Some(ui) = self.ui() {
            ui.set_empty_library(lib.track_count() == 0);
        }
    }

    pub fn start_scan(&mut self) {
        if self.scanning {
            return;
        }
        self.scanning = true;
        spawn_scan(
            self.lib.clone(),
            vec![self.paths.music_dir.clone()],
            self.paths.sync_dir(),
            self.paths.library(),
            self.paths.covers(),
            |ev| post(move |a| a.lib_event(ev)),
        );
    }

    fn lib_event(&mut self, ev: LibEvent) {
        match ev {
            LibEvent::Scanned(lib, summary, external, manifest) => {
                self.scanning = false;
                self.manifest = manifest;
                self.aliases = external.aliases.into_iter().collect();
                self.set_library(lib);
                self.set_status(summary);
                self.settings_scan_done();
                // Playlists eSound : importées une seule fois (repère dans le dossier de données).
                let flag = self.paths.data_dir.join("esound_playlists_imported");
                if !external.playlists.is_empty() && !flag.exists() {
                    for (name, paths) in external.playlists {
                        let id = self.user.playlists.create(&name, paths);
                        self.save_playlist(id);
                    }
                    onde_appdata::persist::save(flag, b"1\n".to_vec());
                    self.own_collections_changed();
                }
                // À l'ouverture de l'app : synchronisation automatique avec le PC.
                if !self.auto_synced {
                    self.auto_synced = true;
                    self.start_sync();
                }
                self.sync_refresh_ui();
            }
            LibEvent::CoversReady => {
                self.covers.borrow_mut().forget_missing();
                self.screens_covers_changed();
                self.refresh_now_playing();
            }
        }
    }

    fn save_playlist(&self, id: u64) {
        if let Some(p) = self.user.playlists.get(id) {
            let text = userdata::to_m3u8(&p.name, &p.items, |_| None);
            onde_appdata::persist::save(
                userdata::playlist_file(&self.paths.data_dir, id),
                text.into_bytes(),
            );
        }
    }

    // Navigation (onglets, vue détail, liste affichée, recherche) : voir `app/nav.rs`.

    // ------------------------------------------------------------------ lecture

    pub fn play_row(&mut self, row: usize) {
        let ids = self.tracks.ids.borrow().clone();
        self.play_from(ids, row);
    }

    /// La liste devient la file d'attente, à partir de la ligne `row`.
    fn play_from(&mut self, ids: Vec<TrackId>, row: usize) {
        if row < ids.len() {
            self.queue.set(ids, row);
            self.start_current();
        }
    }

    /// Balayage d'une ligne vers la droite : le morceau sera lu juste après celui en cours, et
    /// après les morceaux déjà ajoutés de cette façon (dans l'ordre des ajouts).
    pub fn queue_next_row(&mut self, row: usize) {
        let Some(id) = self.tracks.id_at(row) else {
            return;
        };
        if self.queue.is_empty() {
            // Rien en lecture : le morceau démarre tout de suite.
            self.queue.set(vec![id], 0);
            self.queued_next = None;
            self.start_current();
            return;
        }
        let first = self.queue.current_index().map_or(0, |c| c + 1);
        // Ajouts précédents encore à venir (file inchangée depuis) : on se place après eux.
        let (start, at) = match self.queued_next {
            Some((start, end, len))
                if len == self.queue.len() && (start..=end).contains(&first) =>
            {
                (start, end)
            }
            _ => (first, first),
        };
        self.queue.play_next(id);
        self.queue.move_item(first, at);
        self.queued_next = Some((start, at + 1, self.queue.len()));
        self.sync_next();
        self.refresh_queue_view();
        self.show_toast("Ajouté à la file d'attente");
    }

    pub fn play_all(&mut self) {
        let ids = self.tracks.ids.borrow().clone();
        self.play_list(ids);
    }

    /// Toute la bibliothèque (grande carte de l'Accueil, quand rien n'est en cours).
    pub fn play_everything(&mut self) {
        let ids = self.lib.sorted(TrackSort::Artist).to_vec();
        self.play_list(ids);
    }

    /// Lit une liste depuis son début, ou depuis un morceau au hasard en lecture aléatoire.
    fn play_list(&mut self, ids: Vec<TrackId>) {
        let start = if self.queue.shuffle() && !ids.is_empty() {
            (seed() as usize) % ids.len()
        } else {
            0
        };
        self.play_from(ids, start);
    }

    fn start_current(&mut self) {
        let Some(&cur) = self.queue.current() else {
            return;
        };
        let Some((path, secs)) = self.entry(cur) else {
            return;
        };
        let next = self.queue.peek_next().and_then(|&n| self.entry(n));
        let next_art = self.queue.peek_next().and_then(|&n| self.artwork_path(n));
        if let Some(p) = self.playback.as_mut() {
            p.load((&path, secs), next.as_ref().map(|(p, s)| (p.as_path(), *s)));
            p.preload_artwork(next_art.as_deref());
        }
        self.last_pos.set(0.0);
        self.now = Some(cur);
        self.playing = true;
        self.resume_at = None;
        self.start_counting(cur);
        self.refresh_now_playing();
        self.save_session();
    }

    /// Le morceau suivant confié au lecteur (après aléatoire / répétition / enchaînement).
    fn sync_next(&mut self) {
        let next = self.queue.peek_next().and_then(|&n| self.entry(n));
        let next_art = self.queue.peek_next().and_then(|&n| self.artwork_path(n));
        if let Some(p) = self.playback.as_mut() {
            p.set_next(next.as_ref().map(|(p, s)| (p.as_path(), *s)));
            p.preload_artwork(next_art.as_deref());
        }
    }

    /// Fichier d'un morceau et sa durée en secondes (0 si inconnue), pour le lecteur.
    fn entry(&self, id: TrackId) -> Option<(std::path::PathBuf, f64)> {
        let secs = self
            .lib
            .track(id)
            .map_or(0.0, |t| f64::from(t.duration_ms) / 1000.0);
        Some((self.lib.path(id)?, secs))
    }

    fn playback_event(&mut self, ev: PlaybackEvent) {
        match ev {
            PlaybackEvent::ItemEnded { item, failed } => {
                if let Some(e) = self
                    .playback
                    .as_mut()
                    .and_then(|p| p.item_ended(item, failed))
                {
                    self.playback_event(e);
                }
            }
            PlaybackEvent::Advanced | PlaybackEvent::Failed(_) => {
                if let PlaybackEvent::Failed(e) = &ev {
                    self.set_status(format!("Morceau illisible ignoré ({e})"));
                }
                self.queue.advance();
                self.now = self.queue.current().copied();
                if let Some(id) = self.now {
                    self.start_counting(id);
                }
                self.save_session();
                crate::diag::log(format!(
                    "enchaînement vers {}",
                    self.now
                        .and_then(|id| self.lib.path(id))
                        .map_or("?".into(), |p| crate::diag::name(&p))
                ));
                // Le lecteur système doit avoir le nouveau morceau dans sa file. Sinon (élément
                // illisible retiré sans prévenir, erreur), l'appli reprend la main et le charge :
                // c'est sa file à elle qui fait foi, jamais celle du lecteur.
                let alive = self.playback.as_ref().is_some_and(|p| p.current_alive());
                if self.now.is_some() && !alive {
                    crate::diag::log("morceau suivant absent du lecteur : chargement direct");
                    self.start_current();
                    return;
                }
                self.sync_next();
                self.refresh_now_playing();
            }
            PlaybackEvent::Ended => {
                // Le lecteur système n'a plus rien à jouer. Si la file de l'appli continue
                // (le suivant ne lui avait pas été confié à temps), on enchaîne nous-mêmes.
                if self.queue.peek_next().is_some() {
                    crate::diag::log("fin du lecteur alors que la file continue : on enchaîne");
                    self.queue.advance();
                    self.start_current();
                    return;
                }
                // Vraie fin de la file : « lecture » relancera le dernier morceau du début.
                crate::diag::log("fin de la file");
                self.last_pos.set(0.0);
                self.playing = false;
                self.refresh_play_state();
            }
            PlaybackEvent::Foreground(fg) => {
                crate::diag::log(if fg { "premier plan" } else { "arrière-plan" });
                self.foreground = fg;
                self.screens_foreground(fg);
                if !fg {
                    // En arrière-plan : plus de paroles en mémoire, plus de timer.
                    self.refresh_lyrics();
                }
                if fg {
                    self.resync_playing();
                    self.refresh_now_playing();
                    // Retour dans l'app : synchronisation si la dernière date de plus d'une minute.
                    if self.sync_state.last + 60 < now_secs() {
                        self.start_sync();
                    }
                } else {
                    // Arrière-plan : on note où on en est (iOS peut fermer l'app sans prévenir),
                    // on libère les images, aucun timer ne reste actif.
                    self.save_session();
                    self.covers.borrow_mut().clear();
                    self.update_position_timer();
                }
            }
            PlaybackEvent::Interrupted => {
                self.interrupted_playing = self.playing;
                self.remember_position();
                self.resync_playing();
            }
            PlaybackEvent::InterruptionEnded { resume } => {
                // Après un appel ou une alarme, iOS dit s'il faut reprendre (il ne le fait pas
                // lui-même). On ne reprend que si on jouait avant l'interruption.
                let was = std::mem::take(&mut self.interrupted_playing);
                if resume && was && !self.playing && self.now.is_some() {
                    self.playing = true;
                    self.resume_playback();
                    self.resume_counting();
                    self.refresh_play_state();
                }
            }
            PlaybackEvent::RouteLost => {
                // Casque débranché : le système a mis en pause ; on ne reprendra pas tout seul.
                self.interrupted_playing = false;
                self.remember_position();
                self.resync_playing();
            }
            PlaybackEvent::ServiceReset => {
                // Le lecteur du système est mort : on en recrée un, et le morceau sera
                // rechargé à sa dernière position au prochain appui sur lecture.
                if let Some(p) = self.playback.as_mut() {
                    p.reset();
                }
                if self.now.is_some() {
                    self.resume_at = Some(self.last_pos.get());
                    self.playing = false;
                    self.pause_counting();
                    self.refresh_play_state();
                }
            }
        }
    }

    /// L'état réel du lecteur (le système peut l'avoir mis en pause : appel, casque débranché).
    fn resync_playing(&mut self) {
        if let Some(real) = self.playback.as_ref().and_then(|p| p.is_playing())
            && real != self.playing
            && self.now.is_some()
            && self.resume_at.is_none()
        {
            self.playing = real;
            if !real {
                self.remember_position();
                self.pause_counting();
            }
            self.refresh_play_state();
        }
    }

    /// Note la position du lecteur (seulement s'il en a une valable).
    fn remember_position(&self) {
        if let Some(p) = self.playback.as_ref()
            && p.healthy()
        {
            self.last_pos.set(p.position());
        }
    }

    /// Relance la lecture du morceau en cours. Si le lecteur n'est plus en état (longue pause :
    /// le système a pu le vider ou le mettre en erreur), on repart d'un lecteur neuf à la
    /// dernière position connue. Sinon on lui demande de reprendre, et on vérifie deux secondes
    /// plus tard (timer à un coup) que la position a bien avancé.
    fn resume_playback(&mut self) {
        let Some(id) = self.now else { return };
        if !self.playback.as_ref().is_some_and(|p| p.healthy()) {
            crate::diag::log(format!(
                "reprise : lecteur hors d'état, rechargement à {:.1} s",
                self.last_pos.get()
            ));
            self.reload_at(self.last_pos.get());
            return;
        }
        self.remember_position();
        let from = self.last_pos.get();
        if let Some(p) = self.playback.as_mut() {
            p.play();
        }
        self.resume_check.start(
            slint::TimerMode::SingleShot,
            Duration::from_secs(2),
            move || with_app(|a| a.check_resumed(id, from)),
        );
    }

    /// Deux secondes après une reprise : si on est censé lire le même morceau et que la
    /// position n'a pas bougé, le lecteur est figé. On le remplace et on recharge le morceau.
    fn check_resumed(&mut self, id: TrackId, from: f64) {
        if !self.playing || self.now != Some(id) || self.resume_at.is_some() {
            return;
        }
        let pos = self.playback.as_ref().map_or(from, |p| p.position());
        if (pos - from).abs() < 0.2 {
            crate::diag::log(format!(
                "reprise figée ({}) : rechargement à {from:.1} s",
                self.playback
                    .as_ref()
                    .map_or(String::new(), |p| p.describe())
            ));
            self.reload_at(from);
        }
    }

    /// Lecteur neuf, morceau en cours rechargé à la position `pos`.
    fn reload_at(&mut self, pos: f64) {
        if let Some(p) = self.playback.as_mut() {
            p.reset();
        }
        self.start_current();
        if pos > 1.0 {
            self.seek(pos as f32);
        }
    }

    fn remote(&mut self, r: Remote) {
        crate::diag::log(format!("commande externe {r:?}"));
        // L'état réel d'abord : le système a pu mettre en pause sans que l'appli l'ait su
        // (elle était suspendue), et « lecture » serait alors ignoré.
        self.resync_playing();
        match r {
            Remote::Play => {
                if !self.playing {
                    self.toggle_play();
                }
            }
            Remote::Pause => {
                if self.playing {
                    self.toggle_play();
                }
            }
            Remote::Toggle => self.toggle_play(),
            Remote::Next => self.next(),
            Remote::Previous => self.previous(),
            Remote::Seek(s) => self.seek(s as f32),
        }
    }

    pub fn toggle_play(&mut self) {
        if self.now.is_none() {
            self.play_everything();
            return;
        }
        // Morceau repris de la dernière session : on le charge et on saute à sa position.
        if let Some(pos) = self.resume_at.take() {
            crate::diag::log(format!("reprise de la session précédente à {pos:.1} s"));
            self.start_current();
            if pos > 1.0 {
                self.seek(pos as f32);
            }
            return;
        }
        // L'état réel d'abord (pause décidée par le système pendant que l'appli dormait).
        self.resync_playing();
        self.playing = !self.playing;
        crate::diag::log(format!(
            "{} demandée ({})",
            if self.playing { "lecture" } else { "pause" },
            self.playback
                .as_ref()
                .map_or(String::new(), |p| p.describe())
        ));
        if self.playing {
            self.resume_playback();
            self.resume_counting();
        } else {
            self.resume_check.stop();
            self.remember_position();
            if let Some(p) = self.playback.as_mut() {
                p.pause();
            }
            self.pause_counting();
            self.save_session();
        }
        self.refresh_play_state();
    }

    pub fn next(&mut self) {
        if self.queue.skip_next().is_some() {
            self.start_current();
        }
    }

    pub fn previous(&mut self) {
        let pos = self.playback.as_ref().map_or(0.0, |p| p.position());
        if pos > 3.0 {
            self.seek(0.0);
        } else if self.queue.skip_previous().is_some() {
            self.start_current();
        }
    }

    pub fn seek(&mut self, secs: f32) {
        if let Some(p) = self.playback.as_mut() {
            p.seek(f64::from(secs));
        }
        if let Some(ui) = self.ui() {
            ui.set_position(secs);
            ui.set_position_text(fmt_duration((secs.max(0.0) * 1000.0) as u32));
        }
        self.publish_now_playing(f64::from(secs));
    }

    /// Note le morceau en cours et sa position (`session.txt`), pour les retrouver au prochain
    /// lancement. Appelé aux changements seulement : nouveau morceau, pause, enchaînement,
    /// passage en arrière-plan.
    fn save_session(&self) {
        let Some(path) = self.now.and_then(|id| self.lib.path(id)) else {
            return;
        };
        let pos = self
            .resume_at
            .unwrap_or_else(|| self.playback.as_ref().map_or(0.0, |p| p.position()));
        let text = format!("pos={pos:.1}\ntrack={}\n", path.to_string_lossy());
        onde_appdata::persist::save(self.paths.data_dir.join("session.txt"), text.into_bytes());
    }

    /// Au démarrage : remet le dernier morceau écouté dans le lecteur, en pause, à sa
    /// position. La file reprend la liste complète à partir de ce morceau.
    fn restore_session(&mut self) {
        let text =
            std::fs::read_to_string(self.paths.data_dir.join("session.txt")).unwrap_or_default();
        let (mut pos, mut track) = (0.0f64, None);
        for line in text.lines() {
            match line.split_once('=') {
                Some(("pos", v)) => pos = v.parse().unwrap_or(0.0),
                Some(("track", v)) => track = Some(v.to_string()),
                _ => {}
            }
        }
        let Some(id) = track.and_then(|t| self.path_index.get(&self.lib, &t)) else {
            return;
        };
        let ids = self.lib.sorted(TrackSort::Artist).to_vec();
        let start = ids.iter().position(|&x| x == id).unwrap_or(0);
        self.queue.set(ids, start);
        self.now = Some(id);
        self.playing = false;
        self.resume_at = Some(pos.max(0.0));
        self.refresh_now_playing();
    }

    /// Aléatoire et répétition, gardés d'un lancement à l'autre (`player.txt`).
    fn save_player_prefs(&self) {
        let repeat = match self.queue.repeat() {
            Repeat::Off => 0,
            Repeat::All => 1,
            Repeat::One => 2,
        };
        let text = format!(
            "shuffle={}\nrepeat={repeat}\nspeed_enabled={}\nspeed={}\n",
            u8::from(self.queue.shuffle()),
            u8::from(self.speed_enabled),
            self.speed
        );
        onde_appdata::persist::save(self.paths.data_dir.join("player.txt"), text.into_bytes());
    }

    /// Au démarrage : reprend l'aléatoire et la répétition de la dernière session.
    pub fn load_player_prefs(&mut self) {
        let text =
            std::fs::read_to_string(self.paths.data_dir.join("player.txt")).unwrap_or_default();
        let (mut shuffle, mut repeat) = (false, 0);
        for line in text.lines() {
            match line.split_once('=') {
                Some(("shuffle", v)) => shuffle = v == "1",
                Some(("repeat", v)) => repeat = v.parse::<i32>().unwrap_or(0).clamp(0, 2),
                Some(("speed_enabled", v)) => self.speed_enabled = v == "1",
                Some(("speed", v)) => {
                    self.speed = v.parse::<f32>().map_or(1.0, |x| x.clamp(0.7, 1.4))
                }
                _ => {}
            }
        }
        self.queue.set_shuffle(shuffle);
        self.queue.set_repeat(match repeat {
            1 => Repeat::All,
            2 => Repeat::One,
            _ => Repeat::Off,
        });
        if let Some(ui) = self.ui() {
            ui.set_shuffle(shuffle);
            ui.set_repeat(repeat);
            ui.set_build(option_env!("ONDE_BUILD").unwrap_or("dev").into());
        }
        self.apply_speed();
        self.restore_session();
    }

    /// Envoie la vitesse au lecteur (1.0 si le mode est coupé) et met l'interface à jour.
    fn apply_speed(&mut self) {
        let speed = if self.speed_enabled { self.speed } else { 1.0 };
        if let Some(p) = self.playback.as_mut() {
            p.set_speed(speed);
        }
        if let Some(ui) = self.ui() {
            ui.set_speed_enabled(self.speed_enabled);
            ui.set_speed(self.speed);
        }
        // L'écran verrouillé doit connaître la vitesse pour faire avancer sa barre.
        let pos = self.playback.as_ref().map_or(0.0, |p| p.position());
        self.publish_now_playing(self.resume_at.unwrap_or(pos));
    }

    pub fn speed_toggle(&mut self) {
        self.speed_enabled = !self.speed_enabled;
        self.apply_speed();
        self.save_player_prefs();
    }

    pub fn speed_set(&mut self, speed: f32) {
        self.speed = ((speed * 100.0).round() / 100.0).clamp(0.7, 1.4);
        self.apply_speed();
        self.save_player_prefs();
    }

    pub fn toggle_shuffle(&mut self) {
        let on = !self.queue.shuffle();
        self.queue.set_shuffle(on);
        self.save_player_prefs();
        self.sync_next();
        self.refresh_queue_view();
        if let Some(ui) = self.ui() {
            ui.set_shuffle(on);
        }
    }

    pub fn cycle_repeat(&mut self) {
        let r = self.queue.repeat().cycle();
        self.queue.set_repeat(r);
        self.save_player_prefs();
        self.sync_next();
        if let Some(ui) = self.ui() {
            ui.set_repeat(match r {
                Repeat::Off => 0,
                Repeat::All => 1,
                Repeat::One => 2,
            });
        }
    }

    // ------------------------------------------------------------------ synchronisation

    /// Clé (côté PC) d'un morceau reçu par synchronisation.
    fn sync_key(&self, id: TrackId) -> Option<String> {
        let path = self.lib.path(id)?;
        if !path.starts_with(self.paths.sync_dir()) {
            return None;
        }
        onde_sync::client::key_of_local(&path)
    }

    fn save_pending(&self) {
        onde_appdata::persist::save(
            self.paths.sync_pending(),
            self.pending.to_text().into_bytes(),
        );
    }

    fn save_favorites(&self) {
        let text = userdata::to_m3u8("Favoris", self.user.favorites.items(), |_| None);
        onde_appdata::persist::save(
            userdata::favorites_file(&self.paths.data_dir),
            text.into_bytes(),
        );
    }

    pub fn start_sync(&mut self) {
        // Déjà relié par câble : la synchro USB suffit.
        if self.syncing || !self.sync_state.paired() || self.usb_stream.is_some() {
            return;
        }
        self.syncing = true;
        self.sync_cancel.store(false, Ordering::Relaxed);
        self.sync_status = "Connexion au PC…".into();
        spawn_sync(
            self.sync_state.clone(),
            self.paths.sync_dir(),
            self.pending.clone(),
            std::mem::take(&mut self.allow_removal),
            self.sync_cancel.clone(),
        );
        self.sync_refresh_ui();
    }

    pub fn sync_search(&mut self, manual: String) {
        let manual = manual.trim();
        let ip = if manual.is_empty() {
            None
        } else {
            match manual.parse::<std::net::IpAddr>() {
                Ok(ip) => Some(ip),
                Err(_) => {
                    self.sync_status = format!(
                        "« {manual} » n'est pas une adresse valide (exemple : 192.168.1.20)."
                    );
                    self.sync_refresh_ui();
                    return;
                }
            }
        };
        self.sync_status = "Recherche de ton PC sur le Wi-Fi…".into();
        if let Some(ui) = self.ui() {
            ui.set_sync_searching(true);
            ui.set_sync_chosen(-1);
        }
        spawn_discover(self.sync_state.addr, ip);
        self.sync_refresh_ui();
    }

    /// Un changement local (favori, écoute) : si l'iPhone est relié par câble, on ferme la
    /// connexion ; le PC la rouvre aussitôt et la synchro envoie le changement.
    fn kick_usb(&mut self) {
        if let Some(s) = self.usb_stream.take() {
            let _ = s.shutdown(std::net::Shutdown::Both);
        }
    }

    pub fn sync_pair(&mut self, chosen: i32, code: String) {
        let Some(f) = usize::try_from(chosen)
            .ok()
            .and_then(|i| self.sync_found.get(i))
        else {
            return;
        };
        self.sync_status = "Association…".into();
        spawn_pair(f.addr, code);
        self.sync_refresh_ui();
    }

    pub fn sync_forget(&mut self) {
        self.sync_state = SyncState::default();
        onde_appdata::persist::save(
            self.paths.sync_state(),
            self.sync_state.to_text().into_bytes(),
        );
        self.sync_status =
            "Association supprimée. La musique déjà reçue reste sur le téléphone.".into();
        self.sync_refresh_ui();
    }

    pub fn sync_msg(&mut self, m: SyncMsg) {
        match m {
            SyncMsg::Progress(text, f) => {
                self.sync_status = text;
                if let Some(ui) = self.ui() {
                    ui.set_sync_progress(f);
                }
            }
            SyncMsg::Found(found) => {
                self.sync_status = if found.is_empty() {
                    "Aucun PC trouvé. Vérifie qu'onde est ouvert sur le PC, que les deux sont sur le même Wi-Fi, et que l'accès au réseau local est autorisé (Réglages → onde).".into()
                } else {
                    "Choisis ton PC puis entre le code affiché par onde PC.".into()
                };
                self.sync_found_model.set_vec(
                    found
                        .iter()
                        .map(|f| SharedString::from(f.name.as_str()))
                        .collect::<Vec<_>>(),
                );
                self.sync_found = found;
                if let Some(ui) = self.ui() {
                    ui.set_sync_searching(false);
                }
            }
            SyncMsg::Paired(Ok((addr, token, name))) => {
                self.sync_state = SyncState {
                    addr: Some(addr),
                    token,
                    pc_name: name,
                    last: 0,
                };
                onde_appdata::persist::save(
                    self.paths.sync_state(),
                    self.sync_state.to_text().into_bytes(),
                );
                if let Some(ui) = self.ui() {
                    ui.set_sync_code(SharedString::new());
                }
                self.start_sync();
            }
            SyncMsg::Paired(Err(e)) => self.sync_status = format!("Association impossible : {e}"),
            SyncMsg::NotPaired => {
                self.syncing = false;
                self.sync_state.token.clear();
                onde_appdata::persist::save(
                    self.paths.sync_state(),
                    self.sync_state.to_text().into_bytes(),
                );
                self.sync_status =
                    "Le PC ne reconnaît plus ce téléphone : associe-le à nouveau.".into();
            }
            SyncMsg::WouldErase(remove, total) => {
                self.syncing = false;
                self.erase_blocked = true;
                self.sync_status = format!(
                    "Rien n'a été retiré : le PC n'a pas {remove} des {total} morceaux de l'iPhone (PC réinstallé ?). Pour remettre ta musique sur le PC : onde PC → iPhone → « Récupérer depuis l'iPhone »."
                );
            }
            SyncMsg::Recovered(Ok(r)) => {
                self.syncing = false;
                self.usb_pc = Some(r.pc_name.clone());
                self.sync_status = if r.missing == 0 {
                    format!(
                        "Musique copiée sur le PC : {} fichiers ({} envoyés maintenant). Rien n'a été modifié sur l'iPhone.",
                        r.tracks, r.sent
                    )
                } else {
                    format!(
                        "Copie sur le PC incomplète : {} fichiers sur {}. Rebranche l'iPhone pour reprendre.",
                        r.tracks,
                        r.tracks + r.missing
                    )
                };
            }
            SyncMsg::Recovered(Err(e)) => {
                self.syncing = false;
                self.sync_status = format!(
                    "Copie vers le PC interrompue ({e}). Rebranche l'iPhone pour reprendre là où elle s'est arrêtée."
                );
            }
            SyncMsg::Done(Err(e)) => {
                self.syncing = false;
                self.sync_status = format!("Pas de synchronisation : {e}");
            }
            SyncMsg::UsbConnection(stream) => {
                if self.syncing {
                    // Une synchro est déjà en cours : le PC réessaiera dans quelques secondes.
                    let _ = stream.shutdown(std::net::Shutdown::Both);
                } else {
                    self.syncing = true;
                    self.sync_cancel.store(false, Ordering::Relaxed);
                    self.sync_status = "Synchronisation par câble…".into();
                    // De quoi répondre si le PC demande une récupération (lecture seule).
                    let recover = onde_sync::client::RecoverSource {
                        docs_dir: Some(self.paths.music_dir.clone()),
                        favorites: self.user.favorites.items().to_vec(),
                        playlists: self
                            .user
                            .playlists
                            .all()
                            .iter()
                            .map(|p| (p.name.clone(), p.items.clone()))
                            .collect(),
                    };
                    spawn_usb_sync(
                        stream,
                        self.paths.sync_dir(),
                        self.pending.clone(),
                        std::mem::take(&mut self.allow_removal),
                        recover,
                        self.sync_cancel.clone(),
                    );
                }
            }
            SyncMsg::UsbIdle(stream) => self.usb_stream = Some(stream),
            SyncMsg::UsbClosed => {
                self.usb_stream = None;
            }
            SyncMsg::Done(Ok((o, addr))) => {
                self.syncing = false;
                self.erase_blocked = false;
                self.apply_pc_state(&o);
                self.pending = PhoneChanges::default();
                self.save_pending();
                match addr {
                    Some(addr) => {
                        self.sync_state.addr = Some(addr);
                        self.sync_state.pc_name = o.pc_name.clone();
                    }
                    None => self.usb_pc = Some(o.pc_name.clone()),
                }
                self.sync_state.last = now_secs();
                onde_appdata::persist::save(
                    self.paths.sync_state(),
                    self.sync_state.to_text().into_bytes(),
                );
                self.sync_status = if o.downloaded + o.removed == 0 {
                    format!("À jour : {} morceaux.", o.tracks)
                } else {
                    format!(
                        "Synchronisé : {} morceaux ({} reçus, {} retirés).",
                        o.tracks, o.downloaded, o.removed
                    )
                };
                self.manifest = Some(o.manifest);
                // Nouveaux fichiers : on met l'index à jour (scan incrémental).
                self.start_scan();
            }
        }
        self.sync_refresh_ui();
    }

    /// Le PC est la référence : ses favoris et ses playlists remplacent ceux du téléphone
    /// (les favoris de fichiers copiés à la main sur le téléphone sont gardés).
    fn apply_pc_state(&mut self, o: &onde_sync::client::Outcome) {
        let dir = self.paths.sync_dir();
        let local = |k: &String| {
            onde_sync::client::local_path(&dir, &o.manifest, k)
                .map(|p| p.to_string_lossy().into_owned())
        };
        let sync_prefix = dir.to_string_lossy().into_owned();
        let mut favs: Vec<String> = self
            .user
            .favorites
            .items()
            .iter()
            .filter(|p| !p.starts_with(&sync_prefix))
            .cloned()
            .collect();
        favs.extend(o.pc.favorites.iter().filter_map(local));
        self.user.favorites = onde_core::Favorites::from_vec(favs);
        self.save_favorites();
        // Playlists : miroir de celles du PC.
        for p in self.user.playlists.all() {
            onde_appdata::persist::remove(userdata::playlist_file(&self.paths.data_dir, p.id));
        }
        let lists: Vec<onde_core::Playlist> =
            o.pc.playlists
                .iter()
                .map(|(id, name, keys)| onde_core::Playlist {
                    id: *id,
                    name: name.clone(),
                    items: keys.iter().filter_map(local).collect(),
                })
                .collect();
        self.user.playlists = onde_core::Playlists::from_vec(lists);
        let ids: Vec<u64> = self.user.playlists.all().iter().map(|p| p.id).collect();
        for id in ids {
            self.save_playlist(id);
        }
        self.own_collections_changed();
    }

    /// L'utilisateur confirme que le PC n'a vraiment plus ces morceaux : la prochaine synchro
    /// peut les retirer de l'iPhone.
    pub fn sync_allow_removal(&mut self) {
        self.allow_removal = true;
        self.erase_blocked = false;
        self.sync_status = "Synchronisation…".into();
        if self.usb_stream.is_some() {
            self.kick_usb(); // le PC rouvre la connexion aussitôt
        } else {
            self.start_sync();
        }
        self.sync_refresh_ui();
    }

    fn sync_refresh_ui(&self) {
        let Some(ui) = self.ui() else { return };
        ui.set_sync_erase_blocked(self.erase_blocked);
        ui.set_sync_paired(self.sync_state.paired());
        ui.set_sync_pc(self.sync_state.pc_name.as_str().into());
        ui.set_sync_busy(self.syncing);
        ui.set_sync_usb(
            self.usb_pc
                .as_ref()
                .filter(|_| self.usb_stream.is_some() || self.syncing)
                .map(|pc| format!("Relié par câble à {pc}"))
                .unwrap_or_default()
                .into(),
        );
        let mut status = self.sync_status.clone();
        if status.is_empty() && self.sync_state.paired() && self.sync_state.last > 0 {
            let ago = now_secs().saturating_sub(self.sync_state.last) / 60;
            status = format!("Dernière synchronisation il y a {ago} min.");
        }
        ui.set_sync_status(status.into());
    }

    // ------------------------------------------------------------------ écoutes

    /// Une écoute compte après min(30 s, moitié du morceau) ; elle est envoyée au PC à la
    /// prochaine synchronisation. Un seul réveil par morceau (timer à un coup).
    fn start_counting(&mut self, id: TrackId) {
        let dur = Duration::from_millis(u64::from(self.lib.track(id).map_or(0, |t| t.duration_ms)));
        let threshold = (dur / 2)
            .min(Duration::from_secs(30))
            .max(Duration::from_secs(1));
        self.counting = Some((id, threshold, None));
        if self.playing {
            self.resume_counting();
        }
    }

    fn pause_counting(&mut self) {
        if let Some((_, remaining, since)) = self.counting.as_mut()
            && let Some(s) = since.take()
        {
            *remaining = remaining.saturating_sub(s.elapsed());
            self.count_timer.stop();
        }
    }

    fn resume_counting(&mut self) {
        if let Some((_, remaining, since)) = self.counting.as_mut()
            && since.is_none()
        {
            *since = Some(Instant::now());
            self.count_timer
                .start(slint::TimerMode::SingleShot, *remaining, || {
                    with_app(|a| a.count_play())
                });
        }
    }

    fn count_play(&mut self) {
        let Some((id, _, _)) = self.counting.take() else {
            return;
        };
        self.note_play(id);
        if let Some(key) = self.sync_key(id) {
            self.pending.play(&key, now_secs());
            self.save_pending();
        }
    }

    // ------------------------------------------------------------------ favoris

    fn set_favorite(&mut self, id: TrackId, on: bool) {
        let Some(path) = self.lib.path(id).map(|p| p.to_string_lossy().into_owned()) else {
            return;
        };
        if on {
            self.user.favorites.add(path);
        } else {
            self.user.favorites.remove(&path);
        }
        if let Some(v) = self.fav.borrow_mut().get_mut(id as usize) {
            *v = on;
        }
        // Morceau reçu du PC : le changement lui sera envoyé à la prochaine synchronisation.
        if let Some(key) = self.sync_key(id) {
            self.pending.favorite(&key, on);
            self.save_pending();
            self.kick_usb();
        }
        self.save_favorites();
        self.tracks.refresh_ids(&[id]);
        if self.detail == Some(Detail::Favorites) {
            self.refresh_list();
        }
        self.own_collections_changed();
        self.refresh_now_playing();
    }

    pub fn toggle_favorite_row(&mut self, row: usize) {
        if let Some(id) = self.tracks.id_at(row) {
            let on = !self.fav.borrow().get(id as usize).copied().unwrap_or(false);
            self.set_favorite(id, on);
        }
    }

    pub fn toggle_now_favorite(&mut self) {
        if let Some(id) = self.now {
            let on = !self.fav.borrow().get(id as usize).copied().unwrap_or(false);
            self.set_favorite(id, on);
        }
    }

    // ------------------------------------------------------------------ affichage

    fn refresh_now_playing(&mut self) {
        let Some(ui) = self.ui() else { return };
        self.tracks.set_playing(self.now);
        self.search.set_playing(self.now);
        match self.now.and_then(|id| self.lib.track(id).map(|t| (id, *t))) {
            Some((id, t)) => {
                ui.set_has_now(true);
                ui.set_now_title(self.lib.str(t.title).into());
                ui.set_now_artist(or_unknown(self.lib.str(t.artist), "Artiste inconnu"));
                ui.set_now_favorite(self.fav.borrow().get(id as usize).copied().unwrap_or(false));
                ui.set_duration(t.duration_ms as f32 / 1000.0);
                ui.set_duration_text(fmt_duration(t.duration_ms));
                if self.foreground {
                    let small = self.covers.borrow_mut().get_best(&self.lib, t.album, SMALL);
                    ui.set_now_has_cover(small.is_some());
                    if let Some(img) = small {
                        ui.set_now_cover(img);
                    }
                }
            }
            None => {
                ui.set_has_now(false);
            }
        }
        self.refresh_large_cover();
        self.refresh_queue_view();
        self.refresh_lyrics();
        self.refresh_wave();
        self.refresh_play_state();
    }

    /// Grande pochette du morceau en cours : demandée seulement si « Lecture en cours » ou
    /// l'Accueil la montre. En attendant, une plus petite déjà en mémoire.
    fn refresh_large_cover(&self) {
        let shown = self.player_open || (self.tab == Tab::Home && self.detail.is_none());
        let (Some(ui), true) = (self.ui(), self.foreground && shown) else {
            return;
        };
        let Some(album) = self.now.and_then(|id| self.lib.track(id)).map(|t| t.album) else {
            return;
        };
        let image = self.covers.borrow_mut().get_best(&self.lib, album, LARGE);
        ui.set_now_has_cover_large(image.is_some());
        if let Some(img) = image {
            ui.set_now_cover_large(img);
        }
    }

    // ------------------------------------------------------------------ forme d'onde

    /// Demande la forme d'onde du morceau en cours, seulement lecteur plein écran ouvert.
    fn refresh_wave(&mut self) {
        if !(self.foreground && self.player_open) {
            return;
        }
        let track = self.now.and_then(|id| self.lib.path(id));
        if self.wave_for == track {
            return;
        }
        self.wave_for.clone_from(&track);
        if let Some(ui) = self.ui() {
            ui.global::<PlayerState>()
                .set_wave(crate::waveform::flat().into());
        }
        let duration = self
            .now
            .and_then(|id| self.lib.track(id))
            .map_or(0.0, |t| f64::from(t.duration_ms) / 1000.0);
        if let Some(track) = track {
            let _ = self
                .wave_tx
                .send(crate::waveform::Request { track, duration });
        }
    }

    fn wave_ready(&mut self, track: &std::path::Path, path: &str) {
        if self.wave_for.as_deref() == Some(track)
            && let Some(ui) = self.ui()
        {
            ui.global::<PlayerState>().set_wave(path.into());
        }
    }

    fn refresh_play_state(&mut self) {
        if let Some(ui) = self.ui() {
            ui.set_playing(self.playing);
        }
        let pos = self.playback.as_ref().map_or(0.0, |p| p.position());
        self.publish_now_playing(pos);
        self.update_position_timer();
        self.tick_position();
    }

    /// Pochette d'un morceau pour l'écran verrouillé : l'image reçue du PC (600 px), sinon la
    /// miniature.
    fn artwork_path(&self, id: TrackId) -> Option<std::path::PathBuf> {
        let t = self.lib.track(id)?;
        match onde_library::covers::cover_source(&self.lib, t.album)? {
            onde_library::covers::CoverSource::File(p) => Some(p),
            src => Some(onde_library::covers::thumb_path(
                &self.paths.covers(),
                onde_library::covers::cache_key(&src),
                256,
            )),
        }
    }

    /// Écran verrouillé (mis à jour seulement aux changements : le système extrapole).
    fn publish_now_playing(&self, elapsed: f64) {
        let Some(p) = self.playback.as_ref() else {
            return;
        };
        let artwork = self.now.and_then(|id| self.artwork_path(id));
        let info = self.now.and_then(|id| self.lib.track(id)).map(|t| {
            let album = self
                .lib
                .album(t.album)
                .map_or("", |a| self.lib.str(a.title));
            NowPlaying {
                artwork: artwork.as_deref(),
                title: self.lib.str(t.title),
                artist: self.lib.str(t.artist),
                album,
                duration: f64::from(t.duration_ms) / 1000.0,
                elapsed,
                playing: self.playing,
            }
        });
        p.now_playing(info);
    }

    /// Timer de position : seulement app au premier plan, en lecture. 2 Hz si le lecteur
    /// plein écran est ouvert, sinon 1 Hz (fine barre du mini-lecteur).
    fn update_position_timer(&mut self) {
        if self.foreground && self.playing && self.now.is_some() {
            let interval = Duration::from_millis(if self.player_open { 500 } else { 1000 });
            if !self.position_timer.running() || self.position_timer.interval() != interval {
                self.position_timer
                    .start(slint::TimerMode::Repeated, interval, || {
                        with_app(|a| a.tick_position())
                    });
            }
        } else {
            self.position_timer.stop();
        }
    }

    fn tick_position(&self) {
        let (Some(ui), Some(p)) = (self.ui(), self.playback.as_ref()) else {
            return;
        };
        let mut pos = self.resume_at.unwrap_or_else(|| p.position());
        // Jamais au-delà de la durée affichée (durées approximatives de certains fichiers).
        let dur = f64::from(ui.get_duration());
        if dur > 0.0 {
            pos = pos.min(dur);
        }
        if self.resume_at.is_none() && self.playing {
            self.last_pos.set(pos);
        }
        ui.set_position(pos as f32);
        ui.set_position_text(fmt_duration((pos * 1000.0) as u32));
        self.show_lyrics_line(pos);
    }

    // ------------------------------------------------------------------ paroles

    /// Paroles à suivre : seulement app au premier plan, lecteur plein écran ouvert (elles sont
    /// juste sous le lecteur). Sinon rien n'est chargé ni gardé, et aucun timer ne tourne.
    fn refresh_lyrics(&mut self) {
        let track = if self.foreground && self.player_open {
            self.now.and_then(|id| self.lib.path(id))
        } else {
            None
        };
        if !self.lyrics.borrow_mut().set_track(track.clone()) {
            return;
        }
        self.lyrics_timer.stop();
        if let Some(ui) = self.ui() {
            let player = ui.global::<PlayerState>();
            player.set_lyrics_state(0);
            player.set_lyrics_line(-1);
            player.set_lyrics(ModelRc::default());
        }
        let Some(track) = track else { return };
        let Some(file) = onde_sync::client::lyrics_path(&track) else {
            self.lyrics_loaded(&track, None);
            return;
        };
        // Lecture du fichier hors du thread UI ; le résultat revient par `post`.
        let _ = std::thread::Builder::new()
            .name("onde-lyrics".into())
            .spawn(move || {
                let loaded = lyrics::load(&file);
                post(move |a| a.lyrics_loaded(&track, loaded));
            });
    }

    fn lyrics_loaded(&mut self, track: &std::path::Path, loaded: Option<onde_core::Lyrics>) {
        if !self.lyrics.borrow_mut().loaded(track, loaded) {
            return;
        }
        if let Some(ui) = self.ui() {
            let pane = self.lyrics.borrow();
            let player = ui.global::<PlayerState>();
            if let Some(l) = pane.lyrics() {
                let lines: Vec<LyricLine> = (0..l.len())
                    .map(|i| LyricLine {
                        text: l.text(i).into(),
                        start: l.start_ms(i).unwrap_or(0) as f32 / 1000.0,
                    })
                    .collect();
                player.set_lyrics(ModelRc::new(VecModel::from(lines)));
            }
            player.set_lyrics_state(match pane.state() {
                lyrics::State::Ready => 1,
                lyrics::State::Missing => 2,
                lyrics::State::Idle => 0,
            });
        }
        self.tick_position();
    }

    /// Affiche la ligne en cours si elle a changé, puis arme le timer pour la suivante
    /// (en lecture seulement). Appelé à chaque rafraîchissement de la position et par le
    /// timer lui-même.
    fn show_lyrics_line(&self, pos: f64) {
        let Some(ui) = self.ui() else { return };
        let mut pane = self.lyrics.borrow_mut();
        if pane.state() != lyrics::State::Ready {
            return;
        }
        let pos_ms = (pos.max(0.0) * 1000.0) as u32;
        if let Some(line) = pane.line_changed(pos_ms) {
            ui.global::<PlayerState>()
                .set_lyrics_line(line.map_or(-1, |l| l as i32));
        }
        let speed = if self.speed_enabled { self.speed } else { 1.0 };
        match pane.next_delay(pos_ms, speed) {
            Some(delay) if self.playing && self.resume_at.is_none() => {
                self.lyrics_timer
                    .start(slint::TimerMode::SingleShot, delay, || {
                        with_app(|a| a.tick_position())
                    });
            }
            _ => self.lyrics_timer.stop(),
        }
    }

    pub fn player_opened(&mut self, open: bool) {
        self.player_open = open;
        self.refresh_now_playing();
    }

    pub fn cover_loaded(&mut self, l: Loaded) {
        let (subject, size) = (l.subject, l.size);
        self.covers.borrow_mut().deliver(l);
        if self
            .now
            .and_then(|id| self.lib.track(id))
            .is_some_and(|t| subject == Subject::Album(t.album))
        {
            self.refresh_now_playing();
        }
        self.screens_image_changed(subject, size);
    }
}
