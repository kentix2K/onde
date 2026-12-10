//! Thread moteur : file d'attente, décodage, remplissage du ring buffer, seek, périphérique.
//!
//! Il n'y a pas de boucle de polling. Le thread attend une commande sur un canal ; quand une
//! lecture est en cours, l'attente a une **échéance** calculée sur le niveau du tampon. Le
//! callback audio ne peut pas réveiller ce thread, car il n'a pas le droit de faire d'appel
//! système. Le moteur se réveille donc lui-même quand le tampon descend à ~70 %, soit environ
//! 8 réveils par seconde. En pause ou à l'arrêt : attente sans échéance, 0 réveil.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};

use crate::output::{Epoch, Output};
use crate::pipeline::{PipeEvent, Pipeline};
use crate::{AudioError, Command, Event, Mark, PlayState, Shared, Timeline, unpack_position};

/// Avance du tampon : 400 ms (quelques centaines de ms, cf. cahier des charges).
const RING_SECS: f64 = 0.4;
/// Délai avant de couper le flux après une pause (laisse le fondu de 8 ms se terminer).
const PAUSE_STREAM_DELAY: Duration = Duration::from_millis(40);
/// Nouvel essai d'ouverture du périphérique quand il n'y en a plus.
const DEVICE_RETRY: Duration = Duration::from_secs(1);

pub(crate) fn spawn(
    shared: Arc<Shared>,
    timeline: Arc<Mutex<Timeline>>,
    cmd_tx: Sender<Command>,
    cmd_rx: Receiver<Command>,
    ev_tx: Sender<Event>,
) -> Result<JoinHandle<()>, AudioError> {
    std::thread::Builder::new()
        .name("onde-audio".into())
        .spawn(move || {
            let mut engine = Engine::new(shared, timeline, cmd_tx, ev_tx);
            engine.run(&cmd_rx);
        })
        .map_err(AudioError::Io)
}

struct Engine {
    shared: Arc<Shared>,
    timeline: Arc<Mutex<Timeline>>,
    cmd_tx: Sender<Command>,
    ev_tx: Sender<Event>,
    out: Option<Output>,
    pipe: Option<Pipeline>,
    producer: Option<rtrb::Producer<f32>>,
    epoch: u16,
    state: PlayState,
    preferred_device: Option<String>,
    eq: crate::eq::EqSettings,
    speed: f64,
    /// Repères de la génération courante pas encore annoncés.
    pending_marks: Vec<Mark>,
    end_at_frame: Option<u64>,
    pause_stream_at: Option<Instant>,
    events: Vec<PipeEvent>,
}

impl Engine {
    fn new(
        shared: Arc<Shared>,
        timeline: Arc<Mutex<Timeline>>,
        cmd_tx: Sender<Command>,
        ev_tx: Sender<Event>,
    ) -> Self {
        Engine {
            shared,
            timeline,
            cmd_tx,
            ev_tx,
            out: None,
            pipe: None,
            producer: None,
            epoch: 0,
            state: PlayState::Stopped,
            preferred_device: None,
            eq: crate::eq::EqSettings::default(),
            speed: 1.0,
            pending_marks: Vec::new(),
            end_at_frame: None,
            pause_stream_at: None,
            events: Vec::new(),
        }
    }

    fn run(&mut self, cmd_rx: &Receiver<Command>) {
        self.open_device();
        loop {
            let msg = match self.next_wakeup() {
                None => match cmd_rx.recv() {
                    Ok(m) => Some(m),
                    Err(_) => return,
                },
                Some(d) => match cmd_rx.recv_timeout(d) {
                    Ok(m) => Some(m),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                },
            };
            if let Some(cmd) = msg {
                if !self.handle(cmd) {
                    return;
                }
                // Traite d'un coup les ordres arrivés entre-temps (ex. plusieurs seeks).
                while let Ok(cmd) = cmd_rx.try_recv() {
                    if !self.handle(cmd) {
                        return;
                    }
                }
            }
            self.tick();
        }
    }

