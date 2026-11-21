//! Spike iced (témoin, phase 0) : architecture Elm (état → message → update → view).
//!
//! iced 0.14 n'a pas de liste virtualisée intégrée : on ne construit que les lignes visibles,
//! encadrées par deux espaces vides qui donnent sa hauteur totale à la zone défilante.
//! Le temps de travail par frame n'est pas exposé par iced : seule la cadence est mesurée.

use iced::widget::operation::{self, AbsoluteOffset};
use iced::widget::scrollable::Viewport;
use iced::widget::{button, column, container, row, scrollable, slider, space, text};
use iced::{Color, Element, Fill, Subscription, Task, Theme, window};
use spike_common::{BenchArgs, FrameRecorder, Library, ROW_HEIGHT};

const LIST: &str = "tracks";

#[derive(Debug, Clone)]
enum Msg {
    Scrolled(Viewport),
    Frame,
    Noop,
}

struct App {
    lib: Library,
    durations: Vec<String>,
    recorder: Option<FrameRecorder>,
    speed: f32,
    offset_y: f32,
    view_h: f32,
    ready_sent: bool,
}

impl App {
    fn boot() -> Self {
        let args = BenchArgs::from_env();
        let lib = Library::synthetic(args.rows);
        let max_dur = lib.rows.iter().map(|r| r.duration_secs).max().unwrap_or(0);
        App {
            durations: (0..=max_dur).map(spike_common::format_duration).collect(),
            lib,
            recorder: args.bench_scroll.map(FrameRecorder::new),
            speed: args.speed,
            offset_y: 0.0,
            view_h: args.height - 28.0 - 72.0,
            ready_sent: false,
        }
    }

    fn update(&mut self, msg: Msg) -> Task<Msg> {
        match msg {
            Msg::Scrolled(vp) => {
                self.offset_y = vp.absolute_offset().y;
                self.view_h = vp.bounds().height;
                Task::none()
            }
            Msg::Frame => {
                if !self.ready_sent {
                    self.ready_sent = true;
                    spike_common::signal_ready();
                }
                let content_h = self.lib.len() as f32 * ROW_HEIGHT;
                if let Some(rec) = self.recorder.as_mut()
                    && rec.frame_start()
                {
                    let y = spike_common::scroll_position(
                        rec.elapsed(),
                        self.speed,
                        content_h,
                        self.view_h,
                    );
                    self.offset_y = y;
                    return operation::scroll_to(
                        LIST,
                        AbsoluteOffset {
                            x: None,
                            y: Some(y),
                        },
                    );
                }
                Task::none()
            }
            Msg::Noop => Task::none(),
        }
    }

    fn view(&self) -> Element<'_, Msg> {
        let n = self.lib.len();
        let first = ((self.offset_y / ROW_HEIGHT) as usize).min(n);
        let last = (first + (self.view_h / ROW_HEIGHT).ceil() as usize + 2).min(n);
        let dim = Color::from_rgb8(0x9a, 0x9a, 0xa3);

        let header = row![
            text("Titre").width(iced::FillPortion(38)).color(dim),
            text("Artiste").width(iced::FillPortion(25)).color(dim),
            text("Album").width(iced::FillPortion(37)).color(dim),
            text("Durée").width(56).color(dim),
        ]
        .spacing(12)
        .padding([4, 12])
        .height(ROW_HEIGHT);

        let mut list = column![space().height(first as f32 * ROW_HEIGHT)];
        for r in &self.lib.rows[first..last] {
            let d = self
                .durations
                .get(r.duration_secs as usize)
                .map_or("", String::as_str);
            list = list.push(
                row![
                    text(self.lib.title(r)).width(iced::FillPortion(38)),
                    text(self.lib.artist(r)).width(iced::FillPortion(25)),
                    text(self.lib.album(r)).width(iced::FillPortion(37)),
                    text(d).width(56).color(dim),
                ]
                .spacing(12)
                .padding([4, 12])
                .height(ROW_HEIGHT),
            );
        }
        list = list.push(space().height((n - last) as f32 * ROW_HEIGHT));

        let player = container(
            row![
                container(space())
                    .width(48)
                    .height(48)
                    .style(|_| container::Style {
                        background: Some(Color::from_rgb8(0x2c, 0x2c, 0x34).into()),
                        ..Default::default()
                    }),
                column![
                    text("Titre du morceau en cours"),
                    text("Artiste — iced").color(dim)
                ]
                .width(260),
                button("⏮"),
                button("⏯"),
                button("⏭"),
                slider(0.0..=100.0, 30.0, |_| Msg::Noop),
                slider(0.0..=100.0, 80.0, |_| Msg::Noop).width(120),
            ]
            .spacing(12)
            .align_y(iced::Alignment::Center),
        )
        .padding(12)
        .height(72);

        column![
            header,
            scrollable(list)
                .id(LIST)
                .on_scroll(Msg::Scrolled)
                .height(Fill),
            player
        ]
        .into()
    }

    fn subscription(&self) -> Subscription<Msg> {
        // Les frames ne sont écoutées que tant qu'il faut : au repos, aucun abonnement actif.
        let bench_running = self
            .recorder
            .as_ref()
            .is_some_and(FrameRecorder::is_running);
        if !self.ready_sent || bench_running {
            window::frames().map(|_| Msg::Frame)
        } else {
            Subscription::none()
        }
    }
}

fn main() -> iced::Result {
    let args = BenchArgs::from_env();
    iced::application(App::boot, App::update, App::view)
        .title("onde — spike iced")
        .subscription(App::subscription)
        .theme(Theme::Dark)
        .window_size((args.width, args.height))
        .run()
}
