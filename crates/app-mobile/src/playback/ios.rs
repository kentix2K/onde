//! Lecture sur iPhone par `AVQueuePlayer` (AVFoundation), écran verrouillé et commandes
//! externes par MediaPlayer, cycle de vie de l'app par les notifications de UIKit.
//!
//! Tout se passe sur le **thread principal** (celui de Slint) : les notifications sont
//! livrées sur la file principale (`NSOperationQueue::mainQueue`) et les commandes externes
//! y arrivent aussi. Les rappels n'ont donc qu'à repasser l'événement à l'appli.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AllocAnyThread, MainThreadMarker, msg_send};
use objc2_av_foundation::{
    AVAudioTimePitchAlgorithmVarispeed, AVPlayerItem, AVPlayerItemDidPlayToEndTimeNotification,
    AVPlayerItemFailedToPlayToEndTimeNotification, AVQueuePlayer,
};
use objc2_avf_audio::{
    AVAudioSession, AVAudioSessionCategoryPlayback, AVAudioSessionInterruptionNotification,
    AVAudioSessionRouteChangeNotification,
};
use objc2_core_media::{CMTime, kCMTimeInvalid};
use objc2_foundation::{
    NSDictionary, NSNotification, NSNotificationCenter, NSNotificationName, NSNumber,
    NSObjectProtocol, NSOperationQueue, NSString, NSURL,
};
use objc2_media_player::{
    MPChangePlaybackPositionCommandEvent, MPMediaItemArtwork, MPMediaItemPropertyAlbumTitle,
    MPMediaItemPropertyArtist, MPMediaItemPropertyArtwork, MPMediaItemPropertyPlaybackDuration,
    MPMediaItemPropertyTitle, MPNowPlayingInfoCenter, MPNowPlayingInfoPropertyElapsedPlaybackTime,
    MPNowPlayingInfoPropertyPlaybackRate, MPRemoteCommand, MPRemoteCommandCenter,
    MPRemoteCommandEvent, MPRemoteCommandHandlerStatus,
};
use objc2_ui_kit::{
    UIApplicationDidEnterBackgroundNotification, UIApplicationWillEnterForegroundNotification,
    UIImage,
};

use super::{Entry, EventSink, NowPlaying, PlaybackEvent, Remote, RemoteSink};

pub struct Playback {
    player: Retained<AVQueuePlayer>,
    current: Option<Retained<AVPlayerItem>>,
    next: Option<Retained<AVPlayerItem>>,
    /// Durées (secondes, d'après la bibliothèque) du morceau en cours et du suivant.
    current_secs: f64,
    next_secs: f64,
    session_active: bool,
    mtm: MainThreadMarker,
    /// Vitesse de lecture (1.0 = normale).
    speed: f32,
    /// Dernière pochette donnée à l'écran verrouillé (pour ne pas relire le fichier à chaque
    /// mise à jour).
    artwork: RefCell<Option<(PathBuf, Retained<MPMediaItemArtwork>)>>,
    // Gardés en vie tant que l'appli tourne (sinon le système oublie les abonnements).
    _observers: Vec<Retained<ProtocolObject<dyn NSObjectProtocol>>>,
    _targets: Vec<Retained<AnyObject>>,
}

fn item_for(path: &Path, mtm: MainThreadMarker) -> Retained<AVPlayerItem> {
    let s = NSString::from_str(&path.to_string_lossy());
    let url = NSURL::fileURLWithPath(&s);
    // SAFETY : URL de fichier valide, appel sur le thread principal (marqueur `mtm`).
    unsafe {
        let item = AVPlayerItem::playerItemWithURL(&url, mtm);
        // « Varispeed » : quand la vitesse change, la hauteur suit (effet nightcore /
        // daycore), comme un disque qui tourne plus ou moins vite. Sans effet à vitesse 1.
        if let Some(algo) = AVAudioTimePitchAlgorithmVarispeed {
            item.setAudioTimePitchAlgorithm(algo);
        }
        item
    }
}