    /// Prochaine échéance de réveil ; `None` = rien à faire avant la prochaine commande.
    fn next_wakeup(&self) -> Option<Duration> {
        if let Some(t) = self.pause_stream_at {
            return Some(t.saturating_duration_since(Instant::now()));
        }
        if self.state != PlayState::Playing {
            return None;
        }
        let Some(out) = self.out.as_ref() else {
            return Some(DEVICE_RETRY);
        };
        let rate = f64::from(out.fmt.rate.max(1));
        let ch = out.fmt.channels.max(1);
        let buffered = self
            .producer
            .as_ref()
            .map_or(0, |p| p.buffer().capacity() - p.slots())
            / ch;
        let buffered_secs = buffered as f64 / rate;
        // Réveil quand le tampon sera descendu à 70 %.
        let mut wait = (buffered_secs - 0.7 * RING_SECS).max(0.005);
        // ... ou au début du prochain morceau / à la fin de la file, pour l'annoncer à l'heure.
        let (_, played) = self.played();
        let next_frame = self
            .pending_marks
            .first()
            .map(|m| m.at_frame)
            .or(self.end_at_frame);
        if let Some(f) = next_frame {
            wait = wait.min((f.saturating_sub(played) as f64 / rate).max(0.002));
        }
        Some(Duration::from_secs_f64(wait))
    }

    fn played(&self) -> (u16, u64) {
        let (epoch, played) = unpack_position(self.shared.position.load(Ordering::Acquire));
        if epoch == self.epoch {
            (epoch, played)
        } else {
            (self.epoch, 0)
        }
    }

    /// Morceau entendu + position (secondes), selon la chronologie partagée.
    fn heard(&self) -> Option<(usize, f64)> {
        let (epoch, played) = unpack_position(self.shared.position.load(Ordering::Acquire));
        let tl = self.timeline.lock().unwrap_or_else(|p| p.into_inner());
        tl.locate(epoch, played).map(|(i, p, _)| (i, p))
    }

