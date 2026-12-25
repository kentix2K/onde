//! `onde` pour téléphone. Sur iPhone : rendu Skia (Metal) et lecture par le moteur audio du
//! système ; sur PC : fenêtre au format téléphone pour tester l'interface.

mod app;
mod appearance;
mod art;
mod browse;
mod clock;
mod covers_ui;
mod diag;
mod models;
mod paths;
mod phone_sync;
mod platform;
mod playback;
mod storage;
mod toast;
mod workers;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use slint::ComponentHandle;

use app::{App, post, with_app};

/// Code Rust généré à partir de `ui/mobile.slint` (contient des `unwrap()` internes, garantis
/// par le compilateur Slint) : autorisés uniquement ici.
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod generated {
    slint::include_modules!();
}
use generated::{LibraryState, MobileWindow, NavState, PlayerState, SyncUi};

/// En cas d'erreur interne (panique), on écrit sa cause dans `onde-crash.log`, dans le dossier
/// de l'app visible depuis l'app Fichiers, avant que l'app ne se ferme : sans cela, un
/// plantage sur téléphone ne laisse aucune trace exploitable.
fn install_crash_log(dir: std::path::PathBuf) {
    std::panic::set_hook(Box::new(move |info| {
        use std::io::Write;
        let when = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let thread = std::thread::current();
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("onde-crash.log"))
        {
            let _ = writeln!(f, "[{when}] thread {:?} : {info}", thread.name());
        }
    }));
}

fn main() -> Result<(), slint::PlatformError> {
    let paths = paths::MobilePaths::resolve();
    install_crash_log(paths.music_dir.clone());
    diag::init(paths.music_dir.join("onde-diagnostic.log"));
    diag::log(format!("démarrage ({})", env!("CARGO_PKG_VERSION")));
    // Index sauvegardé : chargé en ~1 ms, l'écran s'affiche tout de suite. Le scan (en fond)
    // met à jour ce qui a changé.
    let lib = Arc::new(onde_library::store::load(&paths.library()).unwrap_or_default());

    // Apparence (thème, flou) : la barre d'état d'iOS se règle avant de créer la fenêtre.
    let look = appearance::Prefs::load(&paths.data_dir);
    platform::prepare_status_bar(look.dark_background());
    let ui = MobileWindow::new()?;
    let cover_tx = covers_ui::spawn_loader(paths.covers(), |l| post(move |a| a.cover_loaded(l)));
    let covers = Rc::new(RefCell::new(covers_ui::CoverUi::new(
        cover_tx,
        look.art_style(),
    )));
    appearance::init(&ui, &paths.data_dir, look);
    let search_tx = workers::spawn_search(lib.clone(), |generation, lib, found| {
        post(move |a| a.search_done(generation, lib, found))
    });

    let app = Rc::new(RefCell::new(App::new(
        &ui,
        lib.clone(),
        paths,
        covers,
        search_tx,
    )));
    app::APP.with(|a| *a.borrow_mut() = Some(app.clone()));
    with_app(|a| {
        a.set_library(lib);
        a.load_player_prefs();
        a.start_scan();
    });

    // Actions de l'interface : rappels des globaux d'état (`ui/state.slint`).
    let nav = ui.global::<NavState>();
    let library = ui.global::<LibraryState>();
    let player = ui.global::<PlayerState>();
    let sync = ui.global::<SyncUi>();
    nav.on_select_tab(|t| with_app(|a| a.select_tab(t)));
    nav.on_back(|| with_app(|a| a.back()));
    library.on_play_track(|r| with_app(|a| a.play_row(r.max(0) as usize)));
    library.on_toggle_favorite_row(|r| with_app(|a| a.toggle_favorite_row(r.max(0) as usize)));
    library.on_queue_track(|r| with_app(|a| a.queue_next_row(r.max(0) as usize)));
    library.on_open_album(|id| with_app(|a| a.open_album(id)));
    library.on_open_playlist(|id| with_app(|a| a.open_playlist(id)));
    library.on_search_changed(|t| with_app(|a| a.search_changed(t.to_string())));
    player.on_toggle_play(|| with_app(|a| a.toggle_play()));
    player.on_next(|| with_app(|a| a.next()));
    player.on_previous(|| with_app(|a| a.previous()));
    player.on_seek(|v| with_app(|a| a.seek(v)));
    player.on_toggle_shuffle(|| with_app(|a| a.toggle_shuffle()));
    player.on_cycle_repeat(|| with_app(|a| a.cycle_repeat()));
    player.on_toggle_favorite(|| with_app(|a| a.toggle_now_favorite()));
    library.on_play_all(|| with_app(|a| a.play_all()));
    ui.on_player_opened(|open| with_app(|a| a.player_opened(open)));
    ui.on_lyrics_opened(|open| with_app(|a| a.lyrics_opened(open)));
    ui.on_layout_changed(|| with_app(|a| a.layout_changed()));
    player.on_speed_toggle(|| with_app(|a| a.speed_toggle()));
    player.on_speed_set(|v| with_app(|a| a.speed_set(v)));
    sync.on_sync_now(|| with_app(|a| a.start_sync()));
    sync.on_search(|manual| with_app(|a| a.sync_search(manual.to_string())));
    sync.on_pair(|i, code| with_app(|a| a.sync_pair(i, code.to_string())));
    sync.on_forget(|| with_app(|a| a.sync_forget()));
    sync.on_allow_removal(|| with_app(|a| a.sync_allow_removal()));
    // Gestes des listes : retour haptique (les actions de l'écran File d'attente sont
    // branchées par `app/queue_view.rs`).
    platform::wire_gestures(&ui);

    // Synchronisation par câble : attente du PC sur la boucle locale.
    phone_sync::spawn_usb_listener();

    let r = ui.run();
    app::APP.with(|a| *a.borrow_mut() = None);
    drop(app);
    onde_appdata::persist::flush();
    r
}