/// Fin de lecture imposée à un élément. À vitesse modifiée, le lecteur système ne s'arrête
/// plus quand le son est fini : il continue jusqu'à la durée annoncée par l'en-tête du
/// fichier, parfois bien trop longue (fichiers téléchargés par morceaux), d'où un compteur
/// qui dépasse la fin et un enchaînement très en retard. On lui donne donc la vraie durée,
/// celle mesurée par la bibliothèque. À vitesse normale on ne touche à rien.
fn set_end(item: &AVPlayerItem, secs: f64, speed: f32) {
    let forced = (speed - 1.0).abs() > 0.001 && secs > 0.5;
    // SAFETY : temps valide (secondes finies) ou constante « pas de fin imposée » de
    // CoreMedia ; appel sur le thread principal.
    unsafe {
        item.setForwardPlaybackEndTime(if forced {
            CMTime::with_seconds(secs, 1000)
        } else {
            kCMTimeInvalid
        });
    }
}

/// Abonnement à une notification, livrée sur la file principale.
fn observe(
    name: &NSNotificationName,
    on: impl Fn(&NSNotification) + 'static,
) -> Retained<ProtocolObject<dyn NSObjectProtocol>> {
    let block = RcBlock::new(move |n: NonNull<NSNotification>| {
        // SAFETY : le centre de notifications passe une notification valide pendant l'appel.
        on(unsafe { n.as_ref() });
    });
    let center = NSNotificationCenter::defaultCenter();
    let queue = NSOperationQueue::mainQueue();
    // SAFETY : nom de notification statique valide ; le bloc est copié par le système.
    unsafe {
        center.addObserverForName_object_queue_usingBlock(Some(name), None, Some(&queue), &block)
    }
}

/// Branche une commande de l'écran verrouillé / du casque.
fn on_command(
    cmd: &MPRemoteCommand,
    handler: impl Fn(&MPRemoteCommandEvent) + 'static,
) -> Retained<AnyObject> {
    let block = RcBlock::new(move |e: NonNull<MPRemoteCommandEvent>| {
        // SAFETY : l'événement est valide pendant l'appel.
        handler(unsafe { e.as_ref() });
        MPRemoteCommandHandlerStatus::Success
    });
    // SAFETY : appel standard de MediaPlayer, sur le thread principal.
    unsafe {
        cmd.setEnabled(true);
        cmd.addTargetWithHandler(&block)
    }
}

impl Playback {
    pub fn new(on_event: EventSink, on_remote: RemoteSink) -> Option<Playback> {
        let mtm = MainThreadMarker::new()?;
        // SAFETY : création d'un lecteur sur le thread principal.
        let player = unsafe { AVQueuePlayer::new(mtm) };

        let mut observers = Vec::new();
        // Fin d'un morceau (normale ou en erreur) : on transmet l'adresse de l'élément.
        // SAFETY : constantes globales d'AVFoundation.
        let (ended, failed) = unsafe {
            (
                AVPlayerItemDidPlayToEndTimeNotification,
                AVPlayerItemFailedToPlayToEndTimeNotification,
            )
        };
        observers.push(observe(ended, move |n| {
            let item = n.object().map_or(0, |o| Retained::as_ptr(&o) as usize);
            on_event(PlaybackEvent::ItemEnded {
                item,
                failed: false,
            });
        }));
        observers.push(observe(failed, move |n| {
            let item = n.object().map_or(0, |o| Retained::as_ptr(&o) as usize);
            on_event(PlaybackEvent::ItemEnded { item, failed: true });
        }));
        // Premier plan / arrière-plan : l'appli arrête tout timer en arrière-plan.
        // SAFETY : constantes globales de UIKit.
        let (bg, fg) = unsafe {
            (
                UIApplicationDidEnterBackgroundNotification,
                UIApplicationWillEnterForegroundNotification,
            )
        };
        observers.push(observe(bg, move |_| {
            on_event(PlaybackEvent::Foreground(false))
        }));
        observers.push(observe(fg, move |_| {
            on_event(PlaybackEvent::Foreground(true))
        }));
        // Interruptions (appel, alarme) et casque débranché : le système met en pause.
        // SAFETY : constantes globales d'AVFAudio.
        if let Some(n) = unsafe { AVAudioSessionInterruptionNotification } {
            observers.push(observe(n, move |_| on_event(PlaybackEvent::Interrupted)));
        }
        if let Some(n) = unsafe { AVAudioSessionRouteChangeNotification } {
            observers.push(observe(n, move |_| on_event(PlaybackEvent::Interrupted)));
        }

        // Commandes externes (écran verrouillé, Centre de contrôle, casque, CarPlay).
        // SAFETY : objet partagé de MediaPlayer, thread principal.
        let center = unsafe { MPRemoteCommandCenter::sharedCommandCenter() };
        let mut targets = Vec::new();
        // SAFETY : accesseurs simples de MPRemoteCommandCenter.
        unsafe {
            targets.push(on_command(&center.playCommand(), move |_| {
                on_remote(Remote::Play)
            }));
            targets.push(on_command(&center.pauseCommand(), move |_| {
                on_remote(Remote::Pause)
            }));
            targets.push(on_command(&center.togglePlayPauseCommand(), move |_| {
                on_remote(Remote::Toggle)
            }));
            targets.push(on_command(&center.nextTrackCommand(), move |_| {
                on_remote(Remote::Next)
            }));
            targets.push(on_command(&center.previousTrackCommand(), move |_| {
                on_remote(Remote::Previous)
            }));
            targets.push(on_command(
                &center.changePlaybackPositionCommand(),
                move |e| {
                    // SAFETY : cette commande ne transmet que des
                    // `MPChangePlaybackPositionCommandEvent` (documentation d'Apple).
                    let e = &*(e as *const MPRemoteCommandEvent
                        as *const MPChangePlaybackPositionCommandEvent);
                    on_remote(Remote::Seek(e.positionTime()));
                },
            ));
        }

        Some(Playback {
            player,
            current: None,
            next: None,
            current_secs: 0.0,
            next_secs: 0.0,
            session_active: false,
            mtm,
            speed: 1.0,
            artwork: RefCell::new(None),
            _observers: observers,
            _targets: targets,
        })
    }

