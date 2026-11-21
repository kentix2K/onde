//! Spike egui (témoin, phase 0) : même fenêtre que les autres spikes, en mode immédiat.
//!
//! egui redessine toute l'interface à chaque frame (« mode immédiat »), mais seulement
//! quand il y a un événement : au repos, rien ne tourne. La liste est virtualisée avec
//! `ScrollArea::show_rows`, qui ne fait dessiner que les lignes visibles.

use eframe::egui;
use spike_common::{BenchArgs, FrameRecorder, Library, ROW_HEIGHT};

struct App {
    lib: Library,
    durations: Vec<String>,
    recorder: Option<FrameRecorder>,
    speed: f32,
    frames_seen: u32,
    view_h: f32,
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        // Temps CPU de la frame précédente (hors attente de la vsync), mesuré par eframe.
        let prev_cpu = frame.info().cpu_usage;

        let mut scroll_to = None;
        let mut scrolling = false;
        if let Some(rec) = self.recorder.as_mut()
            && self.frames_seen >= 2
            && rec.frame_start()
        {
            if let Some(cpu) = prev_cpu {
                rec.record_work(std::time::Duration::from_secs_f32(cpu.max(0.0)));
            }
            let content_h = self.lib.len() as f32 * ROW_HEIGHT;
            scroll_to = Some(spike_common::scroll_position(
                rec.elapsed(),
                self.speed,
                content_h,
                self.view_h,
            ));
            scrolling = true;
        }

        self.frames_seen = self.frames_seen.saturating_add(1);
        if self.frames_seen == 2 {
            // La première frame a été peinte avant ce deuxième appel.
            spike_common::signal_ready();
        }

        egui::Panel::bottom("player")
            .exact_size(72.0)
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(48.0, 48.0), egui::Sense::hover());
                    ui.painter()
                        .rect_filled(rect, 4.0, egui::Color32::from_rgb(0x2c, 0x2c, 0x34));
                    ui.vertical(|ui| {
                        ui.label("Titre du morceau en cours");
                        ui.weak("Artiste — egui/glow");
                    });
                    let _ = ui.button("⏮");
                    let _ = ui.button("⏯");
                    let _ = ui.button("⏭");
                    let mut pos = 30.0f32;
                    ui.add(egui::Slider::new(&mut pos, 0.0..=100.0).show_value(false));
                    let mut vol = 80.0f32;
                    ui.add(egui::Slider::new(&mut vol, 0.0..=100.0).show_value(false));
                });
            });

        egui::CentralPanel::default().show(ui, |ui| {
            let header = ui.allocate_exact_size(
                egui::vec2(ui.available_width(), ROW_HEIGHT),
                egui::Sense::hover(),
            );
            let cols = columns(header.0);
            let weak = ui.visuals().weak_text_color();
            for (rect, text) in cols.iter().zip(["Titre", "Artiste", "Album", "Durée"]) {
                paint_cell(ui, *rect, text, weak);
            }

            let mut area = egui::ScrollArea::vertical()
                .auto_shrink(false)
                .animated(false);
            if let Some(y) = scroll_to {
                area = area.vertical_scroll_offset(y);
            }
            let strong = ui.visuals().strong_text_color();
            let normal = ui.visuals().text_color();
            let out = area.show_rows(ui, ROW_HEIGHT, self.lib.len(), |ui, range| {
                for i in range {
                    let Some(row) = self.lib.rows.get(i) else {
                        continue;
                    };
                    let (rect, _) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), ROW_HEIGHT),
                        egui::Sense::hover(),
                    );
                    if i % 2 == 1 {
                        ui.painter().rect_filled(
                            rect,
                            0.0,
                            egui::Color32::from_rgb(0x16, 0x16, 0x1a),
                        );
                    }
                    let c = columns(rect);
                    paint_cell(ui, c[0], self.lib.title(row), strong);
                    paint_cell(ui, c[1], self.lib.artist(row), normal);
                    paint_cell(ui, c[2], self.lib.album(row), normal);
                    let d = self
                        .durations
                        .get(row.duration_secs as usize)
                        .map_or("", String::as_str);
                    paint_cell(ui, c[3], d, weak);
                }
            });
            self.view_h = out.inner_rect.height();
        });

        if scrolling || self.frames_seen < 3 {
            ui.ctx().request_repaint();
        }
    }
}

/// Découpe une ligne en 4 colonnes : titre 38 %, artiste 25 %, album (reste), durée 56 px.
fn columns(r: egui::Rect) -> [egui::Rect; 4] {
    let pad = 12.0;
    let w = r.width() - 2.0 * pad;
    let x0 = r.left() + pad;
    let wt = w * 0.38;
    let wa = w * 0.25;
    let wd = 56.0;
    let wal = (w - wt - wa - wd - 36.0).max(0.0);
    let mk = |x: f32, w: f32| {
        egui::Rect::from_min_size(egui::pos2(x, r.top()), egui::vec2(w, r.height()))
    };
    [
        mk(x0, wt),
        mk(x0 + wt + 12.0, wa),
        mk(x0 + wt + wa + 24.0, wal),
        mk(x0 + wt + wa + wal + 36.0, wd),
    ]
}

fn paint_cell(ui: &egui::Ui, rect: egui::Rect, text: &str, color: egui::Color32) {
    ui.painter().with_clip_rect(rect).text(
        rect.left_center(),
        egui::Align2::LEFT_CENTER,
        text,
        egui::FontId::proportional(14.0),
        color,
    );
}

fn main() -> eframe::Result {
    let args = BenchArgs::from_env();
    let lib = Library::synthetic(args.rows);
    let max_dur = lib.rows.iter().map(|r| r.duration_secs).max().unwrap_or(0);
    let app = App {
        durations: (0..=max_dur).map(spike_common::format_duration).collect(),
        lib,
        recorder: args.bench_scroll.map(FrameRecorder::new),
        speed: args.speed,
        frames_seen: 0,
        view_h: args.height - 28.0 - 72.0,
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("onde — spike egui")
            .with_inner_size([args.width, args.height]),
        ..Default::default()
    };
    eframe::run_native("spike-egui", options, Box::new(|_cc| Ok(Box::new(app))))
}
