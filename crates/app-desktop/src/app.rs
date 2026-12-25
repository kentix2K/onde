//! État de l'application (thread UI uniquement) et réactions aux actions de l'utilisateur.
//!
//! Synchronisation file ↔ moteur : la file `onde-core` décide de l'ordre ; le moteur ne reçoit
//! que le morceau courant et le suivant. Quand un morceau démarre (événement du moteur), on
//! prépare aussitôt le suivant (`SetUpcoming`) : la lecture reste gapless, et toute
//! modification de la file (lire ensuite, aléatoire, répétition) s'applique sans coupure.
//!
//! Playlists, favoris et écoutes sont rattachés aux **chemins** des fichiers (`path_index`
//! fait le lien avec les numéros de l'index courant).

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use onde_audio::{Command, Event, Player};
use onde_core::{PlayQueue, Repeat};
use onde_library::{AlbumId, Library, TrackId, TrackSort};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use crate::covers_ui::{CoverUi, Loaded};
use crate::generated::{AppWindow, PlaylistItem};
use crate::models::{
    AlbumGridModel, ArtistsModel, QueueModel, TrackState, TracksModel, fmt_duration,
};
use crate::paths::{AppPaths, merge_roots};
use crate::settings::Settings;
use crate::workers::{LibEvent, SearchMsg, spawn_scan};
use onde_appdata::lyrics::{self, LyricsPane};
use onde_appdata::pathindex::PathIndex;
use onde_appdata::userdata::{self, UserData};

/// Vues (mêmes numéros que `Views` dans `app.slint`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Tracks,
    Albums,
    Artists,
    Queue,
    Album(AlbumId),
    Artist(u32),
    Search,
    Playlist(u64),
    Favorites,
    Recent,
    Equalizer,
    Sync,
    Lyrics,
}

impl View {
    fn slint_index(self) -> i32 {
        match self {
            View::Tracks => 0,
            View::Albums => 1,
            View::Artists => 2,
            View::Playlist(_) => 3,
            View::Queue => 4,
            View::Album(_) | View::Artist(_) | View::Search => 5,
            View::Favorites => 6,
            View::Recent => 7,
            View::Equalizer => 8,
            View::Sync => 9,
            View::Lyrics => 10,
        }
    }
}

/// Écoute en cours de comptage : elle compte après min(30 s, moitié du morceau) **entendues**
/// (le temps en pause ne compte pas).
struct PendingPlay {
    id: TrackId,
    remaining: Duration,
    /// Début de la période de lecture en cours (`None` en pause).
    since: Option<Instant>,
}

pub struct App {
    pub ui: slint::Weak<AppWindow>,
    pub lib: Arc<Library>,
    pub paths: AppPaths,
    pub roots: Vec<PathBuf>,
    pub player: Option<Player>,
    queue: PlayQueue<TrackId>,
    /// Ce qui a été confié au moteur : `engine[i]` = morceau d'indice `i` dans sa file.
    engine: Vec<TrackId>,
    view: View,
    view_before_search: View,
    sort: TrackSort,
    sort_by_plays: bool,
    sort_desc: bool,
    pub tracks: Rc<TracksModel>,
    pub albums: Rc<AlbumGridModel>,
    pub artists: Rc<ArtistsModel>,
    pub queue_model: Rc<QueueModel>,
    pub covers: Rc<RefCell<CoverUi>>,
    pub search_tx: crossbeam_channel::Sender<SearchMsg>,
    search_generation: u64,
    now: Option<TrackId>,
    now_duration_ms: u32,
    playing: bool,
    position_timer: slint::Timer,
    pub minimized: bool,
    scanning: bool,
    rescan_requested: bool,
    pub pending_drops: Vec<PathBuf>,
    pub settings: Settings,
    eq_gains: Rc<VecModel<f32>>,
    pub user: UserData,
    /// Chemin → numéro de morceau dans l'index courant.
    path_index: PathIndex,
    /// Doublons ignorés par le dernier scan : chemin ignoré → chemin gardé.
    aliases: std::collections::HashMap<String, String>,
    state: Rc<TrackState>,
    playlists_model: Rc<VecModel<PlaylistItem>>,
    /// Vue playlist : ligne affichée → indice dans la playlist (les fichiers absents de
    /// l'index ne sont pas affichés mais restent dans la playlist).
    playlist_rows: Vec<usize>,
    anchor: Option<usize>,
    /// Clic simple sur une ligne déjà sélectionnée : la sélection ne se réduit qu'au
    /// relâchement (sinon on ne pourrait pas glisser une multi-sélection).
    press_defer: Option<usize>,
    counting: Option<PendingPlay>,
    count_timer: slint::Timer,
    /// Paroles du morceau en cours (chargées seulement quand la vue « Paroles » est affichée).
    lyrics: RefCell<LyricsPane>,
    /// Timer à un coup : sonne au début de la ligne suivante.
    lyrics_timer: slint::Timer,
    pub sync: crate::sync_host::SyncHost,
    sync_devices: Rc<VecModel<SharedString>>,
    sync_info: String,
}

thread_local! {
    /// L'état de l'appli, accessible depuis les callbacks du thread UI (y compris ceux
    /// planifiés par d'autres threads via `invoke_from_event_loop`).
    pub static APP: RefCell<Option<Rc<RefCell<App>>>> = const { RefCell::new(None) };
}

/// Exécute `f` sur l'état de l'appli (thread UI). Sans effet si l'appli est déjà fermée.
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

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Marque du pluriel d'un participe (« ajouté » / « ajoutés »).
fn pl_s(n: usize) -> &'static str {
    if n > 1 { "s" } else { "" }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n > 1 { many } else { one })
}

