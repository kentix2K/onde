//! Instrumentation de mesure (désactivée par défaut, aucun coût) :
//! - `ONDE_BENCH=1` : écrit `READY` sur stdout après la première frame (démarrage à froid) ;
//! - `ONDE_BENCH_SCROLL=<secondes>` : fait défiler la liste des morceaux en continu et écrit
//!   `FRAMES {json}` (même protocole que les spikes de la phase 0, lu par `onde-bench`).

use std::cell::RefCell;
use std::io::Write;
use std::rc::Rc;
use std::time::{Duration, Instant};

use slint::winit_030::{CustomApplicationHandler, EventResult, WinitWindowAccessor, winit};

pub struct BenchConfig {
    pub ready: bool,
    pub scroll: Option<Duration>,
}

impl BenchConfig {
    pub fn from_env() -> Self {
        BenchConfig {
            ready: std::env::var_os("ONDE_BENCH").is_some(),
            // `ONDE_BENCH_SCROLL=S` ou argument `--bench-scroll S` (passé par `onde-bench`).
            scroll: std::env::var("ONDE_BENCH_SCROLL")
                .ok()
                .or_else(|| {
                    let args: Vec<String> = std::env::args().collect();
                    args.iter()
                        .position(|a| a == "--bench-scroll")
                        .and_then(|i| args.get(i + 1).cloned())
                })
                .and_then(|v| v.parse::<f64>().ok())
                .map(Duration::from_secs_f64),
        }
    }
}

#[derive(Default)]
pub struct Recorder {
    start: Option<Instant>,
    last: Option<Instant>,
    work_us: Vec<u32>,
    interval_us: Vec<u32>,
    done: bool,
}

pub struct BenchState {
    pub cfg: BenchConfig,
    pub ready_sent: bool,
    pub rec: Recorder,
    /// Appelé à chaque frame de défilement avec le temps écoulé (déplace la liste).
    pub scroll_to: Option<Box<dyn Fn(Duration)>>,
}

pub struct FrameHook(pub Rc<RefCell<BenchState>>);

impl CustomApplicationHandler for FrameHook {
    fn window_event(
        &mut self,
        event_loop: &winit::event_loop::ActiveEventLoop,
        _id: winit::window::WindowId,
        _ww: Option<&winit::window::Window>,
        sw: Option<&slint::Window>,
        event: &winit::event::WindowEvent,
    ) -> EventResult {
        let (winit::event::WindowEvent::RedrawRequested, Some(sw)) = (event, sw) else {
            return EventResult::Propagate;
        };
        let Ok(mut st) = self.0.try_borrow_mut() else {
            return EventResult::Propagate;
        };
        if !st.cfg.ready && st.cfg.scroll.is_none() {
            return EventResult::Propagate;
        }
        let scroll_len = st.cfg.scroll;
        let mut scrolling = false;
        if st.ready_sent
            && let Some(len) = scroll_len
            && !st.rec.done
        {
            let now = Instant::now();
            let start = *st.rec.start.get_or_insert(now);
            if let Some(prev) = st.rec.last.replace(now) {
                st.rec.interval_us.push(micros(now - prev));
            }
            if now - start >= len {
                finish(&mut st.rec);
            } else {
                if let Some(f) = &st.scroll_to {
                    f(now - start);
                }
                scrolling = true;
            }
        }
        let t0 = Instant::now();
        let _ = sw.dispatch_winit_window_event(event_loop, event);
        flush_gdi();
        if scrolling {
            st.rec.work_us.push(micros(t0.elapsed()));
            sw.request_redraw();
        }
        if !st.ready_sent {
            st.ready_sent = true;
            let mut out = std::io::stdout().lock();
            let _ = writeln!(out, "READY");
            let _ = out.flush();
            if scroll_len.is_some() {
                sw.request_redraw();
            }
        }
        EventResult::PreventDefault
    }
}

fn micros(d: Duration) -> u32 {
    u32::try_from(d.as_micros()).unwrap_or(u32::MAX)
}

/// Le renderer logiciel présente par un BitBlt GDI mis en file : on force son exécution
/// pour que le chronométrage inclue la présentation.
fn flush_gdi() {
    #[cfg(windows)]
    // SAFETY: GdiFlush ne prend aucun argument et ne touche qu'à la file GDI du thread appelant.
    unsafe {
        windows_sys::Win32::Graphics::Gdi::GdiFlush();
    }
}

fn stats(v: &mut [u32], interval: bool) -> String {
    if v.is_empty() {
        return "null".into();
    }
    v.sort_unstable();
    let pct = |p: f64| f64::from(v[((v.len() - 1) as f64 * p).round() as usize]) / 1000.0;
    let over = |lim: u32| v.iter().filter(|&&x| x > lim).count();
    let (k1, k2, l1, l2) = if interval {
        ("dropped_400hz", "dropped_144hz", 3_750, 10_417)
    } else {
        ("over_2_5ms", "over_6_94ms", 2_500, 6_944)
    };
    format!(
        "{{\"n\":{},\"p50\":{:.3},\"p99\":{:.3},\"max\":{:.3},\"{k1}\":{},\"{k2}\":{}}}",
        v.len(),
        pct(0.5),
        pct(0.99),
        f64::from(v[v.len() - 1]) / 1000.0,
        over(l1),
        over(l2)
    )
}

fn finish(r: &mut Recorder) {
    r.done = true;
    let secs = r.start.map_or(0.0, |s| s.elapsed().as_secs_f64());
    let frames = r.interval_us.len() + 1;
    let json = format!(
        "{{\"frames\":{frames},\"secs\":{secs:.3},\"fps\":{:.1},\"work\":{},\"interval\":{}}}",
        frames as f64 / secs.max(1e-9),
        stats(&mut r.work_us, false),
        stats(&mut r.interval_us, true)
    );
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "FRAMES {json}");
    let _ = out.flush();
}

/// Rien à faire si l'appli n'est pas en mode mesure (évite un avertissement « inutilisé »).
pub fn attach(_w: &slint::Window) {
    let _ = WinitWindowAccessor::has_winit_window(_w);
}
