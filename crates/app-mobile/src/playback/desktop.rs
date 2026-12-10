//! Lecture sur PC (tests de l'appli mobile) : le moteur d'onde.

use std::path::Path;

use onde_audio::{Command, Event, Player};

use super::{Entry, EventSink, NowPlaying, PlaybackEvent, RemoteSink};

pub struct Playback {
    player: Player,
}

impl Playback {
    pub fn new(on_event: EventSink, _on_remote: RemoteSink) -> Option<Playback> {
        let player = Player::new().ok()?;
        let events = player.events().clone();
        let _ = std::thread::Builder::new()
            .name("onde-events".into())
            .spawn(move || {
                while let Ok(ev) = events.recv() {
                    match ev {
                        Event::TrackStarted { index, .. } if index > 0 => {
                            on_event(PlaybackEvent::Advanced)
                        }
                        Event::EndOfQueue => on_event(PlaybackEvent::Ended),
                        Event::TrackFailed { error, .. } => on_event(PlaybackEvent::Failed(error)),
                        _ => {}
                    }
                }
            });
        // Mesures et tests automatiques : son coupé (`ONDE_MOBILE_MUTE=1`).
        if std::env::var_os("ONDE_MOBILE_MUTE").is_some() {
            let _ = player.send(Command::SetVolume(0.0));
        }
        Some(Playback { player })
    }

    pub fn load(&mut self, current: Entry<'_>, next: Option<Entry<'_>>) {
        let mut queue = vec![current.0.to_path_buf()];
        queue.extend(next.map(|(p, _)| p.to_path_buf()));
        let _ = self.player.send(Command::Load {
            queue,
            start: 0,
            start_secs: 0.0,
        });
    }

    pub fn set_next(&mut self, next: Option<Entry<'_>>) {
        let _ = self.player.send(Command::SetUpcoming(
            next.map(|(p, _)| p.to_path_buf()).into_iter().collect(),
        ));
    }

    pub fn play(&mut self) {
        let _ = self.player.send(Command::Resume);
    }

    pub fn pause(&mut self) {
        let _ = self.player.send(Command::Pause);
    }

    pub fn seek(&mut self, secs: f64) {
        let _ = self.player.send(Command::Seek(secs.max(0.0)));
    }

    pub fn position(&self) -> f64 {
        self.player.status().position_secs
    }

    /// Le lecteur joue-t-il vraiment (et pas seulement d'après l'appli) ?
    pub fn is_playing(&self) -> Option<bool> {
        Some(self.player.status().state == onde_audio::PlayState::Playing)
    }

    /// Vitesse de lecture, hauteur comprise (1.0 = normale).
    pub fn set_speed(&mut self, speed: f32) {
        let _ = self.player.send(Command::SetSpeed(f64::from(speed)));
    }

    /// Le lecteur peut-il reprendre là où il en était ? (Toujours vrai sur PC.)
    pub fn healthy(&self) -> bool {
        true
    }

    /// Repart d'un lecteur neuf (sans effet sur PC).
    pub fn reset(&mut self) {}

    /// Prépare la pochette du morceau suivant pour l'écran verrouillé (sans effet sur PC).
    pub fn preload_artwork(&self, _path: Option<&Path>) {}

    pub fn describe(&self) -> String {
        "moteur d'onde (PC)".into()
    }

    /// Le moteur d'onde enchaîne lui-même : le morceau en cours est toujours le bon.
    pub fn current_alive(&self) -> bool {
        true
    }

    pub fn item_ended(&mut self, _item: usize, _failed: bool) -> Option<PlaybackEvent> {
        None
    }

    pub fn now_playing(&self, _info: Option<NowPlaying<'_>>) {}
}
