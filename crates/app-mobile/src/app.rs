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

use onde_appdata::pathindex::PathIndex;
use onde_appdata::userdata::{self, UserData};
use onde_core::{PlayQueue, Repeat};
use onde_library::{AlbumId, Library, TrackId, TrackSort};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::covers_ui::{CoverUi, Loaded};
use crate::generated::{MobileWindow, PlaylistItem};
use crate::models::{AlbumGridModel, TracksModel, fmt_duration, or_unknown};
use crate::paths::MobilePaths;
use crate::playback::{NowPlaying, Playback, PlaybackEvent, Remote};
use crate::workers::{LibEvent, SearchMsg, spawn_scan};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Tracks,
    Albums,
    Playlists,
    Favorites,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Detail {
    Album(AlbumId),
    Playlist(u64),
}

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
    query: String,
    tracks: Rc<TracksModel>,
    albums: Rc<AlbumGridModel>,
    playlists_model: Rc<VecModel<PlaylistItem>>,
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
    scanning: bool,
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

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n > 1 { many } else { one })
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
        let tracks = Rc::new(TracksModel::new(lib.clone(), fav.clone()));
        let albums = Rc::new(AlbumGridModel::new(lib.clone(), covers.clone()));
        let playlists_model = Rc::new(VecModel::default());
        ui.set_tracks(ModelRc::from(tracks.clone()));
        ui.set_album_rows(ModelRc::from(albums.clone()));
        ui.set_playlists(ModelRc::from(playlists_model.clone()));
        let user = UserData::load(&paths.data_dir);
        let playback = Playback::new(on_playback_event, on_remote);
        App {
            ui: ui.as_weak(),
            lib,
            paths,
            playback,
            queue: PlayQueue::new().with_seed(seed()),
            now: None,
            playing: false,
            tab: Tab::Tracks,
            detail: None,
            query: String::new(),
            tracks,
            albums,
            playlists_model,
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
            scanning: false,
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
        self.refresh_playlists_model();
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
            self.paths.library(),
            self.paths.covers(),
            |ev| post(move |a| a.lib_event(ev)),
        );
    }

    fn lib_event(&mut self, ev: LibEvent) {
        match ev {
            LibEvent::Scanned(lib, summary, external) => {
                self.scanning = false;
                self.aliases = external.aliases.into_iter().collect();
                self.set_library(lib);
                self.set_status(summary);
                // Playlists eSound : importées une seule fois (repère dans le dossier de données).
                let flag = self.paths.data_dir.join("esound_playlists_imported");
                if !external.playlists.is_empty() && !flag.exists() {
                    for (name, paths) in external.playlists {
                        let id = self.user.playlists.create(&name, paths);
                        self.save_playlist(id);
                    }
                    onde_appdata::persist::save(flag, b"1\n".to_vec());
                    self.refresh_playlists_model();
                }
            }
            LibEvent::CoversReady => {
                self.covers.borrow_mut().forget_missing();
                self.albums.reset();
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

    // ------------------------------------------------------------------ navigation

    pub fn select_tab(&mut self, tab: i32) {
        self.tab = match tab {
            1 => Tab::Albums,
            2 => Tab::Playlists,
            3 => Tab::Favorites,
            _ => Tab::Tracks,
        };
        self.detail = None;
        self.refresh_list();
    }

    pub fn back(&mut self) {
        self.detail = None;
        self.refresh_list();
    }

    pub fn open_album(&mut self, id: i32) {
        self.detail = Some(Detail::Album(id.max(0) as u32));
        self.refresh_list();
    }

    pub fn open_playlist(&mut self, id: i32) {
        self.detail = Some(Detail::Playlist(id.max(0) as u64));
        self.refresh_list();
    }

    pub fn layout_changed(&self) {
        if let Some(ui) = self.ui() {
            let w = ui.get_content_width();
            // Au moins 2 albums par ligne ; 3 sur un écran large (iPad, paysage).
            let per_row = if w > 600.0 { 3 } else { 2 };
            if self.albums.per_row.replace(per_row) != per_row {
                self.albums.reset();
            }
        }
    }

    /// Recalcule la liste affichée (onglet, détail, recherche).
    fn refresh_list(&mut self) {
        let Some(ui) = self.ui() else { return };
        let lib = self.lib.clone();
        let (title, subtitle, ids): (SharedString, String, Option<Vec<TrackId>>) =
            match (self.detail, self.tab) {
                (Some(Detail::Album(a)), _) => {
                    let rec = lib.album(a);
                    let ids = lib.album_tracks(a).to_vec();
                    let sub = format!(
                        "{} · {}",
                        or_unknown(rec.map_or("", |r| lib.str(r.artist)), "Artiste inconnu"),
                        plural(ids.len(), "morceau", "morceaux")
                    );
                    (
                        or_unknown(rec.map_or("", |r| lib.str(r.title)), "Titres divers"),
                        sub,
                        Some(ids),
                    )
                }
                (Some(Detail::Playlist(id)), _) => match self.user.playlists.get(id) {
                    Some(p) => {
                        let ids: Vec<TrackId> = p
                            .items
                            .iter()
                            .filter_map(|path| self.path_index.get(&lib, path))
                            .collect();
                        let sub = plural(ids.len(), "morceau", "morceaux");
                        (p.name.as_str().into(), sub, Some(ids))
                    }
                    None => ("Playlist".into(), String::new(), Some(Vec::new())),
                },
                (None, Tab::Tracks) => {
                    if self.query.trim().is_empty() {
                        (
                            "Morceaux".into(),
                            plural(lib.track_count(), "morceau", "morceaux"),
                            Some(lib.sorted(TrackSort::Artist).to_vec()),
                        )
                    } else {
                        // Résultats livrés par le thread de recherche.
                        ("Morceaux".into(), String::new(), None)
                    }
                }
                (None, Tab::Albums) => {
                    self.albums.set(&lib, lib.albums_by_title().to_vec());
                    (
                        "Albums".into(),
                        plural(lib.album_count(), "album", "albums"),
                        None,
                    )
                }
                (None, Tab::Playlists) => (
                    "Playlists".into(),
                    plural(self.user.playlists.all().len(), "playlist", "playlists"),
                    None,
                ),
                (None, Tab::Favorites) => {
                    let ids: Vec<TrackId> = self
                        .user
                        .favorites
                        .items()
                        .iter()
                        .rev()
                        .filter_map(|p| self.path_index.get(&lib, p))
                        .collect();
                    let sub = plural(ids.len(), "morceau", "morceaux");
                    ("Favoris".into(), sub, Some(ids))
                }
            };
        if let Some(ids) = ids {
            self.tracks.set(&lib, ids);
            self.tracks.set_playing(self.now);
        }
        ui.set_tab(match self.tab {
            Tab::Tracks => 0,
            Tab::Albums => 1,
            Tab::Playlists => 2,
            Tab::Favorites => 3,
        });
        ui.set_detail(self.detail.is_some());
        ui.set_list_title(title);
        ui.set_list_subtitle(subtitle.into());
        ui.set_tracks_scroll(0.0);
    }

    pub fn search_changed(&mut self, text: String) {
        self.query = text.clone();
        self.search_generation += 1;
        if text.trim().is_empty() {
            self.refresh_list();
            return;
        }
        let _ = self.search_tx.send(SearchMsg::Query {
            generation: self.search_generation,
            text,
        });
    }

    pub fn search_done(&mut self, generation: u64, ids: Vec<TrackId>) {
        if generation != self.search_generation || self.tab != Tab::Tracks || self.detail.is_some()
        {
            return;
        }
        if let Some(ui) = self.ui() {
            ui.set_list_subtitle(slint::format!("{} résultats", ids.len()));
        }
        self.tracks.set(&self.lib, ids);
        self.tracks.set_playing(self.now);
    }

    // ------------------------------------------------------------------ lecture

    pub fn play_row(&mut self, row: usize) {
        let ids = self.tracks.ids.borrow().clone();
        if row < ids.len() {
            self.queue.set(ids, row);
            self.start_current();
        }
    }

    pub fn play_all(&mut self) {
        let ids = self.tracks.ids.borrow().clone();
        if ids.is_empty() {
            return;
        }
        let start = if self.queue.shuffle() {
            (seed() as usize) % ids.len()
        } else {
            0
        };
        self.queue.set(ids, start);
        self.start_current();
    }

    fn start_current(&mut self) {
        let Some(&cur) = self.queue.current() else {
            return;
        };
        let Some(path) = self.lib.path(cur) else {
            return;
        };
        let next = self.queue.peek_next().and_then(|&n| self.lib.path(n));
        if let Some(p) = self.playback.as_mut() {
            p.load(&path, next.as_deref());
        }
        self.now = Some(cur);
        self.playing = true;
        self.refresh_now_playing();
    }

    /// Le morceau suivant confié au lecteur (après aléatoire / répétition / enchaînement).
    fn sync_next(&mut self) {
        let next = self.queue.peek_next().and_then(|&n| self.lib.path(n));
        if let Some(p) = self.playback.as_mut() {
            p.set_next(next.as_deref());
        }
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
                self.sync_next();
                self.refresh_now_playing();
            }
            PlaybackEvent::Ended => {
                self.playing = false;
                self.refresh_play_state();
            }
            PlaybackEvent::Foreground(fg) => {
                self.foreground = fg;
                if fg {
                    self.resync_playing();
                    self.refresh_now_playing();
                } else {
                    // Arrière-plan : on libère les images, aucun timer ne reste actif.
                    self.covers.borrow_mut().clear();
                    self.update_position_timer();
                }
            }
            PlaybackEvent::Interrupted => self.resync_playing(),
        }
    }

    /// L'état réel du lecteur (le système peut l'avoir mis en pause : appel, casque débranché).
    fn resync_playing(&mut self) {
        if let Some(real) = self.playback.as_ref().and_then(|p| p.is_playing())
            && real != self.playing
            && self.now.is_some()
        {
            self.playing = real;
            self.refresh_play_state();
        }
    }

    fn remote(&mut self, r: Remote) {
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
            self.play_all();
            return;
        }
        self.playing = !self.playing;
        if let Some(p) = self.playback.as_mut() {
            if self.playing {
                p.play();
            } else {
                p.pause();
            }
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

    pub fn toggle_shuffle(&mut self) {
        let on = !self.queue.shuffle();
        self.queue.set_shuffle(on);
        self.sync_next();
        if let Some(ui) = self.ui() {
            ui.set_shuffle(on);
        }
    }

    pub fn cycle_repeat(&mut self) {
        let r = self.queue.repeat().cycle();
        self.queue.set_repeat(r);
        self.sync_next();
        if let Some(ui) = self.ui() {
            ui.set_repeat(match r {
                Repeat::Off => 0,
                Repeat::All => 1,
                Repeat::One => 2,
            });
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
        let text = userdata::to_m3u8("Favoris", self.user.favorites.items(), |_| None);
        onde_appdata::persist::save(
            userdata::favorites_file(&self.paths.data_dir),
            text.into_bytes(),
        );
        self.tracks.refresh_ids(&[id]);
        if self.tab == Tab::Favorites && self.detail.is_none() {
            self.refresh_list();
        }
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
        match self.now.and_then(|id| self.lib.track(id).map(|t| (id, *t))) {
            Some((id, t)) => {
                ui.set_has_now(true);
                ui.set_now_title(self.lib.str(t.title).into());
                ui.set_now_artist(or_unknown(self.lib.str(t.artist), "Artiste inconnu"));
                ui.set_now_favorite(self.fav.borrow().get(id as usize).copied().unwrap_or(false));
                ui.set_duration(t.duration_ms as f32 / 1000.0);
                ui.set_duration_text(fmt_duration(t.duration_ms));
                if self.foreground {
                    let small = self.covers.borrow_mut().get(&self.lib, t.album, 64);
                    ui.set_now_has_cover(small.is_some());
                    if let Some(img) = small {
                        ui.set_now_cover(img);
                    }
                    let large = if self.player_open {
                        self.covers.borrow_mut().get(&self.lib, t.album, 256)
                    } else {
                        None
                    };
                    ui.set_now_has_cover_large(large.is_some());
                    if let Some(img) = large {
                        ui.set_now_cover_large(img);
                    }
                }
            }
            None => {
                ui.set_has_now(false);
            }
        }
        self.refresh_play_state();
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

    /// Écran verrouillé (mis à jour seulement aux changements : le système extrapole).
    fn publish_now_playing(&self, elapsed: f64) {
        let Some(p) = self.playback.as_ref() else {
            return;
        };
        let info = self.now.and_then(|id| self.lib.track(id)).map(|t| {
            let album = self
                .lib
                .album(t.album)
                .map_or("", |a| self.lib.str(a.title));
            NowPlaying {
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
        let pos = p.position();
        ui.set_position(pos as f32);
        ui.set_position_text(fmt_duration((pos * 1000.0) as u32));
    }

    pub fn player_opened(&mut self, open: bool) {
        self.player_open = open;
        self.refresh_now_playing();
    }

    pub fn cover_loaded(&mut self, l: Loaded) {
        let (album, size) = (l.album, l.size);
        if self.covers.borrow_mut().deliver(l) {
            if self
                .now
                .and_then(|id| self.lib.track(id))
                .is_some_and(|t| t.album == album)
            {
                self.refresh_now_playing();
            }
            if size == 256 {
                self.albums.album_changed(album);
            }
        }
    }

    #[allow(dead_code)]
    pub fn data_dir(&self) -> PathBuf {
        self.paths.data_dir.clone()
    }
}