    /// Session audio « lecture » : le son continue écran verrouillé et en arrière-plan.
    /// Activée seulement à la première lecture (sinon, ouvrir onde couperait la musique
    /// d'une autre app).
    fn activate_session(&mut self) {
        if self.session_active {
            return;
        }
        // SAFETY : API standard d'AVAudioSession.
        unsafe {
            let session = AVAudioSession::sharedInstance();
            if let Some(cat) = AVAudioSessionCategoryPlayback {
                let _ = session.setCategory_error(cat);
            }
            self.session_active = session.setActive_error(true).is_ok();
        }
    }

    pub fn load(&mut self, current: Entry<'_>, next: Option<Entry<'_>>) {
        self.activate_session();
        let cur = item_for(current.0, self.mtm);
        set_end(&cur, current.1, self.speed);
        let nxt = next.map(|(p, secs)| {
            let item = item_for(p, self.mtm);
            set_end(&item, secs, self.speed);
            item
        });
        self.current_secs = current.1;
        self.next_secs = next.map_or(0.0, |(_, s)| s);
        // SAFETY : manipulation de la file du lecteur sur le thread principal.
        unsafe {
            self.player.removeAllItems();
            self.player.insertItem_afterItem(&cur, None);
            if let Some(n) = &nxt {
                self.player.insertItem_afterItem(n, Some(&cur));
            }
            self.player.play();
        }
        self.current = Some(cur);
        self.next = nxt;
    }

    pub fn set_next(&mut self, next: Option<Entry<'_>>) {
        // SAFETY : manipulation de la file du lecteur sur le thread principal.
        unsafe {
            // Le lecteur système a pu passer au morceau suivant sans que l'appli l'ait encore
            // appris (notification de fin en attente). Dans ce cas on ne touche à rien :
            // retirer « le suivant » couperait le morceau qui joue, et insérer « après » un
            // élément sorti de la file lève une exception Objective-C qui ferme l'app.
            // L'appli rappellera `set_next` dès qu'elle aura traité la notification.
            let playing = self.player.currentItem();
            let in_step = match (&playing, &self.current) {
                (Some(a), Some(b)) => Retained::as_ptr(a) == Retained::as_ptr(b),
                _ => false,
            };
            if !in_step {
                return;
            }
            if let Some(old) = self.next.take() {
                self.player.removeItem(&old);
            }
            if let Some((p, secs)) = next {
                let item = item_for(p, self.mtm);
                set_end(&item, secs, self.speed);
                self.next_secs = secs;
                self.player
                    .insertItem_afterItem(&item, self.current.as_deref());
                self.next = Some(item);
            }
        }
    }

    /// Fin d'un élément : le lecteur système est déjà passé au suivant s'il y en avait un.
    pub fn item_ended(&mut self, item: usize, failed: bool) -> Option<PlaybackEvent> {
        let cur = self.current.as_ref()?;
        if Retained::as_ptr(cur) as usize != item {
            return None; // ancien élément (file remplacée entre-temps)
        }
        self.current = self.next.take();
        self.current_secs = self.next_secs;
        Some(match (&self.current, failed) {
            (Some(_), false) => PlaybackEvent::Advanced,
            (Some(_), true) => PlaybackEvent::Failed("lecture impossible".into()),
            (None, _) => PlaybackEvent::Ended,
        })
    }

