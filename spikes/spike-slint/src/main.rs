//! Spike Slint (phase 0) : liste virtualisée de 10k/100k lignes + barre du bas.
//!
//! Le même code donne deux binaires selon la feature : `sw` (renderer logiciel) ou `gl`
//! (FemtoVG/OpenGL). Les temps de frame sont mesurés en interceptant l'événement winit
//! `RedrawRequested` et en chronométrant le rendu + la présentation faits par Slint.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use slint::winit_030::{CustomApplicationHandler, EventResult, WinitWindowAccessor, winit};
use slint::{ComponentHandle, Model, ModelNotify, ModelRc, ModelTracker, SharedString};
use spike_common::{BenchArgs, FrameRecorder, Library, ROW_HEIGHT};

/// Code Rust généré par le compilateur Slint à partir de `ui/app.slint`. Il contient des
/// `unwrap()` internes (invariants garantis par Slint) : on les autorise uniquement ici.
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod generated {
    slint::include_modules!();
}
use generated::{AppWindow, TrackRow};

#[cfg(feature = "sw")]
const RENDERER: &str = "software";
#[cfg(all(feature = "gl", not(feature = "sw")))]
const RENDERER: &str = "femtovg";
#[cfg(not(any(feature = "sw", feature = "gl")))]
compile_error!("choisir un renderer : --features sw ou --features gl");

/// Modèle Slint qui lit directement la bibliothèque : aucune ligne n'est copiée.
/// Slint n'appelle `row_data` que pour les lignes visibles (ListView virtualisée).
/// Les chaînes sont des `SharedString` internées : un clone = +1 sur un compteur de références.
struct LibraryModel {
    lib: Library,
    titles: Vec<SharedString>,
    artists: Vec<SharedString>,
    albums: Vec<SharedString>,
    durations: Vec<SharedString>,
    notify: ModelNotify,
}

impl LibraryModel {
    fn new(lib: Library) -> Self {
        let to_shared = |v: &[String]| v.iter().map(|s| SharedString::from(s.as_str())).collect();
        let max_dur = lib.rows.iter().map(|r| r.duration_secs).max().unwrap_or(0);
        LibraryModel {
            titles: to_shared(&lib.titles),
            artists: to_shared(&lib.artists),
            albums: to_shared(&lib.albums),
            durations: (0..=max_dur)
                .map(|s| SharedString::from(spike_common::format_duration(s)))
                .collect(),
            lib,
            notify: ModelNotify::default(),
        }
    }
}

fn get(v: &[SharedString], i: u32) -> SharedString {
    v.get(i as usize).cloned().unwrap_or_default()
}

impl Model for LibraryModel {
    type Data = TrackRow;

    fn row_count(&self) -> usize {
        self.lib.len()
    }

    fn row_data(&self, row: usize) -> Option<TrackRow> {
        let r = self.lib.rows.get(row)?;
        Some(TrackRow {
            title: get(&self.titles, r.title),
            artist: get(&self.artists, r.artist),
            album: get(&self.albums, r.album),
            duration: get(&self.durations, r.duration_secs),
        })
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
}

/// État partagé entre `main` et le gestionnaire d'événements winit (même thread → `Rc<RefCell>`).
/// `Rc` = pointeur à compteur de références (non thread-safe, donc gratuit) ; `RefCell` déplace
/// la vérification « un seul emprunt mutable à la fois » du compilateur vers l'exécution.
struct Shared {
    ui: Option<slint::Weak<AppWindow>>,
    recorder: Option<FrameRecorder>,
    ready_sent: bool,
    speed: f32,
    content_h: f32,
    view_h: f32,
}

struct FrameHook(Rc<RefCell<Shared>>);

impl CustomApplicationHandler for FrameHook {
    fn window_event(
        &mut self,
        event_loop: &winit::event_loop::ActiveEventLoop,
        _window_id: winit::window::WindowId,
        _winit_window: Option<&winit::window::Window>,
        slint_window: Option<&slint::Window>,
        event: &winit::event::WindowEvent,
    ) -> EventResult {
        let (winit::event::WindowEvent::RedrawRequested, Some(sw)) = (event, slint_window) else {
            return EventResult::Propagate;
        };
        let Ok(mut st) = self.0.try_borrow_mut() else {
            return EventResult::Propagate;
        };

        // 1. Défilement automatique : on déplace la liste avant de dessiner la frame.
        let mut scrolling = false;
        let (speed, content_h, view_h) = (st.speed, st.content_h, st.view_h);
        if let Some(rec) = st.recorder.as_mut()
            && rec.frame_start()
        {
            let pos = spike_common::scroll_position(rec.elapsed(), speed, content_h, view_h);
            if let Some(ui) = st.ui.as_ref().and_then(|w| w.upgrade()) {
                ui.set_scroll_y(-pos);
            }
            scrolling = true;
        }

        // 2. Rendu + présentation par Slint, chronométrés.
        let t0 = Instant::now();
        let _ = sw.dispatch_winit_window_event(event_loop, event);
        flush_gdi();
        let work = t0.elapsed();

        if scrolling && let Some(rec) = st.recorder.as_mut() {
            rec.record_work(work);
            sw.request_redraw();
        }
        if !st.ready_sent {
            st.ready_sent = true;
            spike_common::signal_ready();
            if st.recorder.is_some() {
                sw.request_redraw();
            }
        }
        EventResult::PreventDefault
    }
}

/// Le renderer logiciel présente via un BitBlt GDI, que Windows peut mettre en file d'attente :
/// on force son exécution pour que le chronométrage inclue vraiment la présentation.
fn flush_gdi() {
    #[cfg(windows)]
    // SAFETY: GdiFlush ne prend aucun argument et ne touche qu'à la file GDI du thread appelant.
    unsafe {
        windows_sys::Win32::Graphics::Gdi::GdiFlush();
    }
}

fn main() -> Result<(), slint::PlatformError> {
    let args = BenchArgs::from_env();
    let lib = Library::synthetic(args.rows);
    let shared = Rc::new(RefCell::new(Shared {
        ui: None,
        recorder: args.bench_scroll.map(FrameRecorder::new),
        ready_sent: false,
        speed: args.speed,
        content_h: lib.len() as f32 * ROW_HEIGHT,
        // Fenêtre - en-tête (28) - barre du bas (72).
        view_h: args.height - 28.0 - 72.0,
    }));

    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name(RENDERER.into())
        .with_winit_custom_application_handler(FrameHook(shared.clone()))
        .select()?;

    let ui = AppWindow::new()?;
    ui.window()
        .set_size(slint::LogicalSize::new(args.width, args.height));
    ui.set_renderer_label(SharedString::from(RENDERER));
    ui.set_rows(ModelRc::new(LibraryModel::new(lib)));
    if let Ok(mut st) = shared.try_borrow_mut() {
        st.ui = Some(ui.as_weak());
    }
    ui.run()
}
