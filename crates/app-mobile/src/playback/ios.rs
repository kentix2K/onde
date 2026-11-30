//! Lecture sur iPhone par `AVQueuePlayer` (AVFoundation), écran verrouillé et commandes
//! externes par MediaPlayer, cycle de vie de l'app par les notifications de UIKit.
//!
//! Tout se passe sur le **thread principal** (celui de Slint) : les notifications sont
//! livrées sur la file principale (`NSOperationQueue::mainQueue`) et les commandes externes
//! y arrivent aussi. Les rappels n'ont donc qu'à repasser l'événement à l'appli.

use std::path::Path;
use std::ptr::NonNull;

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2_av_foundation::{
    AVPlayerItem, AVPlayerItemDidPlayToEndTimeNotification,
    AVPlayerItemFailedToPlayToEndTimeNotification, AVQueuePlayer,
};
use objc2_avf_audio::{
    AVAudioSession, AVAudioSessionCategoryPlayback, AVAudioSessionInterruptionNotification,
    AVAudioSessionRouteChangeNotification,
};
use objc2_core_media::CMTime;
use objc2_foundation::{
    NSDictionary, NSNotification, NSNotificationCenter, NSNotificationName, NSNumber,
    NSObjectProtocol, NSOperationQueue, NSString, NSURL,
};
use objc2_media_player::{
    MPChangePlaybackPositionCommandEvent, MPMediaItemPropertyAlbumTitle, MPMediaItemPropertyArtist,
    MPMediaItemPropertyPlaybackDuration, MPMediaItemPropertyTitle, MPNowPlayingInfoCenter,
    MPNowPlayingInfoPropertyElapsedPlaybackTime, MPNowPlayingInfoPropertyPlaybackRate,
    MPRemoteCommand, MPRemoteCommandCenter, MPRemoteCommandEvent, MPRemoteCommandHandlerStatus,
};
use objc2_ui_kit::{
    UIApplicationDidEnterBackgroundNotification, UIApplicationWillEnterForegroundNotification,
};

use super::{EventSink, NowPlaying, PlaybackEvent, Remote, RemoteSink};

pub struct Playback {
    player: Retained<AVQueuePlayer>,
    current: Option<Retained<AVPlayerItem>>,
    next: Option<Retained<AVPlayerItem>>,
    session_active: bool,
    mtm: MainThreadMarker,
    // Gardés en vie tant que l'appli tourne (sinon le système oublie les abonnements).
    _observers: Vec<Retained<ProtocolObject<dyn NSObjectProtocol>>>,
    _targets: Vec<Retained<AnyObject>>,
}

fn item_for(path: &Path, mtm: MainThreadMarker) -> Retained<AVPlayerItem> {
    let s = NSString::from_str(&path.to_string_lossy());
    let url = NSURL::fileURLWithPath(&s);
    // SAFETY : URL de fichier valide, appel sur le thread principal (marqueur `mtm`).
    unsafe { AVPlayerItem::playerItemWithURL(&url, mtm) }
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
            session_active: false,
            mtm,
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

    pub fn load(&mut self, current: &Path, next: Option<&Path>) {
        self.activate_session();
        let cur = item_for(current, self.mtm);
        let nxt = next.map(|p| item_for(p, self.mtm));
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

    pub fn set_next(&mut self, next: Option<&Path>) {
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
            if let Some(p) = next {
                let item = item_for(p, self.mtm);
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
            let rate = NSNumber::numberWithDouble(if i.playing { 1.0 } else { 0.0 });
            let keys: [&NSString; 6] = [
                MPMediaItemPropertyTitle,
                MPMediaItemPropertyArtist,
                MPMediaItemPropertyAlbumTitle,
                MPMediaItemPropertyPlaybackDuration,
                MPNowPlayingInfoPropertyElapsedPlaybackTime,
                MPNowPlayingInfoPropertyPlaybackRate,
            ];
            let values: [&AnyObject; 6] = [&title, &artist, &album, &duration, &elapsed, &rate];
            let dict = NSDictionary::from_slices(&keys, &values);
            center.setNowPlayingInfo(Some(&dict));
        }
    }
}