impl App {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        ui: &AppWindow,
        lib: Arc<Library>,
        paths: AppPaths,
        roots: Vec<PathBuf>,
        player: Option<Player>,
        covers: Rc<RefCell<CoverUi>>,
        search_tx: crossbeam_channel::Sender<SearchMsg>,
    ) -> App {
        let state = Rc::new(TrackState::default());
        let tracks = Rc::new(TracksModel::new(lib.clone(), state.clone()));
        let albums = Rc::new(AlbumGridModel::new(lib.clone(), covers.clone()));
        let artists = Rc::new(ArtistsModel::new(lib.clone()));
        let queue_model = Rc::new(QueueModel::new(lib.clone()));
        ui.set_tracks(ModelRc::from(tracks.clone()));
        ui.set_album_rows(ModelRc::from(albums.clone()));
        ui.set_artists(ModelRc::from(artists.clone()));
        ui.set_queue(ModelRc::from(queue_model.clone()));
        let settings = Settings::load(&paths.settings());
        let eq_gains = Rc::new(VecModel::from(settings.eq.gains_db.to_vec()));
        ui.set_eq_gains(ModelRc::from(eq_gains.clone()));
        let presets: Vec<SharedString> = onde_audio::EQ_PRESETS
            .iter()
            .map(|(n, _)| SharedString::from(*n))
            .collect();
        ui.set_eq_presets(ModelRc::new(VecModel::from(presets)));
        let playlists_model = Rc::new(VecModel::default());
        ui.set_playlists(ModelRc::from(playlists_model.clone()));
        let user = UserData::load(&paths.data_dir);
        let sync = crate::sync_host::SyncHost::new(&paths.data_dir);
        let sync_devices = Rc::new(VecModel::default());
        ui.set_sync_devices(ModelRc::from(sync_devices.clone()));
        App {
            ui: ui.as_weak(),
            lib,
            paths,
            roots,
            player,
            queue: PlayQueue::new().with_seed(seed()),
            engine: Vec::new(),
            view: View::Tracks,
            view_before_search: View::Tracks,
            sort: TrackSort::Artist,
            sort_by_plays: false,
            sort_desc: false,
            tracks,
            albums,
            artists,
            queue_model,
            covers,
            search_tx,
            search_generation: 0,
            now: None,
            now_duration_ms: 0,
            playing: false,
            position_timer: slint::Timer::default(),
            minimized: false,
            scanning: false,
            rescan_requested: false,
            pending_drops: Vec::new(),
            settings,
            eq_gains,
            user,
            path_index: PathIndex::default(),
            aliases: std::collections::HashMap::new(),
            state,
            playlists_model,
            playlist_rows: Vec::new(),
            anchor: None,
            press_defer: None,
            counting: None,
            count_timer: slint::Timer::default(),
            lyrics: RefCell::new(LyricsPane::default()),
            lyrics_timer: slint::Timer::default(),
            sync,
            sync_devices,
            sync_info: String::new(),
        }
    }

    /// Réglages enregistrés → moteur et UI (au démarrage).
    pub fn apply_settings(&mut self) {
        let volume = self.settings.volume;
        self.set_volume(volume);
        if let Some(ui) = self.ui() {
            ui.set_volume(volume);
        }
        self.refresh_eq();
        self.refresh_playlists_model();
        self.refresh_speed();
        // Aléatoire et répétition : repris de la dernière session.
        self.queue.set_shuffle(self.settings.shuffle);
        self.queue.set_repeat(match self.settings.repeat {
            1 => Repeat::All,
            2 => Repeat::One,
            _ => Repeat::Off,
        });
        if let Some(ui) = self.ui() {
            ui.set_shuffle(self.settings.shuffle);
            ui.set_repeat(i32::from(self.settings.repeat));
        }
    }

    fn save_settings(&self) {
        onde_appdata::persist::save(self.paths.settings(), self.settings.to_text().into_bytes());
    }

    // ------------------------------------------------------------------ égaliseur

    fn refresh_eq(&self) {
        self.send(Command::SetEq(self.settings.eq));
        if let Some(ui) = self.ui() {
            ui.set_eq_enabled(self.settings.eq.enabled);
            let preset = onde_audio::EQ_PRESETS
                .iter()
                .position(|(n, _)| *n == self.settings.eq_preset)
                .map_or(-1, |i| i as i32);
            ui.set_eq_preset(preset);
        }
        for (i, g) in self.settings.eq.gains_db.iter().enumerate() {
            if self.eq_gains.row_data(i) != Some(*g) {
                self.eq_gains.set_row_data(i, *g);
            }
        }
    }

    // ------------------------------------------------------------------ vitesse

    /// Vitesse réellement appliquée (1.0 si le mode nightcore / daycore est coupé).
    fn refresh_speed(&self) {
        let s = &self.settings;
        let speed = if s.speed_enabled { s.speed } else { 1.0 };
        self.send(Command::SetSpeed(f64::from(speed)));
        if let Some(ui) = self.ui() {
            ui.set_speed_enabled(s.speed_enabled);
            ui.set_speed(s.speed);
        }
    }

    pub fn speed_toggle(&mut self) {
        self.settings.speed_enabled = !self.settings.speed_enabled;
        self.refresh_speed();
        self.save_settings();
    }

    /// Curseur relâché : arrondi au centième, appliqué et enregistré.
    pub fn speed_set(&mut self, speed: f32) {
        self.settings.speed = ((speed * 100.0).round() / 100.0).clamp(0.7, 1.4);
        self.settings.speed_enabled = true;
        self.refresh_speed();
        self.save_settings();
    }

    pub fn eq_toggle(&mut self) {
        self.settings.eq.enabled = !self.settings.eq.enabled;
        self.refresh_eq();
        self.save_settings();
    }

    pub fn eq_select_preset(&mut self, i: usize) {
        if let Some((name, gains)) = onde_audio::EQ_PRESETS.get(i) {
            self.settings.eq.gains_db = *gains;
            self.settings.eq_preset = (*name).to_string();
            // Choisir un préréglage, c'est vouloir l'entendre : on active l'égaliseur.
            self.settings.eq.enabled = true;
            self.refresh_eq();
            self.save_settings();
        }
    }

    /// Une bande bouge (pendant le glisser) : arrondi au demi-décibel, envoyé au moteur.
    pub fn eq_band(&mut self, band: usize, db: f32) {
        let db = (db * 2.0).round() / 2.0;
        let Some(g) = self.settings.eq.gains_db.get_mut(band) else {
            return;
        };
        if *g == db && self.settings.eq.enabled {
            return;
        }
        *g = db;
        self.settings.eq.enabled = true;
        self.settings.eq_preset = onde_audio::EQ_PRESETS
            .iter()
            .find(|(_, p)| *p == self.settings.eq.gains_db)
            .map_or(String::new(), |(n, _)| (*n).to_string());
        self.refresh_eq();
    }

    pub fn eq_commit(&self) {
        self.save_settings();
    }

    pub fn volume_commit(&self) {
        self.save_settings();
    }

    fn ui(&self) -> Option<AppWindow> {
        self.ui.upgrade()
    }

    fn send(&self, c: Command) {
        if let Some(p) = &self.player {
            let _ = p.send(c);
        }
    }

    fn path_str(&self, id: TrackId) -> Option<String> {
        self.lib.path(id).map(|p| p.to_string_lossy().into_owned())
    }

    // ------------------------------------------------------------------ bibliothèque

    /// Nouvel index (démarrage ou fin de scan) : on rafraîchit tout ce qui en dépend.
    pub fn set_library(&mut self, lib: Arc<Library>) {
        // La file garde ses morceaux : on retrouve leurs nouveaux numéros par le chemin.
        let old = self.lib.clone();
        let mut index = PathIndex::build(&lib);
        index.set_aliases(self.aliases.clone());
        let remap = |id: &TrackId| {
            old.path(*id)
                .and_then(|p| index.get(&lib, p.to_string_lossy().as_ref()))
        };
        self.queue.remap(remap);
        self.engine = self.engine.iter().filter_map(remap).collect();
        self.now = self.now.and_then(|id| remap(&id));
        if let Some(c) = self.counting.as_mut() {
            match remap(&c.id) {
                Some(id) => c.id = id,
                None => {
                    self.counting = None;
                    self.count_timer.stop();
                }
            }
        }
        self.path_index = index;
        self.lib = lib.clone();
        self.rebuild_track_state();
        let _ = self.search_tx.send(SearchMsg::SetLibrary(lib.clone()));
        self.covers.borrow_mut().clear();
        self.artists.set(&lib);
        self.refresh_view();
        self.refresh_queue();
        self.refresh_now_playing();
        self.refresh_playlists_model();
        if let Some(ui) = self.ui() {
            ui.set_empty_library(lib.track_count() == 0);
        }
        self.sync.rebuild(lib, self.paths.covers());
        self.sync_refresh_ui();
    }

    /// Favoris et écoutes → vecteurs indexés par numéro de morceau (lus par le modèle).
    fn rebuild_track_state(&self) {
        let n = self.lib.track_count();
        let mut fav = vec![false; n];
        for p in self.user.favorites.items() {
            if let Some(id) = self.path_index.get(&self.lib, p) {
                fav[id as usize] = true;
            }
        }
        let mut plays = vec![0u32; n];
        for (p, c) in self.user.plays.iter() {
            if let Some(id) = self.path_index.get(&self.lib, p) {
                plays[id as usize] = c;
            }
        }
        *self.state.fav.borrow_mut() = fav;
        *self.state.plays.borrow_mut() = plays;
    }

    pub fn start_scan(&mut self) {
        if self.roots.is_empty() {
            return;
        }
        if self.scanning {
            self.rescan_requested = true;
            return;
        }
        self.scanning = true;
        self.set_status("Analyse de la bibliothèque…".into());
        spawn_scan(
            self.lib.clone(),
            self.roots.clone(),
            self.paths.library(),
            self.paths.covers(),
            |ev| {
                post(move |app| app.on_lib_event(ev));
            },
        );
    }

    fn on_lib_event(&mut self, ev: LibEvent) {
        match ev {
            LibEvent::Progress(t) => self.set_status(t),
            LibEvent::Scanned(lib, summary, external) => {
                self.scanning = false;
                self.aliases = external.aliases.into_iter().collect();
                // Musique récupérée d'un iPhone : proposée au téléphone sous ses propres clés.
                self.sync.set_phone_keys(external.phone_keys);
                self.migrate_duplicates();
                self.set_library(lib);
                let esound_playlists = external.playlists;
                self.set_status(summary);
                // Playlists d'eSound : importées une seule fois (ensuite, ce sont celles
                // d'onde, que l'utilisateur modifie à sa guise).
                if !self.settings.esound_imported && !esound_playlists.is_empty() {
                    self.settings.esound_imported = true;
                    self.save_settings();
                    let n = esound_playlists.len();
                    self.import_playlists(esound_playlists, false);
                    self.set_status(format!(
                        "{} importée{} depuis eSound",
                        plural(n, "playlist", "playlists"),
                        pl_s(n)
                    ));
                }
                if self.rescan_requested {
                    self.rescan_requested = false;
                    self.start_scan();
                }
            }
            LibEvent::CoversReady => {
                // Les nouvelles pochettes partent aussi vers le téléphone.
                self.sync.rebuild(self.lib.clone(), self.paths.covers());
                self.covers.borrow_mut().forget_missing();
                self.albums.reset();
                self.refresh_now_playing();
            }
        }
    }

    /// Playlists, favoris et écoutes qui pointent sur un doublon ignoré : on les redirige vers
    /// le fichier gardé (et on enregistre ce qui a changé).
    fn migrate_duplicates(&mut self) {
        if self.aliases.is_empty() {
            return;
        }
        let mut changed_lists = Vec::new();
        for p in self.user.playlists.all() {
            if p.items.iter().any(|i| self.aliases.contains_key(i)) {
                changed_lists.push(p.id);
            }
        }
        for &id in &changed_lists {
            if let Some(p) = self.user.playlists.get_mut(id) {
                for item in &mut p.items {
                    if let Some(kept) = self.aliases.get(item) {
                        *item = kept.clone();
                    }
                }
            }
        }
        let dups: Vec<(String, String)> = self
            .aliases
            .iter()
            .map(|(a, b)| (a.clone(), b.clone()))
            .collect();
        let mut fav_changed = false;
        let mut plays_changed = false;
        for (dup, kept) in &dups {
            fav_changed |= self.user.favorites.replace_path(dup, kept);
            plays_changed |= self.user.plays.merge_into(dup, kept);
        }
        // Enregistrement (les infos M3U8 seront complètes au prochain enregistrement).
        for id in changed_lists {
            self.save_playlist(id);
        }
        if fav_changed {
            self.save_favorites();
        }
        if plays_changed {
            onde_appdata::persist::save(
                userdata::plays_file(&self.paths.data_dir),
                self.user.plays.to_text().into_bytes(),
            );
        }
    }

    pub fn add_roots(&mut self, added: Vec<PathBuf>) {
        if merge_roots(&mut self.roots, added) {
            if let Err(e) = self.paths.save_roots(&self.roots) {
                self.set_status(format!(
                    "Impossible d'enregistrer la liste des dossiers : {e}"
                ));
            }
            self.start_scan();
        }
    }

    pub fn set_status(&self, s: String) {
        if let Some(ui) = self.ui() {
            ui.set_status_text(s.into());
        }
    }

    // ------------------------------------------------------------------ vues

    pub fn navigate(&mut self, v: View) {
        if v != View::Search && !matches!(self.view, View::Search) {
            self.view_before_search = v;
        }
        if v != View::Search
            && let Some(ui) = self.ui()
            && !ui.get_query().is_empty()
        {
            ui.set_query(SharedString::new());
        }
        if let Some(ui) = self.ui() {
            ui.set_renaming(false);
            ui.set_confirm_delete(false);
        }
        self.view = v;
        self.refresh_view();
        self.refresh_lyrics();
    }

    fn track_view_ids(&self) -> Vec<TrackId> {
        if self.sort_by_plays {
            let plays = self.state.plays.borrow();
            let count = |id: &TrackId| plays.get(*id as usize).copied().unwrap_or(0);
            let mut ids = self.lib.sorted(TrackSort::Artist).to_vec();
            // Tri stable : à nombre d'écoutes égal, l'ordre par artiste est gardé.
            if self.sort_desc {
                ids.sort_by_key(count);
            } else {
                ids.sort_by_key(|id| std::cmp::Reverse(count(id)));
            }
            return ids;
        }
        let mut ids = self.lib.sorted(self.sort).to_vec();
        if self.sort_desc {
            ids.reverse();
        }
        ids
    }

    /// Comme `refresh_view`, mais garde la position de défilement (édition d'une playlist).
    fn refresh_view_keep_scroll(&mut self) {
        let scroll = self.ui().map(|ui| ui.get_tracks_scroll());
        self.refresh_view();
        if let (Some(ui), Some(y)) = (self.ui(), scroll) {
            ui.set_tracks_scroll(y);
        }
    }

    pub fn refresh_view(&mut self) {
        let Some(ui) = self.ui() else { return };
        let lib = self.lib.clone();
        let (title, subtitle): (SharedString, SharedString) = match self.view {
            View::Tracks => {
                self.tracks.set(&lib, self.track_view_ids());
                (
                    "Morceaux".into(),
                    slint::format!("{} morceaux", lib.track_count()),
                )
            }
            View::Albums => {
                self.albums.set(&lib, lib.albums_by_title().to_vec());
                self.layout_changed();
                (
                    "Albums".into(),
                    slint::format!("{} albums", lib.album_count()),
                )
            }
            View::Artists => (
                "Artistes".into(),
                slint::format!("{} artistes", lib.artist_count()),
            ),
            View::Queue => {
                self.refresh_queue();
                (
                    "File d'attente".into(),
                    slint::format!("{} morceaux", self.queue.len()),
                )
            }
            View::Album(a) => {
                let ids = lib.album_tracks(a).to_vec();
                let rec = lib.album(a);
                let title = rec.map_or("", |r| lib.str(r.title));
                let artist = rec.map_or("", |r| lib.str(r.artist));
                let n = ids.len();
                self.tracks.set(&lib, ids);
                (
                    if title.is_empty() {
                        "Album inconnu".into()
                    } else {
                        title.into()
                    },
                    slint::format!(
                        "{} · {} morceaux",
                        if artist.is_empty() {
                            "Artiste inconnu"
                        } else {
                            artist
                        },
                        n
                    ),
                )
            }
            View::Artist(ar) => {
                let name = lib
                    .artists()
                    .get(ar as usize)
                    .map(|a| a.name)
                    .unwrap_or_default();
                let ids: Vec<TrackId> = lib
                    .sorted(TrackSort::Artist)
                    .iter()
                    .copied()
                    .filter(|&t| lib.track(t).is_some_and(|r| r.artist == name))
                    .collect();
                let n = ids.len();
                self.tracks.set(&lib, ids);
                let name = lib.str(name);
                (
                    if name.is_empty() {
                        "Artiste inconnu".into()
                    } else {
                        name.into()
                    },
                    slint::format!("{n} morceaux"),
                )
            }
            View::Search => ("Recherche".into(), SharedString::new()),
            View::Playlist(id) => match self.user.playlists.get(id) {
                Some(p) => {
                    let mut ids = Vec::with_capacity(p.items.len());
                    self.playlist_rows.clear();
                    let mut total_ms = 0u64;
                    for (i, path) in p.items.iter().enumerate() {
                        if let Some(t) = self.path_index.get(&lib, path) {
                            ids.push(t);
                            self.playlist_rows.push(i);
                            total_ms += u64::from(lib.track(t).map_or(0, |r| r.duration_ms));
                        }
                    }
                    let missing = p.items.len() - ids.len();
                    let mut sub = format!(
                        "{} · {}",
                        plural(ids.len(), "morceau", "morceaux"),
                        fmt_duration(total_ms.min(u64::from(u32::MAX)) as u32)
                    );
                    if missing > 0 {
                        sub.push_str(&format!(
                            " · {} (fichiers absents de la bibliothèque)",
                            plural(missing, "introuvable", "introuvables")
                        ));
                    }
                    let name = p.name.clone();
                    self.tracks.set(&lib, ids);
                    (name.into(), sub.into())
                }
                None => {
                    self.view = View::Tracks;
                    return self.refresh_view();
                }
            },
            View::Favorites => {
                // Le plus récemment aimé en premier.
                let ids: Vec<TrackId> = self
                    .user
                    .favorites
                    .items()
                    .iter()
                    .rev()
                    .filter_map(|p| self.path_index.get(&lib, p))
                    .collect();
                let n = ids.len();
                self.tracks.set(&lib, ids);
                (
                    "Favoris".into(),
                    if n == 0 {
                        "Clique sur ♡ (ou clic droit → Ajouter aux favoris) pour en ajouter".into()
                    } else {
                        plural(n, "morceau", "morceaux").into()
                    },
                )
            }
            View::Recent => {
                let mut ids = lib.sorted(TrackSort::Added).to_vec();
                ids.reverse();
                let n = ids.len();
                self.tracks.set(&lib, ids);
                (
                    "Récemment ajoutés".into(),
                    slint::format!("{n} morceaux, du plus récent au plus ancien"),
                )
            }
            View::Equalizer => ("Égaliseur".into(), "10 bandes, de 31 Hz à 16 kHz".into()),
            View::Lyrics => ("Paroles".into(), SharedString::new()),
            View::Sync => {
                self.sync_refresh_ui();
                (
                    "iPhone".into(),
                    "Synchronisation par câble USB ou par le Wi-Fi de la maison".into(),
                )
            }
        };
        self.anchor = None;
        self.press_defer = None;
        ui.set_view(self.view.slint_index());
        ui.set_view_title(title);
        if self.view != View::Search {
            ui.set_view_subtitle(subtitle);
        }
        ui.set_current_playlist(match self.view {
            View::Playlist(id) => id as i32,
            _ => -1,
        });
        ui.set_sort_column(if self.view == View::Tracks {
            if self.sort_by_plays {
                4
            } else {
                sort_column(self.sort)
            }
        } else {
            -1
        });
        ui.set_sort_desc(self.sort_desc);
        ui.set_tracks_scroll(0.0);
        self.tracks.set_playing(self.now);
    }

    pub fn sort_by(&mut self, column: i32) {
        if self.view != View::Tracks {
            return;
        }
        if column == 4 {
            if self.sort_by_plays {
                self.sort_desc = !self.sort_desc;
            } else {
                self.sort_by_plays = true;
                self.sort_desc = false;
            }
            self.refresh_view();
            return;
        }
        let s = match column {
            0 => TrackSort::Title,
            1 => TrackSort::Artist,
            2 => TrackSort::Album,
            _ => TrackSort::Duration,
        };
        if s == self.sort && !self.sort_by_plays {
            self.sort_desc = !self.sort_desc;
        } else {
            self.sort = s;
            self.sort_by_plays = false;
            self.sort_desc = false;
        }
        self.refresh_view();
    }

    /// La largeur de la zone principale a changé : nombre d'albums par ligne.
    pub fn layout_changed(&self) {
        if let Some(ui) = self.ui() {
            let w = ui.get_content_width() - 32.0;
            let per_row = ((w + 16.0) / (176.0 + 16.0)).floor().max(1.0) as usize;
            self.albums.set_per_row(per_row);
        }
    }

    // ------------------------------------------------------------------ recherche

    pub fn search_changed(&mut self, text: String) {
        self.search_generation += 1;
        if text.trim().is_empty() {
            let back = self.view_before_search;
            self.view = back;
            self.refresh_view();
            return;
        }
        if self.view != View::Search {
            self.view_before_search = self.view;
            self.view = View::Search;
            self.tracks.set(&self.lib, Vec::new());
            self.refresh_view();
        }
        let _ = self.search_tx.send(SearchMsg::Query {
            generation: self.search_generation,
            text,
        });
    }

    pub fn search_done(&mut self, generation: u64, ids: Vec<TrackId>) {
        if generation != self.search_generation || self.view != View::Search {
            return; // résultat dépassé par une frappe plus récente
        }
        if let Some(ui) = self.ui() {
            ui.set_view_subtitle(slint::format!("{} résultats", ids.len()));
        }
        self.tracks.set(&self.lib, ids);
        self.tracks.set_playing(self.now);
    }

    // ------------------------------------------------------------------ sélection

    pub fn row_pressed(&mut self, row: usize, ctrl: bool, shift: bool) {
        if row >= self.tracks.len() {
            return;
        }
        self.press_defer = None;
        let mut sel = self.tracks.selected.borrow().clone();
        if shift {
            let a = self.anchor.unwrap_or(row);
            if !ctrl {
                sel.clear();
            }
            sel.extend(a.min(row)..=a.max(row));
        } else if ctrl {
            if !sel.remove(&row) {
                sel.insert(row);
            }
            self.anchor = Some(row);
        } else if sel.contains(&row) {
            self.press_defer = Some(row);
            self.anchor = Some(row);
            return;
        } else {
            sel.clear();
            sel.insert(row);
            self.anchor = Some(row);
        }
        self.tracks.set_selection(sel);
    }

    pub fn row_released(&mut self, row: usize, ctrl: bool, shift: bool) {
        if self.press_defer.take() == Some(row) && !ctrl && !shift {
            self.tracks.set_selection(BTreeSet::from([row]));
        }
    }

    pub fn select_all(&mut self) {
        if self.is_track_list() {
            self.tracks.set_selection((0..self.tracks.len()).collect());
        }
    }

    pub fn clear_selection(&mut self) {
        self.tracks.set_selection(BTreeSet::new());
    }

    fn is_track_list(&self) -> bool {
        !matches!(
            self.view,
            View::Albums | View::Artists | View::Queue | View::Equalizer | View::Lyrics
        )
    }

    /// Lignes visées par une action sur la ligne `row` (menu contextuel, cœur) : toute la
    /// sélection si `row` en fait partie, sinon `row` seule (qui devient la sélection).
    fn action_rows(&mut self, row: usize) -> Vec<usize> {
        let sel = self.tracks.selected.borrow().clone();
        if sel.contains(&row) {
            sel.into_iter().collect()
        } else if row < self.tracks.len() {
            self.tracks.set_selection(BTreeSet::from([row]));
            self.anchor = Some(row);
            vec![row]
        } else {
            Vec::new()
        }
    }

    fn rows_to_ids(&self, rows: &[usize]) -> Vec<TrackId> {
        rows.iter().filter_map(|&r| self.tracks.id_at(r)).collect()
    }

    fn ids_to_paths(&self, ids: &[TrackId]) -> Vec<String> {
        ids.iter().filter_map(|&id| self.path_str(id)).collect()
    }

    // ------------------------------------------------------------------ lecture

    /// Double-clic ou « Lire » : une multi-sélection qui contient la ligne est lue seule ;
    /// sinon on lit la liste affichée à partir de la ligne.
    pub fn play_row(&mut self, row: usize) {
        let sel = self.tracks.selected.borrow().clone();
        if sel.len() > 1 && sel.contains(&row) {
            let rows: Vec<usize> = sel.into_iter().collect();
            let start = rows.iter().position(|&r| r == row).unwrap_or(0);
            let ids = self.rows_to_ids(&rows);
            if !ids.is_empty() {
                self.queue.set(ids, start);
                self.start_current();
            }
            return;
        }
        let ids = self.tracks.ids.borrow().clone();
        if row < ids.len() {
            self.queue.set(ids, row);
            self.start_current();
        }
    }

    /// Bouton « Lire » de l'en-tête : toute la liste affichée.
    pub fn play_all(&mut self) {
        let ids = self.tracks.ids.borrow().clone();
        if ids.is_empty() {
            return;
        }
        // En mode aléatoire, on démarre sur un morceau au hasard plutôt que toujours le premier.
        let start = if self.queue.shuffle() {
            (seed() as usize) % ids.len()
        } else {
            0
        };
        self.queue.set(ids, start);
        self.start_current();
    }

    pub fn play_next_row(&mut self, row: usize) {
        let rows = self.action_rows(row);
        let ids = self.rows_to_ids(&rows);
        if ids.is_empty() {
            return;
        }
        let was_empty = self.queue.is_empty();
        // Insérés « juste après le morceau en cours » un par un : à l'envers pour garder l'ordre.
        for &id in ids.iter().rev() {
            self.queue.play_next(id);
        }
        if was_empty {
            self.start_current()
        } else {
            self.sync_upcoming()
        }
        self.refresh_queue();
        if ids.len() > 1 {
            self.set_status(format!(
                "{} lu{} ensuite",
                plural(ids.len(), "morceau", "morceaux"),
                pl_s(ids.len())
            ));
        }
    }

    pub fn enqueue_row(&mut self, row: usize) {
        let rows = self.action_rows(row);
        let ids = self.rows_to_ids(&rows);
        if ids.is_empty() {
            return;
        }
        let was_empty = self.queue.is_empty();
        for &id in &ids {
            self.queue.enqueue(id);
        }
        if was_empty {
            self.start_current()
        } else {
            self.sync_upcoming()
        }
        self.refresh_queue();
        self.set_status(format!(
            "{} ajouté{} à la file d'attente",
            plural(ids.len(), "morceau", "morceaux"),
            pl_s(ids.len())
        ));
    }

    /// Démarre le morceau courant de la file (et prépare le suivant).
    fn start_current(&mut self) {
        let Some(&cur) = self.queue.current() else {
            return;
        };
        let mut paths = Vec::new();
        self.engine.clear();
        if let Some(p) = self.lib.path(cur) {
            paths.push(p);
            self.engine.push(cur);
        }
        if let Some(&next) = self.queue.peek_next()
            && let Some(p) = self.lib.path(next)
        {
            paths.push(p);
            self.engine.push(next);
        }
        self.send(Command::Load {
            queue: paths,
            start: 0,
            start_secs: 0.0,
        });
        self.now = Some(cur);
        self.playing = true;
        self.refresh_now_playing();
        self.refresh_queue();
    }

    /// Recalcule le morceau suivant confié au moteur (après une modification de la file).
    fn sync_upcoming(&mut self) {
        let Some(pos) = self
            .now
            .and_then(|n| self.engine.iter().rposition(|&e| e == n))
        else {
            return;
        };
        self.engine.truncate(pos + 1);
        let mut paths = Vec::new();
        if let Some(&next) = self.queue.peek_next()
            && let Some(p) = self.lib.path(next)
        {
            paths.push(p);
            self.engine.push(next);
        }
        self.send(Command::SetUpcoming(paths));
    }

    pub fn on_player_event(&mut self, ev: Event) {
        match ev {
            Event::TrackStarted { index, .. } => {
                let Some(&id) = self.engine.get(index) else {
                    return;
                };
                if index > 0 {
                    // Enchaînement naturel : la file avance.
                    self.queue.advance();
                }
                self.now = Some(id);
                self.playing = true;
                self.start_counting(id);
                self.sync_upcoming();
                self.refresh_now_playing();
                self.refresh_queue();
            }
            Event::TrackFailed { index, error, .. } => {
                if let Some(&id) = self.engine.get(index) {
                    let name = self
                        .lib
                        .track(id)
                        .map_or(String::new(), |t| self.lib.str(t.title).to_string());
                    self.set_status(format!("Morceau illisible ignoré : {name} ({error})"));
                    // C'était le morceau suivant : on le retire de la file et on donne au
                    // moteur celui d'après (sinon la lecture s'arrêtait sur ce fichier).
                    let next_pos = self.queue.current_index().map(|c| c + 1);
                    if let Some(i) = next_pos
                        && self.queue.items().get(i) == Some(&id)
                        && self.now.is_some_and(|n| n != id)
                    {
                        self.queue.remove(i);
                        self.sync_upcoming();
                        self.refresh_queue();
                    }
                }
            }
            Event::EndOfQueue => {
                // Le moteur n'a plus rien, mais la file continue (le suivant ne lui a pas été
                // donné à temps, ex. après un fichier illisible) : on enchaîne nous-mêmes.
                if self.playing && self.queue.peek_next().is_some() {
                    self.queue.advance();
                    self.start_current();
                    return;
                }
                self.playing = false;
                self.pause_counting();
                self.refresh_play_state();
            }
            Event::DeviceError(e) => self.set_status(format!("Audio : {e}")),
            Event::DeviceOpened { .. } | Event::Seeked { .. } => {}
        }
    }

    pub fn toggle_play(&mut self) {
        if self.now.is_none() {
            // Rien en cours : on lance la liste affichée depuis le début.
            if self.tracks.row_count() > 0 {
                self.play_row(0);
            }
            return;
        }
        let state = self.player.as_ref().map(|p| p.status().state);
        match state {
            Some(onde_audio::PlayState::Stopped) => self.start_current(),
            _ => {
                self.send(Command::TogglePause);
                self.playing = !self.playing;
                if self.playing {
                    self.resume_counting();
                } else {
                    self.pause_counting();
                }
                self.refresh_play_state();
            }
        }
    }

    pub fn next(&mut self) {
        if self.queue.skip_next().is_some() {
            self.start_current();
        }
    }

    pub fn previous(&mut self) {
        let pos = self
            .player
            .as_ref()
            .map_or(0.0, |p| p.status().position_secs);
        if pos > 3.0 {
            self.send(Command::Seek(0.0));
        } else if self.queue.skip_previous().is_some() {
            self.start_current();
        }
    }

    pub fn seek(&mut self, secs: f32) {
        self.send(Command::Seek(f64::from(secs.max(0.0))));
    }

    pub fn set_volume(&mut self, percent: f32) {
        self.settings.volume = percent.clamp(0.0, 100.0);
        // Courbe perceptive : le volume « entendu » suit à peu près le carré du réglage.
        let v = (percent / 100.0).clamp(0.0, 1.0);
        self.send(Command::SetVolume(v * v));
    }

    pub fn toggle_shuffle(&mut self) {
        let on = !self.queue.shuffle();
        self.queue.set_shuffle(on);
        self.settings.shuffle = on;
        self.save_settings();
        self.sync_upcoming();
        self.refresh_queue();
        if let Some(ui) = self.ui() {
            ui.set_shuffle(on);
        }
    }

    pub fn cycle_repeat(&mut self) {
        let r = self.queue.repeat().cycle();
        self.queue.set_repeat(r);
        self.settings.repeat = match r {
            Repeat::Off => 0,
            Repeat::All => 1,
            Repeat::One => 2,
        };
        self.save_settings();
        self.sync_upcoming();
        if let Some(ui) = self.ui() {
            ui.set_repeat(match r {
                Repeat::Off => 0,
                Repeat::All => 1,
                Repeat::One => 2,
            });
        }
    }

    pub fn queue_play(&mut self, i: usize) {
        if self.queue.jump_to(i).is_some() {
            self.start_current();
        }
    }

    pub fn queue_remove(&mut self, i: usize) {
        // Le morceau en cours ne se retire pas (il joue déjà) : on ne retire que les autres.
        if self.queue.current_index() == Some(i) {
            return;
        }
        self.queue.remove(i);
        self.sync_upcoming();
        self.refresh_queue();
    }

    pub fn queue_move(&mut self, from: usize, to: i32) {
        if to < 0 {
            return;
        }
        self.queue.move_item(from, to as usize);
        self.sync_upcoming();
        self.refresh_queue();
    }

    fn refresh_queue(&self) {
        self.queue_model
            .set(&self.lib, self.queue.items(), self.queue.current_index());
        if self.view == View::Queue
            && let Some(ui) = self.ui()
        {
            ui.set_view_subtitle(slint::format!("{} morceaux", self.queue.len()));
        }
    }

    fn refresh_now_playing(&mut self) {
        let Some(ui) = self.ui() else { return };
        self.tracks.set_playing(self.now);
        match self.now.and_then(|id| self.lib.track(id).map(|t| (id, *t))) {
            Some((id, t)) => {
                ui.set_now_title(self.lib.str(t.title).into());
                let artist = self.lib.str(t.artist);
                ui.set_now_artist(if artist.is_empty() {
                    "Artiste inconnu".into()
                } else {
                    artist.into()
                });
                ui.set_now_favorite(
                    self.state
                        .fav
                        .borrow()
                        .get(id as usize)
                        .copied()
                        .unwrap_or(false),
                );
                self.now_duration_ms = t.duration_ms;
                ui.set_duration(t.duration_ms as f32 / 1000.0);
                ui.set_duration_text(fmt_duration(t.duration_ms));
                let img = self.covers.borrow_mut().get(&self.lib, t.album, 64);
                ui.set_now_has_cover(img.is_some());
                if let Some(img) = img {
                    ui.set_now_cover(img);
                }
            }
            None => {
                ui.set_now_title("Rien en lecture".into());
                ui.set_now_artist(SharedString::new());
                ui.set_now_has_cover(false);
                ui.set_now_favorite(false);
            }
        }
        self.refresh_lyrics();
        self.refresh_play_state();
    }

    fn refresh_play_state(&mut self) {
        if let Some(ui) = self.ui() {
            ui.set_playing(self.playing);
        }
        self.update_position_timer();
        self.tick_position();
    }

    /// La barre de progression n'est mise à jour que pendant la lecture, fenêtre visible, et
    /// au rythme d'environ un pixel de déplacement (barre d'environ 600 px) : pas de redessin
    /// inutile. En pause, fenêtre réduite ou à l'arrêt : aucun timer.
    pub fn update_position_timer(&mut self) {
        if self.playing && !self.minimized && self.now.is_some() {
            let ms = (u64::from(self.now_duration_ms) / 600).clamp(100, 1000);
            let interval = Duration::from_millis(ms);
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
        let (Some(ui), Some(p)) = (self.ui(), self.player.as_ref()) else {
            return;
        };
        let st = p.status();
        ui.set_position(st.position_secs as f32);
        ui.set_position_text(fmt_duration((st.position_secs * 1000.0) as u32));
        self.show_lyrics_line();
    }

    // ------------------------------------------------------------------ paroles

    /// Paroles à suivre : seulement si la vue « Paroles » est à l'écran. Sinon rien n'est
    /// chargé ni gardé en mémoire, et aucun timer ne tourne.
    fn refresh_lyrics(&mut self) {
        let track = if self.view == View::Lyrics && !self.minimized {
            self.now.and_then(|id| self.lib.path(id))
        } else {
            None
        };
        if !self.lyrics.borrow_mut().set_track(track.clone()) {
            return;
        }
        self.lyrics_timer.stop();
        if let Some(ui) = self.ui() {
            ui.set_lyrics_state(0);
        }
        let Some(track) = track else { return };
        let key = onde_sync::key_for_path(&track.to_string_lossy());
        let file = self.paths.lyrics().join(format!("{key}.lrc"));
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
            ui.set_lyrics_state(match self.lyrics.borrow().state() {
                lyrics::State::Ready => 1,
                lyrics::State::Missing => 2,
                lyrics::State::Idle => 0,
            });
        }
        self.show_lyrics_line();
    }

    /// Affiche la ligne en cours si elle a changé, puis arme le timer pour la suivante
    /// (en lecture seulement). Appelé à chaque rafraîchissement de la position (donc après
    /// un saut ou une pause) et par le timer lui-même.
    fn show_lyrics_line(&self) {
        let (Some(ui), Some(p)) = (self.ui(), self.player.as_ref()) else {
            return;
        };
        let mut pane = self.lyrics.borrow_mut();
        if pane.state() != lyrics::State::Ready {
            return;
        }
        let pos_ms = (p.status().position_secs.max(0.0) * 1000.0) as u32;
        if let Some(lines) = pane.update(pos_ms) {
            let lines: Vec<SharedString> = lines.into_iter().map(SharedString::from).collect();
            ui.set_lyrics_lines(ModelRc::new(VecModel::from(lines)));
        }
        let speed = if self.settings.speed_enabled {
            self.settings.speed
        } else {
            1.0
        };
        match pane.next_delay(pos_ms, speed) {
            Some(delay) if self.playing => {
                self.lyrics_timer
                    .start(slint::TimerMode::SingleShot, delay, || {
                        with_app(|a| a.show_lyrics_line())
                    });
            }
            _ => self.lyrics_timer.stop(),
        }
    }

    pub fn cover_loaded(&mut self, l: Loaded) {
        let (album, size) = (l.album, l.size);
        if self.covers.borrow_mut().deliver(l) {
            if size == 64 {
                self.refresh_now_playing();
            } else {
                self.albums.album_changed(album);
            }
        }
    }

    /// Fenêtre réduite : on libère les images et on arrête tout rendu ; seul l'audio tourne.
    pub fn set_minimized(&mut self, minimized: bool) {
        if self.minimized == minimized {
            return;
        }
        self.minimized = minimized;
        if minimized {
            self.covers.borrow_mut().clear();
            self.albums.reset();
            if let Some(ui) = self.ui() {
                ui.set_now_cover(slint::Image::default());
                ui.set_now_has_cover(false);
            }
            crate::platform::trim_working_set();
        } else {
            self.refresh_now_playing();
        }
        self.refresh_lyrics();
        self.update_position_timer();
    }

    // ------------------------------------------------------------------ écoutes

    fn start_counting(&mut self, id: TrackId) {
        let dur = Duration::from_millis(u64::from(self.lib.track(id).map_or(0, |t| t.duration_ms)));
        let threshold = (dur / 2)
            .min(Duration::from_secs(30))
            .max(Duration::from_millis(500));
        self.counting = Some(PendingPlay {
            id,
            remaining: threshold,
            since: None,
        });
        self.resume_counting();
    }

    fn pause_counting(&mut self) {
        if let Some(c) = self.counting.as_mut()
            && let Some(since) = c.since.take()
        {
            c.remaining = c.remaining.saturating_sub(since.elapsed());
            self.count_timer.stop();
        }
    }

    fn resume_counting(&mut self) {
        if let Some(c) = self.counting.as_mut()
            && c.since.is_none()
        {
            c.since = Some(Instant::now());
            self.count_timer
                .start(slint::TimerMode::SingleShot, c.remaining, || {
                    with_app(|a| a.count_play())
                });
        }
    }

    fn count_play(&mut self) {
        let Some(c) = self.counting.take() else {
            return;
        };
        let Some(path) = self.path_str(c.id) else {
            return;
        };
        let n = self.user.plays.increment(&path, now_secs());
        if let Some(v) = self.state.plays.borrow_mut().get_mut(c.id as usize) {
            *v = n;
        }
        self.tracks.refresh_ids(&[c.id]);
        onde_appdata::persist::save(
            userdata::plays_file(&self.paths.data_dir),
            self.user.plays.to_text().into_bytes(),
        );
    }

    // ------------------------------------------------------------------ favoris

    fn save_favorites(&self) {
        let text = userdata::to_m3u8("Favoris", self.user.favorites.items(), |p| {
            self.track_info(p)
        });
        onde_appdata::persist::save(
            userdata::favorites_file(&self.paths.data_dir),
            text.into_bytes(),
        );
    }

    fn set_favorite(&mut self, ids: &[TrackId], on: bool) {
        for &id in ids {
            let Some(path) = self.path_str(id) else {
                continue;
            };
            if on {
                self.user.favorites.add(path);
            } else {
                self.user.favorites.remove(&path);
            }
            if let Some(v) = self.state.fav.borrow_mut().get_mut(id as usize) {
                *v = on;
            }
        }
        self.save_favorites();
        self.sync.kick_usb();
        if self.view == View::Favorites {
            self.refresh_view_keep_scroll();
        } else {
            self.tracks.refresh_ids(ids);
        }
        self.refresh_now_playing();
    }

    /// Cœur d'une ligne ou menu contextuel : bascule (toute la sélection si la ligne en fait
    /// partie), selon l'état de la ligne cliquée.
    pub fn toggle_favorite(&mut self, row: usize) {
        let Some(clicked) = self.tracks.id_at(row) else {
            return;
        };
        let on = !self
            .state
            .fav
            .borrow()
            .get(clicked as usize)
            .copied()
            .unwrap_or(false);
        let rows = self.action_rows(row);
        let ids = self.rows_to_ids(&rows);
        self.set_favorite(&ids, on);
        if ids.len() > 1 {
            self.set_status(format!(
                "{} {}{} des favoris",
                plural(ids.len(), "morceau", "morceaux"),
                if on { "ajouté" } else { "retiré" },
                pl_s(ids.len())
            ));
        }
    }

    pub fn toggle_now_favorite(&mut self) {
        let Some(id) = self.now else { return };
        let on = !self
            .state
            .fav
            .borrow()
            .get(id as usize)
            .copied()
            .unwrap_or(false);
        self.set_favorite(&[id], on);
    }

    // ------------------------------------------------------------------ playlists

    /// (durée en s, « Artiste - Titre ») d'un chemin connu, pour les fichiers M3U8.
    fn track_info(&self, path: &str) -> Option<(u32, String)> {
        let id = self.path_index.get(&self.lib, path)?;
        let t = self.lib.track(id)?;
        let artist = self.lib.str(t.artist);
        let title = self.lib.str(t.title);
        let label = if artist.is_empty() {
            title.to_string()
        } else {
            format!("{artist} - {title}")
        };
        Some((t.duration_ms / 1000, label))
    }

    fn save_playlist(&self, id: u64) {
        self.sync.kick_usb();
        if let Some(p) = self.user.playlists.get(id) {
            let text = userdata::to_m3u8(&p.name, &p.items, |path| self.track_info(path));
            onde_appdata::persist::save(
                userdata::playlist_file(&self.paths.data_dir, id),
                text.into_bytes(),
            );
        }
    }

    fn refresh_playlists_model(&self) {
        let items: Vec<PlaylistItem> = self
            .user
            .playlists
            .all()
            .iter()
            .map(|p| PlaylistItem {
                id: p.id as i32,
                name: p.name.as_str().into(),
                count: p.items.len() as i32,
            })
            .collect();
        self.playlists_model.set_vec(items);
    }

    pub fn open_playlist(&mut self, id: i32) {
        if id >= 0 {
            self.navigate(View::Playlist(id as u64));
        }
    }

    /// Ouvre la playlist et passe son nom en mode édition.
    fn open_and_rename(&mut self, id: u64) {
        self.navigate(View::Playlist(id));
        if let (Some(ui), Some(p)) = (self.ui(), self.user.playlists.get(id)) {
            ui.invoke_begin_rename(p.name.as_str().into());
        }
    }

    pub fn new_playlist(&mut self) {
        let id = self.user.playlists.create("Nouvelle playlist", Vec::new());
        self.save_playlist(id);
        self.refresh_playlists_model();
        self.open_and_rename(id);
    }

    pub fn add_to_playlist(&mut self, row: usize, playlist: i32) {
        let rows = self.action_rows(row);
        let ids = self.rows_to_ids(&rows);
        self.add_ids_to_playlist(&ids, playlist as u64);
    }

    fn add_ids_to_playlist(&mut self, ids: &[TrackId], playlist: u64) {
        let paths = self.ids_to_paths(ids);
        if paths.is_empty() {
            return;
        }
        let n = paths.len();
        let Some(p) = self.user.playlists.get_mut(playlist) else {
            return;
        };
        p.add(paths, None);
        let name = p.name.clone();
        self.save_playlist(playlist);
        self.refresh_playlists_model();
        if self.view == View::Playlist(playlist) {
            self.refresh_view_keep_scroll();
        }
        self.set_status(format!(
            "{} ajouté{} à « {name} »",
            plural(n, "morceau", "morceaux"),
            pl_s(n)
        ));
    }

    pub fn add_to_new_playlist(&mut self, row: usize) {
        let rows = self.action_rows(row);
        let ids = self.rows_to_ids(&rows);
        let paths = self.ids_to_paths(&ids);
        let id = self.user.playlists.create("Nouvelle playlist", paths);
        self.save_playlist(id);
        self.refresh_playlists_model();
        self.open_and_rename(id);
    }

    /// Indices dans la playlist ouverte des lignes affichées `rows`.
    fn playlist_indices(&self, rows: &[usize]) -> Vec<usize> {
        rows.iter()
            .filter_map(|&r| self.playlist_rows.get(r).copied())
            .collect()
    }

    pub fn remove_from_playlist(&mut self, row: usize) {
        let View::Playlist(id) = self.view else {
            return;
        };
        let rows = self.action_rows(row);
        self.remove_rows_from_playlist(id, &rows);
    }

    fn remove_rows_from_playlist(&mut self, id: u64, rows: &[usize]) {
        let idx = self.playlist_indices(rows);
        let Some(p) = self.user.playlists.get_mut(id) else {
            return;
        };
        p.remove_indices(&idx);
        self.save_playlist(id);
        self.refresh_playlists_model();
        self.refresh_view_keep_scroll();
        self.set_status(format!(
            "{} retiré{} de la playlist",
            plural(idx.len(), "morceau", "morceaux"),
            pl_s(idx.len())
        ));
    }

    /// Touche Suppr : retire la sélection de la playlist ouverte, ou des favoris.
    pub fn delete_selection(&mut self) {
        let rows: Vec<usize> = self.tracks.selected.borrow().iter().copied().collect();
        if rows.is_empty() {
            return;
        }
        match self.view {
            View::Playlist(id) => self.remove_rows_from_playlist(id, &rows),
            View::Favorites => {
                let ids = self.rows_to_ids(&rows);
                self.set_favorite(&ids, false);
            }
            _ => {}
        }
    }

    pub fn rename_playlist(&mut self, name: String) {
        let View::Playlist(id) = self.view else {
            return;
        };
        if self.user.playlists.rename(id, &name) {
            self.save_playlist(id);
            self.refresh_playlists_model();
            self.refresh_view_keep_scroll();
        }
    }

    pub fn delete_playlist(&mut self) {
        let View::Playlist(id) = self.view else {
            return;
        };
        if let Some(p) = self.user.playlists.delete(id) {
            onde_appdata::persist::remove(userdata::playlist_file(&self.paths.data_dir, id));
            self.refresh_playlists_model();
            self.navigate(View::Tracks);
            self.set_status(format!("Playlist « {} » supprimée", p.name));
        }
    }

    /// Crée des playlists à partir de listes de chemins (import M3U8 ou eSound).
    pub fn import_playlists(&mut self, lists: Vec<(String, Vec<String>)>, open_last: bool) {
        let mut found = 0usize;
        let mut total = 0usize;
        let mut last = None;
        for (name, paths) in lists {
            total += paths.len();
            found += paths
                .iter()
                .filter(|p| self.path_index.get(&self.lib, p).is_some())
                .count();
            let id = self.user.playlists.create(&name, paths);
            self.save_playlist(id);
            last = Some(id);
        }
        self.refresh_playlists_model();
        if open_last && let Some(id) = last {
            self.navigate(View::Playlist(id));
        }
        if total > found {
            self.set_status(format!(
                "Import : {found} morceaux sur {total} trouvés dans la bibliothèque"
            ));
        }
    }

    pub fn import_playlist_dialog(&self) {
        let _ = std::thread::Builder::new()
            .name("onde-dialog".into())
            .spawn(|| {
                let picked = rfd::FileDialog::new()
                    .set_title("Importer des playlists")
                    .add_filter("Playlist M3U / M3U8", &["m3u8", "m3u"])
                    .pick_files();
                if let Some(files) = picked {
                    let lists = read_playlist_files(&files);
                    post(move |a| a.import_playlists(lists, true));
                }
            });
    }

    pub fn export_playlist_dialog(&self) {
        let View::Playlist(id) = self.view else {
            return;
        };
        let Some(p) = self.user.playlists.get(id) else {
            return;
        };
        let text = userdata::to_m3u8(&p.name, &p.items, |path| self.track_info(path));
        let file_name = format!("{}.m3u8", sanitize_file_name(&p.name));
        let _ = std::thread::Builder::new()
            .name("onde-dialog".into())
            .spawn(move || {
                let picked = rfd::FileDialog::new()
                    .set_title("Exporter la playlist")
                    .add_filter("Playlist M3U8", &["m3u8"])
                    .set_file_name(&file_name)
                    .save_file();
                if let Some(dest) = picked {
                    let msg = match onde_appdata::persist::write_atomic(&dest, text.as_bytes()) {
                        Ok(()) => format!("Playlist exportée : {}", dest.display()),
                        Err(e) => format!("Export impossible : {e}"),
                    };
                    post(move |a| a.set_status(msg));
                }
            });
    }

    // ------------------------------------------------------------------ téléphone

    pub fn sync_refresh_ui(&mut self) {
        let Some(ui) = self.ui() else { return };
        let pairing = self.sync.pairing_open();
        if !pairing {
            self.sync.code = None;
        }
        ui.set_sync_pairing(pairing);
        ui.set_sync_code(self.sync.code.clone().unwrap_or_default().into());
        ui.set_sync_address(self.sync.address().unwrap_or_default().into());
        let mut info = self.sync_info.clone();
        if let Some(e) = &self.sync.error {
            info = e.clone();
        }
        ui.set_sync_info(info.into());
        ui.set_sync_usb(self.sync.usb_status.as_str().into());
        ui.set_sync_recovering(
            self.sync
                .recovering()
                .map(|p| p.display().to_string())
                .unwrap_or_default()
                .into(),
        );
        let devices: Vec<SharedString> = self.sync.devices().into_iter().map(Into::into).collect();
        self.sync_devices.set_vec(devices);
    }

    /// Bouton « Récupérer depuis l'iPhone » : choix du dossier (hors du thread UI), puis
    /// l'iPhone branché par câble y envoie sa musique.
    pub fn sync_recover_dialog(&self) {
        let lyrics = self.paths.lyrics();
        // Tests sans dialogue : `ONDE_RECOVER_DIR` donne le dossier choisi.
        if let Some(dir) = std::env::var_os("ONDE_RECOVER_DIR") {
            let target = onde_sync::recover::Target {
                music: PathBuf::from(dir).join("Musique de l'iPhone"),
                lyrics,
            };
            post(move |a| a.sync_begin_recovery(target));
            return;
        }
        let start = std::env::var_os("USERPROFILE")
            .map(|h| PathBuf::from(h).join("Music"))
            .filter(|p| p.is_dir());
        let _ = std::thread::Builder::new()
            .name("onde-dialog".into())
            .spawn(move || {
                let mut d = rfd::FileDialog::new()
                    .set_title("Où ranger la musique de l'iPhone ? (un dossier « Musique de l'iPhone » y sera créé)");
                if let Some(start) = start {
                    d = d.set_directory(start);
                }
                if let Some(dir) = d.pick_folder() {
                    let target = onde_sync::recover::Target {
                        music: dir.join("Musique de l'iPhone"),
                        lyrics,
                    };
                    post(move |a| a.sync_begin_recovery(target));
                }
            });
    }

    fn sync_begin_recovery(&mut self, target: onde_sync::recover::Target) {
        self.sync.begin_recovery(target);
        self.sync.usb_status =
            "Récupération : branche l'iPhone par câble et ouvre onde dessus (version à jour)."
                .into();
        self.sync_refresh_ui();
    }

    pub fn sync_cancel_recovery(&mut self) {
        self.sync.cancel_recovery();
        self.sync.usb_status = "Récupération annulée.".into();
        self.sync_refresh_ui();
    }

    /// L'iPhone a tout envoyé : le dossier rejoint la bibliothèque, avec favoris et playlists.
    pub fn sync_recovered(&mut self, r: onde_sync::recover::Recovered) {
        let mut fav_changed = false;
        for p in &r.favorites {
            fav_changed |= self.user.favorites.add(p.clone());
        }
        if fav_changed {
            self.save_favorites();
        }
        let mut created = 0;
        for (name, items) in r.playlists {
            let exists = self
                .user
                .playlists
                .all()
                .iter()
                .any(|p| p.name == name && p.items == items);
            if items.is_empty() || exists {
                continue;
            }
            let id = self.user.playlists.create(&name, items);
            self.save_playlist(id);
            created += 1;
        }
        self.refresh_playlists_model();
        self.sync.usb_status = if r.missing == 0 {
            format!(
                "Récupération terminée : {} fichiers dans « {} ». Rien n'a été modifié sur l'iPhone.",
                r.tracks,
                r.dir.display()
            )
        } else {
            format!(
                "Récupération partielle : {} fichiers reçus, {} manquants. Rebranche l'iPhone et relance la récupération pour reprendre.",
                r.tracks, r.missing
            )
        };
        self.set_status(format!(
            "{} récupérés de l'iPhone, {} recréée{}",
            plural(r.tracks, "morceau", "morceaux"),
            plural(created, "playlist", "playlists"),
            pl_s(created)
        ));
        if self.roots.contains(&r.dir) {
            self.start_scan();
        } else {
            self.add_roots(vec![r.dir]);
        }
        self.sync_refresh_ui();
    }

    pub fn sync_usb_status(&mut self, status: String) {
        self.sync.usb_status = status;
        self.sync_refresh_ui();
    }

    pub fn sync_pair(&mut self) {
        self.sync.begin_pairing();
        self.sync_refresh_ui();
    }

    pub fn sync_cancel_pair(&mut self) {
        self.sync.service.cancel_pairing();
        self.sync_refresh_ui();
    }

    pub fn sync_forget(&mut self, name: &str) {
        self.sync.forget(name);
        self.sync_refresh_ui();
    }

    /// Un téléphone se synchronise : on applique ses favoris et écoutes, puis on lui renvoie
    /// l'état du PC (favoris et playlists, en clés de fichiers).
    pub fn sync_exchange(
        &mut self,
        device: &str,
        changes: onde_sync::userdata::PhoneChanges,
    ) -> onde_sync::userdata::PcState {
        let snap = onde_sync::server::Provider::snapshot(&*self.sync.provider);
        let mut fav_changed = false;
        for (key, on) in &changes.favorites {
            if let Some(path) = snap.paths.get(key) {
                fav_changed |= if *on {
                    self.user.favorites.add(path.clone())
                } else {
                    self.user.favorites.remove(path)
                };
            }
        }
        let mut plays_changed = false;
        for (key, n, _last) in &changes.plays {
            if let Some(path) = snap.paths.get(key) {
                for _ in 0..(*n).min(10_000) {
                    self.user.plays.increment(path, now_secs());
                }
                plays_changed = true;
            }
        }
        if fav_changed {
            self.save_favorites();
        }
        if plays_changed {
            onde_appdata::persist::save(
                userdata::plays_file(&self.paths.data_dir),
                self.user.plays.to_text().into_bytes(),
            );
        }
        if fav_changed || plays_changed {
            self.rebuild_track_state();
            self.refresh_view_keep_scroll();
            self.refresh_now_playing();
        }
        // Clés telles que la liste les annonce (un fichier récupéré de l'iPhone garde celle du
        // téléphone) : chemin → clé, d'après la liste envoyée.
        let key_of: std::collections::HashMap<&str, &str> = snap
            .paths
            .iter()
            .map(|(k, p)| (p.as_str(), k.as_str()))
            .collect();
        let to_keys = |paths: &[String]| -> Vec<String> {
            paths
                .iter()
                .filter_map(|p| self.path_index.get(&self.lib, p))
                .filter_map(|id| self.lib.path(id))
                .filter_map(|p| {
                    key_of
                        .get(p.to_string_lossy().as_ref())
                        .map(|k| k.to_string())
                })
                .collect()
        };
        let state = onde_sync::userdata::PcState {
            favorites: to_keys(self.user.favorites.items()),
            playlists: self
                .user
                .playlists
                .all()
                .iter()
                .map(|p| (p.id, p.name.clone(), to_keys(&p.items)))
                .collect(),
        };
        if device == crate::sync_host::USB_DEVICE {
            self.sync.usb_status = "Câble USB : iPhone synchronisé (la connexion reste ouverte tant qu'il est branché).".into();
        }
        self.sync_info = format!("Dernière synchronisation : {device}");
        self.set_status(format!("Synchronisé avec {device}"));
        self.sync_refresh_ui();
        state
    }

    // ------------------------------------------------------------------ glisser-déposer

    pub fn drag_begin(&mut self) {
        self.press_defer = None;
        let n = self.tracks.selected.borrow().len();
        if let Some(ui) = self.ui() {
            ui.set_drag_label(plural(n, "morceau", "morceaux").into());
        }
    }

    pub fn drag_drop(&mut self) {
        let Some(ui) = self.ui() else { return };
        let rows: Vec<usize> = self.tracks.selected.borrow().iter().copied().collect();
        if rows.is_empty() {
            return;
        }
        // 1. Sur une playlist de la barre latérale : ajout.
        let target = ui.get_drop_playlist();
        if target >= 0 {
            if let Some(p) = self.user.playlists.all().get(target as usize) {
                let id = p.id;
                let ids = self.rows_to_ids(&rows);
                self.add_ids_to_playlist(&ids, id);
            }
            return;
        }
        // 2. Dans la playlist ouverte : déplacement.
        let drop_row = ui.get_drop_row();
        let View::Playlist(id) = self.view else {
            return;
        };
        if drop_row < 0 {
            return;
        }
        let idx = self.playlist_indices(&rows);
        let to = self
            .playlist_rows
            .get(drop_row as usize)
            .copied()
            .unwrap_or_else(|| self.user.playlists.get(id).map_or(0, |p| p.items.len()));
        let Some(p) = self.user.playlists.get_mut(id) else {
            return;
        };
        let new_pos = p.move_indices(&idx, to);
        self.save_playlist(id);
        self.refresh_view_keep_scroll();
        // La sélection suit les morceaux déplacés.
        let sel: BTreeSet<usize> = new_pos
            .iter()
            .filter_map(|i| self.playlist_rows.iter().position(|r| r == i))
            .collect();
        self.tracks.set_selection(sel);
    }
}

/// Lit des fichiers M3U/M3U8 (hors du thread UI) : (nom, chemins).
pub fn read_playlist_files(files: &[PathBuf]) -> Vec<(String, Vec<String>)> {
    files
        .iter()
        .filter_map(|f| {
            let bytes = std::fs::read(f).ok()?;
            let text = String::from_utf8_lossy(&bytes);
            let m = onde_core::m3u::parse(&text, f.parent());
            let name = m.name.unwrap_or_else(|| {
                f.file_stem().map_or("Playlist importée".into(), |s| {
                    s.to_string_lossy().into_owned()
                })
            });
            Some((name, m.paths))
        })
        .collect()
}

/// Nom de fichier sûr (Windows interdit `\ / : * ? " < > |`).
fn sanitize_file_name(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if "\\/:*?\"<>|".contains(c) || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let s = s.trim().trim_end_matches('.').to_string();
    if s.is_empty() { "playlist".into() } else { s }
}

fn sort_column(s: TrackSort) -> i32 {
    match s {
        TrackSort::Title => 0,
        TrackSort::Artist => 1,
        TrackSort::Album => 2,
        TrackSort::Duration => 3,
        TrackSort::Added => -1,
    }
}

fn seed() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(42, |d| d.as_nanos() as u64)
}
