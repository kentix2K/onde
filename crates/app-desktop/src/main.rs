//! `onde` : application de bureau. Seul crate qui connaît l'UI ; la logique vit dans
//! `onde-core`, `onde-audio` et `onde-library`.

// Pas de console noire au lancement en version release (Windows).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod bench;
mod covers_ui;
mod models;
mod paths;
mod platform;
mod settings;
mod sync_host;
mod theme_watch;
mod workers;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use slint::winit_030::{EventResult, WinitWindowAccessor, winit::event::WindowEvent};
use slint::{ComponentHandle, Model};

use app::{App, View, post, with_app};

/// Code Rust généré à partir de `ui/app.slint`. Il contient des `unwrap()` internes
/// (invariants garantis par le compilateur Slint) : on les autorise uniquement ici.
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod generated {
    slint::include_modules!();
}
use generated::AppWindow;

fn main() -> Result<(), slint::PlatformError> {
    onde_appdata::persist::set_thread_init(platform::lower_current_thread_priority);
    let bench = Rc::new(RefCell::new(bench::BenchState {
        cfg: bench::BenchConfig::from_env(),
        ready_sent: false,
        rec: bench::Recorder::default(),
        scroll_to: None,
    }));
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("software".into())
        .with_winit_custom_application_handler(bench::FrameHook(bench.clone()))
        .select()?;

    // L'index se charge en ~1 ms (snapshot rkyv) : on l'a avant la première frame.
    let paths = paths::AppPaths::resolve();
    let roots = paths.load_roots();
    let lib = Arc::new(onde_library::store::load(&paths.library()).unwrap_or_default());

    let ui = AppWindow::new()?;
    // Thème : celui de Windows (mode clair / sombre, accent), puis suivi en direct.
    apply_theme(&ui, theme_watch::read());
    {
        let weak = ui.as_weak();
        theme_watch::spawn_watcher(move |t| {
            let weak = weak.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = weak.upgrade() {
                    apply_theme(&ui, t);
                }
            });
        });
    }
    bench::attach(ui.window());
    // Mesures : taille de fenêtre imposée (`ONDE_WINDOW_SIZE=1920x1040`).
    if let Some((w, h)) = std::env::var("ONDE_WINDOW_SIZE")
        .ok()
        .and_then(|v| {
            v.split_once('x')
                .map(|(w, h)| (w.parse::<f32>().ok(), h.parse::<f32>().ok()))
        })
        .and_then(|(w, h)| Some((w?, h?)))
    {
        ui.window().set_size(slint::LogicalSize::new(w, h));
    }

    // Moteur audio (s'il n'y a pas de sortie audio, l'appli reste utilisable).
    let player = onde_audio::Player::new().ok();
    if let Some(p) = &player {
        let events = p.events().clone();
        let _ = std::thread::Builder::new()
            .name("onde-events".into())
            .spawn(move || {
                while let Ok(ev) = events.recv() {
                    post(move |app| app.on_player_event(ev));
                }
            });
    }

    let cover_tx =
        covers_ui::spawn_loader(paths.covers(), |l| post(move |app| app.cover_loaded(l)));
    let covers = Rc::new(RefCell::new(covers_ui::CoverUi::new(cover_tx)));
    let search_tx = workers::spawn_search(lib.clone(), |generation, ids| {
        post(move |app| app.search_done(generation, ids))
    });

    let app = Rc::new(RefCell::new(App::new(
        &ui,
        lib.clone(),
        paths,
        roots,
        player,
        covers,
        search_tx,
    )));
    app::APP.with(|a| *a.borrow_mut() = Some(app.clone()));
    with_app(|a| {
        a.set_library(lib);
        a.apply_settings();
        a.start_scan();
    });

    wire_callbacks(&ui);
    wire_window_events(&ui);

    // Mode mesure : défilement automatique de la liste des morceaux.
    if let Ok(mut b) = bench.try_borrow_mut()
        && b.cfg.scroll.is_some()
    {
        let weak = ui.as_weak();
        b.scroll_to = Some(Box::new(move |t: Duration| {
            if let Some(ui) = weak.upgrade() {
                let rows = ui.get_tracks().row_count() as f32;
                let content = rows * 44.0; // hauteur d'une ligne (`Theme.row-height`)
                let view = ui.window().size().height as f32 / ui.window().scale_factor() - 200.0;
                let max = (content - view).max(1.0);
                let d = (t.as_secs_f32() * 24_000.0) % (2.0 * max);
                let y = if d <= max { d } else { 2.0 * max - d };
                ui.set_tracks_scroll(-y);
            }
        }));
    }

    let r = ui.run();
    // Fermeture propre : le moteur audio s'arrête avec l'appli, et les dernières écritures
    // (réglages, playlists, écoutes) sont terminées avant de quitter.
    app::APP.with(|a| *a.borrow_mut() = None);
    drop(app);
    onde_appdata::persist::flush();
    r
}

