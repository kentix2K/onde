//! État de l'application (thread UI uniquement) et réactions aux actions de l'utilisateur.
//!
//! Synchronisation file ↔ moteur : la file `onde-core` décide de l'ordre ; le moteur ne reçoit
//! que le morceau courant et le suivant. Quand un morceau démarre (événement du moteur), on
//! prépare aussitôt le suivant (`SetUpcoming`) : la lecture reste gapless, et toute
//! modification de la file (lire ensuite, aléatoire, répétition) s'applique sans coupure.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use onde_audio::{Command, Event, Player};
use onde_core::{PlayQueue, Repeat};
use onde_library::{AlbumId, Library, TrackId, TrackSort};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use crate::covers_ui::{CoverUi, Loaded};
use crate::generated::AppWindow;
use crate::models::{AlbumGridModel, ArtistsModel, QueueModel, TracksModel, fmt_duration};
use crate::paths::{AppPaths, merge_roots};
use crate::settings::Settings;
use crate::workers::{LibEvent, SearchMsg, spawn_scan};

/// Vues (mêmes numéros que `Views` dans `app.slint`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Tracks,
    Albums,
    Artists,
    Playlists,
    Queue,
    Album(AlbumId),
    Artist(u32),
    Search,
    Equalizer,
}

impl View {
    fn slint_index(self) -> i32 {
        match self {
            View::Tracks => 0,
            View::Albums => 1,
            View::Artists => 2,
            View::Playlists => 3,
            View::Queue => 4,
            View::Album(_) | View::Artist(_) | View::Search => 5,
            View::Equalizer => 8,
        }
    }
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
        let tracks = Rc::new(TracksModel::new(lib.clone()));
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
    }

    fn save_settings(&self) {
        crate::persist::save(self.paths.settings(), self.settings.to_text().into_bytes());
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

    // ------------------------------------------------------------------ bibliothèque

    /// Nouvel index (démarrage ou fin de scan) : on rafraîchit tout ce qui en dépend.
    pub fn set_library(&mut self, lib: Arc<Library>) {
        // La file garde ses morceaux : on retrouve leurs nouveaux numéros par le chemin.
        let old = self.lib.clone();
        let mut by_path = std::collections::HashMap::new();
        for id in 0..lib.track_count() as TrackId {
            if let Some(p) = lib.path(id) {
                by_path.insert(p, id);
            }
        }
        let remap = |id: &TrackId| old.path(*id).and_then(|p| by_path.get(&p).copied());
        self.queue.remap(remap);
        self.engine = self.engine.iter().filter_map(remap).collect();
        self.now = self.now.and_then(|id| remap(&id));
        self.lib = lib.clone();
        let _ = self.search_tx.send(SearchMsg::SetLibrary(lib.clone()));
        self.covers.borrow_mut().clear();
        self.artists.set(&lib);
        self.refresh_view();
        self.refresh_queue();
        self.refresh_now_playing();
        if let Some(ui) = self.ui() {
            ui.set_empty_library(lib.track_count() == 0);
        }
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
            LibEvent::Scanned(lib, summary) => {
                self.scanning = false;
                self.set_library(lib);
                self.set_status(summary);
                if self.rescan_requested {
                    self.rescan_requested = false;
                    self.start_scan();
                }
            }
            LibEvent::CoversReady => {
                self.covers.borrow_mut().forget_missing();
                self.albums.reset();
                self.refresh_now_playing();
            }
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

    fn set_status(&self, s: String) {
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
        self.view = v;
        self.refresh_view();
    }

    fn track_view_ids(&self) -> Vec<TrackId> {
        let mut ids = self.lib.sorted(self.sort).to_vec();
        if self.sort_desc {
            ids.reverse();
        }
        ids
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
            View::Playlists => ("Playlists".into(), SharedString::new()),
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
            View::Equalizer => ("Égaliseur".into(), "10 bandes, de 31 Hz à 16 kHz".into()),
        };
        ui.set_view(self.view.slint_index());
        ui.set_view_title(title);
        if self.view != View::Search {
            ui.set_view_subtitle(subtitle);
        }
        ui.set_sort_column(if self.view == View::Tracks {
            sort_column(self.sort)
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
        let s = match column {
            0 => TrackSort::Title,
            1 => TrackSort::Artist,
            2 => TrackSort::Album,
            _ => TrackSort::Duration,
        };
        if s == self.sort {
            self.sort_desc = !self.sort_desc;
        } else {
            self.sort = s;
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

    // ------------------------------------------------------------------ lecture

    /// Double-clic : on lit la liste affichée à partir de la ligne cliquée.
    pub fn play_row(&mut self, row: usize) {
        let ids = self.tracks.ids.borrow().clone();
        if row < ids.len() {
            self.queue.set(ids, row);
            self.start_current();
        }
    }

    pub fn play_next_row(&mut self, row: usize) {
        if let Some(id) = self.tracks.id_at(row) {
            let was_empty = self.queue.is_empty();
            self.queue.play_next(id);
            if was_empty {
                self.start_current()
            } else {
                self.sync_upcoming()
            }
            self.refresh_queue();
        }
    }

    pub fn enqueue_row(&mut self, row: usize) {
        if let Some(id) = self.tracks.id_at(row) {
            let was_empty = self.queue.is_empty();
            self.queue.enqueue(id);
            if was_empty {
                self.start_current()
            } else {
                self.sync_upcoming()
            }
            self.refresh_queue();
        }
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
                }
            }
            Event::EndOfQueue => {
                self.playing = false;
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
        self.sync_upcoming();
        self.refresh_queue();
        if let Some(ui) = self.ui() {
            ui.set_shuffle(on);
        }
    }

    pub fn cycle_repeat(&mut self) {
        let r = self.queue.repeat().cycle();
        self.queue.set_repeat(r);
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
            Some((_, t)) => {
                ui.set_now_title(self.lib.str(t.title).into());
                let artist = self.lib.str(t.artist);
                ui.set_now_artist(if artist.is_empty() {
                    "Artiste inconnu".into()
                } else {
                    artist.into()
                });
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
            }
        }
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
        self.update_position_timer();
    }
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