    fn handle(&mut self, cmd: Command) -> bool {
        match cmd {
            Command::Quit => return false,
            Command::Load {
                queue,
                start,
                start_secs,
            } => {
                if queue.is_empty() {
                    self.stop();
                } else {
                    let fmt = self.out.as_ref().map(|o| o.fmt);
                    if let Some(fmt) = fmt {
                        let mut p = Pipeline::new(fmt);
                        p.set_eq(self.eq);
                        p.set_speed(self.speed);
                        let mut ev = std::mem::take(&mut self.events);
                        p.load(queue, start, start_secs, &mut ev);
                        self.events = ev;
                        self.pipe = Some(p);
                        self.start_epoch();
                        self.set_state(PlayState::Playing);
                    } else {
                        let _ = self
                            .ev_tx
                            .send(Event::DeviceError("aucun périphérique audio".into()));
                    }
                }
            }
            Command::Append(paths) => {
                if let Some(p) = self.pipe.as_mut() {
                    let was_finished = p.is_finished();
                    p.append(paths);
                    if was_finished && self.state == PlayState::Stopped {
                        self.end_at_frame = None;
                    }
                }
            }
            Command::SetUpcoming(paths) => {
                let heard = self.heard().map(|h| h.0);
                // La fin de file programmée n'est annulée que si le décodage repart vraiment
                // (nouvelle suite non vide). Avant, une suite vide l'annulait quand même : plus
                // rien à jouer, mais plus de fin annoncée non plus, et le moteur restait « en
                // lecture » dans le silence.
                if let (Some(pipe), Some(i)) = (self.pipe.as_mut(), heard)
                    && pipe.decoding_index().is_none_or(|d| d == i)
                    && pipe.set_upcoming(i, paths)
                    && self.state == PlayState::Playing
                    && !pipe.decoding_done()
                {
                    self.end_at_frame = None;
                    self.shared.expect_data.store(true, Ordering::Relaxed);
                }
            }
            Command::Pause => self.pause(),
            Command::Resume => self.resume(),
            Command::TogglePause => match self.state {
                PlayState::Playing => self.pause(),
                PlayState::Paused => self.resume(),
                PlayState::Stopped => {}
            },
            Command::Seek(secs) => self.seek(secs),
            Command::SeekBy(delta) => {
                if let Some((_, pos)) = self.heard() {
                    self.seek((pos + delta).max(0.0));
                }
            }
            Command::Next => {
                if let Some((i, _)) = self.heard() {
                    self.jump(i + 1, 0.0);
                }
            }
            Command::Previous => {
                if let Some((i, pos)) = self.heard() {
                    // Comme partout : après 3 s, « précédent » revient au début du morceau.
                    let target = if pos > 3.0 { i } else { i.saturating_sub(1) };
                    self.jump(target, 0.0);
                }
            }
            Command::Stop => self.stop(),
            Command::SetVolume(v) => {
                self.shared
                    .volume_bits
                    .store(v.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
            }
            Command::SetEq(eq) => {
                self.eq = eq;
                if let Some(p) = self.pipe.as_mut() {
                    p.set_eq(eq);
                }
            }
            Command::SetSpeed(s) => {
                self.speed = s.clamp(0.5, 2.0);
                if let Some(p) = self.pipe.as_mut() {
                    p.set_speed(self.speed);
                }
                // Le morceau en cours repart de là où on l'entend, à la nouvelle vitesse
                // (comme un seek sur place).
                if self.state != PlayState::Stopped
                    && let Some((index, pos)) = self.heard()
                {
                    self.jump(index, pos);
                    self.skip_reannounce(index);
                }
            }
            Command::SetDevice(name) => {
                self.preferred_device = name;
                self.reopen_device();
            }
            Command::StreamError { fatal, message } => {
                let _ = self.ev_tx.send(Event::DeviceError(message));
                if fatal {
                    self.reopen_device();
                }
            }
        }
        true
    }

    /// Travail régulier : remplir le tampon, annoncer ce qu'on entend, gérer la pause différée.
    fn tick(&mut self) {
        if let Some(t) = self.pause_stream_at
            && Instant::now() >= t
        {
            self.pause_stream_at = None;
            if self.state != PlayState::Playing
                && let Some(o) = self.out.as_mut()
            {
                o.pause();
            }
        }
        if self.out.is_none() && self.state == PlayState::Playing {
            self.reopen_device();
        }
        if let Some(o) = self.out.as_mut() {
            o.collect_garbage();
        }
        if self.state == PlayState::Playing {
            self.refill();
        }
        self.announce();
    }

    /// Remplit le ring buffer courant autant que possible.
    fn refill(&mut self) {
        let (Some(pipe), Some(prod)) = (self.pipe.as_mut(), self.producer.as_mut()) else {
            return;
        };
        let free = prod.slots();
        if free > 0 {
            let mut ev = std::mem::take(&mut self.events);
            pipe.fill(free, &mut ev);
            let (pushed, _) = prod.push_partial_slice(pipe.pending());
            let n = pushed.len();
            pipe.consume(n);
            self.events = ev;
        }
        let finished = pipe.is_finished();
        self.shared.expect_data.store(!finished, Ordering::Relaxed);
        self.absorb_events();
    }

    /// Transforme les événements du pipeline (horodatés en trames décodées) en repères.
    fn absorb_events(&mut self) {
        let queue: Vec<PathBuf> = self
            .pipe
            .as_ref()
            .map(|p| p.queue().to_vec())
            .unwrap_or_default();
        for e in self.events.drain(..) {
            match e {
                PipeEvent::TrackStart {
                    index,
                    at_frame,
                    offset_secs,
                    duration_secs,
                    speed,
                } => {
                    let m = Mark {
                        at_frame,
                        index,
                        offset_secs,
                        duration_secs,
                        speed,
                    };
                    self.pending_marks.push(m.clone());
                    let mut tl = self.timeline.lock().unwrap_or_else(|p| p.into_inner());
                    tl.marks.push(m);
                    // On ne garde que les repères utiles (le plus récent passé + les futurs).
                    let len = tl.marks.len();
                    if len > 8 {
                        tl.marks.drain(..len - 8);
                    }
                }
                PipeEvent::TrackError { index, error } => {
                    // Un morceau illisible dont on n'a encore rien entendu n'est jamais
                    // annoncé : on retire son repère de début (sinon une UI l'afficherait,
                    // et un repère jamais atteint bloquait l'annonce de la fin de file).
                    let before = self.pending_marks.len();
                    self.pending_marks.retain(|m| m.index != index);
                    if self.pending_marks.len() != before {
                        let mut tl = self.timeline.lock().unwrap_or_else(|p| p.into_inner());
                        tl.marks.retain(|m| m.index != index);
                    }
                    let path = queue.get(index).cloned().unwrap_or_default();
                    let _ = self.ev_tx.send(Event::TrackFailed { index, path, error });
                }
                PipeEvent::EndOfQueue { at_frame } => self.end_at_frame = Some(at_frame),
            }
        }
    }

    /// Annonce les débuts de morceaux et la fin de file au moment où on les **entend**.
    fn announce(&mut self) {
        let (_, played) = self.played();
        while let Some(m) = self.pending_marks.first() {
            if m.at_frame > played {
                break;
            }
            let m = self.pending_marks.remove(0);
            let path = self
                .pipe
                .as_ref()
                .and_then(|p| p.queue().get(m.index).cloned())
                .unwrap_or_default();
            let _ = self.ev_tx.send(Event::TrackStarted {
                index: m.index,
                path,
                duration_secs: m.duration_secs,
            });
        }
        if let Some(f) = self.end_at_frame
            && played >= f
            && self.pending_marks.is_empty()
            && self.state == PlayState::Playing
        {
            self.end_at_frame = None;
            let _ = self.ev_tx.send(Event::EndOfQueue);
            self.set_state(PlayState::Stopped);
            self.pause_stream_at = Some(Instant::now() + PAUSE_STREAM_DELAY);
        }
    }

    /// Crée un ring buffer neuf, le remplit, puis le confie au callback.
    fn start_epoch(&mut self) {
        let Some(out) = self.out.as_mut() else { return };
        let cap =
            ((RING_SECS * f64::from(out.fmt.rate)) as usize).max(1024) * out.fmt.channels.max(1);
        let (mut prod, cons) = rtrb::RingBuffer::new(cap);
        self.epoch = self.epoch.wrapping_add(1);
        self.pending_marks.clear();
        self.end_at_frame = None;
        {
            let mut tl = self.timeline.lock().unwrap_or_else(|p| p.into_inner());
            tl.epoch = self.epoch;
            tl.rate = out.fmt.rate;
            tl.marks.clear();
        }
        if let Some(pipe) = self.pipe.as_mut() {
            let mut ev = std::mem::take(&mut self.events);
            pipe.fill(cap, &mut ev);
            let (pushed, _) = prod.push_partial_slice(pipe.pending());
            let n = pushed.len();
            pipe.consume(n);
            self.events = ev;
            self.shared
                .expect_data
                .store(!pipe.is_finished(), Ordering::Relaxed);
        }
        if out
            .swap_epoch(Epoch {
                id: self.epoch,
                cons,
            })
            .is_err()
        {
            let _ = self
                .ev_tx
                .send(Event::DeviceError("impossible de changer de tampon".into()));
        }
        self.producer = Some(prod);
        self.absorb_events();
        self.pause_stream_at = None;
        if self.state != PlayState::Paused
            && let Some(o) = self.out.as_mut()
            && let Err(e) = o.play()
        {
            let _ = self.ev_tx.send(Event::DeviceError(e.to_string()));
        }
    }

    fn seek(&mut self, secs: f64) {
        let t0 = Instant::now();
        let Some((index, _)) = self.heard() else {
            return;
        };
        self.jump(index, secs);
        self.skip_reannounce(index);
        let pos = self.heard().map_or(secs, |h| h.1);
        let latency_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let _ = self.ev_tx.send(Event::Seeked {
            position_secs: pos,
            latency_ms,
        });
    }

    /// Repart du morceau `index` à `secs` (seek, suivant, précédent).
    fn jump(&mut self, index: usize, secs: f64) {
        let Some(pipe) = self.pipe.as_mut() else {
            return;
        };
        if index >= pipe.queue().len() {
            self.stop();
            let _ = self.ev_tx.send(Event::EndOfQueue);
            return;
        }
        let mut ev = std::mem::take(&mut self.events);
        pipe.restart_at(index, secs, &mut ev);
        self.events = ev;
        self.start_epoch();
        if self.state == PlayState::Stopped {
            self.set_state(PlayState::Playing);
        }
    }

    fn pause(&mut self) {
        if self.state == PlayState::Playing {
            self.shared.paused.store(true, Ordering::Relaxed);
            self.set_state(PlayState::Paused);
            self.pause_stream_at = Some(Instant::now() + PAUSE_STREAM_DELAY);
        }
    }

    fn resume(&mut self) {
        if self.state == PlayState::Paused {
            self.pause_stream_at = None;
            if let Some(o) = self.out.as_mut()
                && let Err(e) = o.play()
            {
                let _ = self.ev_tx.send(Event::DeviceError(e.to_string()));
            }
            self.shared.paused.store(false, Ordering::Relaxed);
            self.set_state(PlayState::Playing);
        }
    }

    fn stop(&mut self) {
        self.pipe = None;
        self.producer = None;
        self.shared.expect_data.store(false, Ordering::Relaxed);
        self.shared.paused.store(false, Ordering::Relaxed);
        // Un tampon vide remplace l'ancien : silence immédiat.
        if let Some(out) = self.out.as_mut() {
            let (_, cons) = rtrb::RingBuffer::new(1);
            self.epoch = self.epoch.wrapping_add(1);
            let _ = out.swap_epoch(Epoch {
                id: self.epoch,
                cons,
            });
        }
        {
            let mut tl = self.timeline.lock().unwrap_or_else(|p| p.into_inner());
            tl.epoch = self.epoch;
            tl.marks.clear();
        }
        self.pending_marks.clear();
        self.end_at_frame = None;
        self.set_state(PlayState::Stopped);
        self.pause_stream_at = Some(Instant::now() + PAUSE_STREAM_DELAY);
    }

    fn set_state(&mut self, s: PlayState) {
        self.state = s;
        let mut tl = self.timeline.lock().unwrap_or_else(|p| p.into_inner());
        tl.state = Some(s);
    }

    fn open_device(&mut self) -> bool {
        let tx = self.cmd_tx.clone();
        let on_error = move |e: cpal::Error| {
            // Ce callback d'erreur n'est pas temps réel : on peut y envoyer un message.
            let fatal = matches!(
                e.kind(),
                cpal::ErrorKind::DeviceNotAvailable
                    | cpal::ErrorKind::StreamInvalidated
                    | cpal::ErrorKind::DeviceChanged
            );
            let _ = tx.send(Command::StreamError {
                fatal,
                message: e.to_string(),
            });
        };
        match Output::open(
            self.preferred_device.as_deref(),
            self.shared.clone(),
            on_error,
        ) {
            Ok(out) => {
                let _ = self.ev_tx.send(Event::DeviceOpened {
                    name: out.name.clone(),
                    rate: out.fmt.rate,
                    channels: out.fmt.channels,
                    period_frames: out.period_frames,
                });
                let mut tl = self.timeline.lock().unwrap_or_else(|p| p.into_inner());
                tl.device = Some(out.name.clone());
                tl.rate = out.fmt.rate;
                drop(tl);
                self.out = Some(out);
                true
            }
            Err(e) => {
                let _ = self.ev_tx.send(Event::DeviceError(e.to_string()));
                false
            }
        }
    }

    /// Rouvre le périphérique (débranché, changé, ou choisi par l'utilisateur) et reprend la
    /// lecture **là où on l'entendait**, au nouveau format si besoin.
    fn reopen_device(&mut self) {
        let heard = self.heard();
        self.out = None;
        self.producer = None;
        if !self.open_device() {
            return;
        }
        let Some(fmt) = self.out.as_ref().map(|o| o.fmt) else {
            return;
        };
        if let (Some(pipe), Some((index, pos))) = (self.pipe.as_mut(), heard) {
            let mut ev = std::mem::take(&mut self.events);
            pipe.reconfigure(fmt, index, pos, &mut ev);
            self.events = ev;
            self.start_epoch();
            self.skip_reannounce(index);
        }
    }

    /// Après un seek ou un changement de périphérique, le morceau en cours continue : on ne
    /// ré-annonce pas son « début » (sinon une UI compterait une écoute de trop).
    fn skip_reannounce(&mut self, index: usize) {
        if self.pending_marks.first().is_some_and(|m| m.index == index) {
            self.pending_marks.remove(0);
        }
    }
}