fn wire_callbacks(ui: &AppWindow) {
    ui.on_navigate(|v| {
        with_app(|a| {
            a.navigate(match v {
                1 => View::Albums,
                2 => View::Artists,
                4 => View::Queue,
                6 => View::Favorites,
                7 => View::Recent,
                8 => View::Equalizer,
                9 => View::Sync,
                10 => View::Lyrics,
                _ => View::Tracks,
            })
        })
    });
    ui.on_play_track(|row| with_app(|a| a.play_row(row.max(0) as usize)));
    ui.on_play_next(|row| with_app(|a| a.play_next_row(row.max(0) as usize)));
    ui.on_enqueue(|row| with_app(|a| a.enqueue_row(row.max(0) as usize)));
    ui.on_sort_by(|c| with_app(|a| a.sort_by(c)));
    ui.on_search_changed(|t| with_app(|a| a.search_changed(t.to_string())));
    ui.on_search_accepted(|| with_app(|a| a.play_row(0)));
    ui.on_open_album(|id| with_app(|a| a.navigate(View::Album(id.max(0) as u32))));
    ui.on_open_artist(|id| with_app(|a| a.navigate(View::Artist(id.max(0) as u32))));
    ui.on_toggle_play(|| with_app(|a| a.toggle_play()));
    ui.on_next(|| with_app(|a| a.next()));
    ui.on_previous(|| with_app(|a| a.previous()));
    ui.on_seek(|v| with_app(|a| a.seek(v)));
    ui.on_volume_changed(|v| with_app(|a| a.set_volume(v)));
    ui.on_toggle_shuffle(|| with_app(|a| a.toggle_shuffle()));
    ui.on_cycle_repeat(|| with_app(|a| a.cycle_repeat()));
    ui.on_queue_play(|i| with_app(|a| a.queue_play(i.max(0) as usize)));
    ui.on_queue_remove(|i| with_app(|a| a.queue_remove(i.max(0) as usize)));
    ui.on_queue_move(|from, to| with_app(|a| a.queue_move(from.max(0) as usize, to)));
    ui.on_layout_changed(|| with_app(|a| a.layout_changed()));
    ui.on_volume_commit(|| with_app(|a| a.volume_commit()));
    ui.on_eq_toggle(|| with_app(|a| a.eq_toggle()));
    ui.on_eq_select_preset(|i| with_app(|a| a.eq_select_preset(i.max(0) as usize)));
    ui.on_eq_band(|i, v| with_app(|a| a.eq_band(i.max(0) as usize, v)));
    ui.on_eq_commit(|| with_app(|a| a.eq_commit()));
    ui.on_speed_toggle(|| with_app(|a| a.speed_toggle()));
    ui.on_speed_set(|v| with_app(|a| a.speed_set(v)));
    ui.on_row_pressed(|r, c, s| with_app(|a| a.row_pressed(r.max(0) as usize, c, s)));
    ui.on_row_released(|r, c, s| with_app(|a| a.row_released(r.max(0) as usize, c, s)));
    ui.on_drag_begin(|| with_app(|a| a.drag_begin()));
    ui.on_drag_drop(|| with_app(|a| a.drag_drop()));
    ui.on_select_all(|| with_app(|a| a.select_all()));
    ui.on_clear_selection(|| with_app(|a| a.clear_selection()));
    ui.on_delete_selection(|| with_app(|a| a.delete_selection()));
    ui.on_toggle_favorite(|r| with_app(|a| a.toggle_favorite(r.max(0) as usize)));
    ui.on_toggle_now_favorite(|| with_app(|a| a.toggle_now_favorite()));
    ui.on_add_to_playlist(|r, p| with_app(|a| a.add_to_playlist(r.max(0) as usize, p)));
    ui.on_add_to_new_playlist(|r| with_app(|a| a.add_to_new_playlist(r.max(0) as usize)));
    ui.on_remove_from_playlist(|r| with_app(|a| a.remove_from_playlist(r.max(0) as usize)));
    ui.on_open_playlist(|id| with_app(|a| a.open_playlist(id)));
    ui.on_new_playlist(|| with_app(|a| a.new_playlist()));
    ui.on_import_playlist(|| with_app(|a| a.import_playlist_dialog()));
    ui.on_export_playlist(|| with_app(|a| a.export_playlist_dialog()));
    ui.on_rename_playlist(|t| with_app(|a| a.rename_playlist(t.to_string())));
    ui.on_delete_playlist(|| with_app(|a| a.delete_playlist()));
    ui.on_play_all(|| with_app(|a| a.play_all()));
    ui.on_sync_pair(|| with_app(|a| a.sync_pair()));
    ui.on_sync_cancel_pair(|| with_app(|a| a.sync_cancel_pair()));
    ui.on_sync_forget(|n| with_app(|a| a.sync_forget(&n)));
    ui.on_sync_recover(|| with_app(|a| a.sync_recover_dialog()));
    ui.on_sync_cancel_recover(|| with_app(|a| a.sync_cancel_recovery()));
    ui.on_add_folder(|| {
        // Le dialogue système tourne sur son propre thread : l'UI ne bloque pas.
        let _ = std::thread::Builder::new()
            .name("onde-dialog".into())
            .spawn(|| {
                let picked = rfd::FileDialog::new()
                    .set_title("Ajouter des dossiers de musique")
                    .pick_folders();
                if let Some(folders) = picked {
                    post(move |a| a.add_roots(folders));
                }
            });
    });
}