    pub fn play(&mut self) {
        self.activate_session();
        // SAFETY : thread principal.
        unsafe { self.player.play() }
    }

    /// Vitesse de lecture, hauteur comprise (1.0 = normale). `defaultRate` est la vitesse que
    /// prend `play()` ; si un morceau joue déjà, on la change tout de suite.
    pub fn set_speed(&mut self, speed: f32) {
        self.speed = speed.clamp(0.5, 2.0);
        if let Some(item) = &self.current {
            set_end(item, self.current_secs, self.speed);
        }
        if let Some(item) = &self.next {
            set_end(item, self.next_secs, self.speed);
        }
        // SAFETY : thread principal.
        unsafe {
            self.player.setDefaultRate(self.speed);
            if self.player.rate() > 0.0 {
                self.player.setRate(self.speed);
            }
        }
    }

    pub fn pause(&mut self) {
        // SAFETY : thread principal.
        unsafe { self.player.pause() }
    }

    pub fn seek(&mut self, secs: f64) {
        // SAFETY : temps valide (secondes finies, échelle 1000).
        unsafe {
            self.player
                .seekToTime(CMTime::with_seconds(secs.max(0.0), 1000));
        }
    }

    pub fn position(&self) -> f64 {
        // SAFETY : lecture d'une valeur sur le thread principal.
        let t = unsafe { self.player.currentTime().seconds() };
        if t.is_finite() { t.max(0.0) } else { 0.0 }
    }

    pub fn is_playing(&self) -> Option<bool> {
        // SAFETY : lecture d'une valeur sur le thread principal.
        Some(unsafe { self.player.rate() } > 0.0)
    }

    /// Écran verrouillé : titre, artiste, durée, position et vitesse. Le système extrapole la
    /// position tout seul : on ne met à jour qu'aux changements (morceau, pause, seek).
    pub fn now_playing(&self, info: Option<NowPlaying<'_>>) {
        // SAFETY : objet partagé de MediaPlayer ; clés statiques ; valeurs NSString / NSNumber.
        unsafe {
            let center = MPNowPlayingInfoCenter::defaultCenter();
            let Some(i) = info else {
                center.setNowPlayingInfo(None);
                return;
            };
            let title = NSString::from_str(i.title);
            let artist = NSString::from_str(i.artist);
            let album = NSString::from_str(i.album);
            let duration = NSNumber::numberWithDouble(i.duration);
            let elapsed = NSNumber::numberWithDouble(i.elapsed);
            let rate = NSNumber::numberWithDouble(if i.playing {
                f64::from(self.speed)
            } else {
                0.0
            });
            // Pochette : iOS l'affiche en petit dans le lecteur de l'écran verrouillé, et en
            // grand quand on la touche. L'image n'est relue que si le fichier change.
            let mut cached = self.artwork.borrow_mut();
            match i.artwork {
                Some(p) if cached.as_ref().is_some_and(|(q, _)| q == p) => {}
                Some(p) => {
                    let ns = NSString::from_str(&p.to_string_lossy());
                    *cached = UIImage::imageWithContentsOfFile(&ns).map(|img| {
                        let art: Retained<MPMediaItemArtwork> =
                            msg_send![MPMediaItemArtwork::alloc(), initWithImage: &*img];
                        (p.to_path_buf(), art)
                    });
                }
                None => *cached = None,
            }
            let mut keys: Vec<&NSString> = vec![
                MPMediaItemPropertyTitle,
                MPMediaItemPropertyArtist,
                MPMediaItemPropertyAlbumTitle,
                MPMediaItemPropertyPlaybackDuration,
                MPNowPlayingInfoPropertyElapsedPlaybackTime,
                MPNowPlayingInfoPropertyPlaybackRate,
            ];
            let mut values: Vec<&AnyObject> =
                vec![&title, &artist, &album, &duration, &elapsed, &rate];
            if let Some((_, art)) = cached.as_ref() {
                keys.push(MPMediaItemPropertyArtwork);
                values.push(art);
            }
            let dict = NSDictionary::from_slices(&keys, &values);
            center.setNowPlayingInfo(Some(&dict));
        }
    }
}