/// Événements de fenêtre bruts (winit) : glisser-déposer depuis l'Explorateur, fenêtre réduite.
/// Pose le thème de Windows sur l'interface (`Theme` de `ui/theme.slint`) : mode clair /
/// sombre, et les sept nuances de l'accent si on a pu les lire.
fn apply_theme(ui: &AppWindow, t: theme_watch::WinTheme) {
    let theme = ui.global::<generated::Theme>();
    theme.set_dark(t.dark);
    if let Some(a) = t.accent {
        let c = |i: usize| slint::Color::from_rgb_u8(a[i][0], a[i][1], a[i][2]);
        theme.set_accent_light3(c(0));
        theme.set_accent_light2(c(1));
        theme.set_accent_light1(c(2));
        theme.set_accent_base(c(3));
        theme.set_accent_dark1(c(4));
        theme.set_accent_dark2(c(5));
        theme.set_accent_dark3(c(6));
    }
}

fn wire_window_events(ui: &AppWindow) {
    let weak = ui.as_weak();
    let flush_timer = Rc::new(slint::Timer::default());
    ui.window().on_winit_window_event(move |_w, ev| {
        match ev {
            WindowEvent::HoveredFile(_) => {
                if let Some(ui) = weak.upgrade() {
                    ui.set_drop_hover(true);
                }
            }
            WindowEvent::HoveredFileCancelled => {
                if let Some(ui) = weak.upgrade() {
                    ui.set_drop_hover(false);
                }
            }
            WindowEvent::DroppedFile(path) => {
                // winit envoie un événement par fichier : on les regroupe (100 ms) avant de scanner.
                let p: PathBuf = path.clone();
                with_app(|a| a.pending_drops.push(p));
                if let Some(ui) = weak.upgrade() {
                    ui.set_drop_hover(false);
                }
                flush_timer.start(
                    slint::TimerMode::SingleShot,
                    Duration::from_millis(100),
                    || {
                        with_app(|a| {
                            let dropped = std::mem::take(&mut a.pending_drops);
                            // Fichiers .m3u / .m3u8 : import de playlists (lus hors du thread UI).
                            let (lists, others): (Vec<PathBuf>, Vec<PathBuf>) = dropped
                                .into_iter()
                                .partition(|p| paths::is_playlist_file(p));
                            if !lists.is_empty() {
                                let _ = std::thread::Builder::new()
                                    .name("onde-import".into())
                                    .spawn(move || {
                                        let read = app::read_playlist_files(&lists);
                                        post(move |a| a.import_playlists(read, true));
                                    });
                            }
                            let added: Vec<PathBuf> = others
                                .into_iter()
                                .filter(|p| p.is_dir() || paths::is_audio_file(p))
                                .collect();
                            a.add_roots(added);
                        })
                    },
                );
            }
            WindowEvent::Occluded(hidden) => {
                let hidden = *hidden;
                with_app(|a| a.set_minimized(hidden));
            }
            WindowEvent::Resized(size) => {
                let zero = size.width == 0 || size.height == 0;
                with_app(|a| a.set_minimized(zero));
            }
            _ => {}
        }
        EventResult::Propagate
    });
}
