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
    AVPlayerItemFailedToPlayToEndTimeErrorKey, AVPlayerItemFailedToPlayToEndTimeNotification,
    AVPlayerItemPlaybackStalledNotification, AVPlayerItemStatus, AVPlayerStatus, AVQueuePlayer,
};
use objc2_avf_audio::{
    AVAudioSession, AVAudioSessionCategoryPlayback, AVAudioSessionInterruptionNotification,
    AVAudioSessionInterruptionOptionKey, AVAudioSessionInterruptionOptions,
    AVAudioSessionInterruptionType, AVAudioSessionInterruptionTypeKey,
    AVAudioSessionMediaServicesWereResetNotification, AVAudioSessionRouteChangeNotification,
    AVAudioSessionRouteChangeReason, AVAudioSessionRouteChangeReasonKey,
};
use objc2_core_media::{CMTime, kCMTimeInvalid};
use objc2_foundation::{
    NSDictionary, NSError, NSNotification, NSNotificationCenter, NSNotificationName, NSNumber,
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
use crate::diag;

pub struct Playback {
    player: Retained<AVQueuePlayer>,
    current: Option<Retained<AVPlayerItem>>,
    /// Morceau suivant **effectivement** placé dans la file du lecteur système.
    next: Option<Retained<AVPlayerItem>>,
    next_path: Option<PathBuf>,
    /// Morceau suivant voulu par l'appli. Il peut attendre que le lecteur système et l'appli
    /// soient d'accord sur le morceau en cours (voir [`Playback::apply_next`]).
    wanted_next: Option<(PathBuf, f64)>,
    /// Durées (secondes, d'après la bibliothèque) du morceau en cours et du suivant.
    current_secs: f64,
    next_secs: f64,
    category_set: bool,
    mtm: MainThreadMarker,
    /// Vitesse de lecture (1.0 = normale).
    speed: f32,
    /// Pochettes prêtes pour l'écran verrouillé : celle du morceau en cours et celle du
    /// suivant (préparée à l'avance), la plus récemment utilisée en dernier.
    artwork: RefCell<Vec<(PathBuf, Retained<MPMediaItemArtwork>)>>,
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
            // SAFETY : clé statique d'AVFoundation.
            let key: &NSString = unsafe { AVPlayerItemFailedToPlayToEndTimeErrorKey };
            let why = n
                .userInfo()
                .and_then(|i| i.objectForKey(key.as_ref()))
                .and_then(|o| o.downcast_ref::<NSError>().map(error_text));
            diag::log(format!(
                "élément en erreur pendant la lecture : {}",
                why.as_deref().unwrap_or("?")
            ));
            on_event(PlaybackEvent::ItemEnded { item, failed: true });
        }));
        // Lecture bloquée (données pas prêtes) : rare pour des fichiers locaux, à surveiller.
        // SAFETY : constante globale d'AVFoundation.
        observers.push(observe(
            unsafe { AVPlayerItemPlaybackStalledNotification },
            |_| diag::log("lecture bloquée (stalled)"),
        ));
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
        // Interruptions (appel, alarme, Siri) : le système met en pause et coupe notre session ;
        // à la fin, il indique s'il faut reprendre.
        // SAFETY : constantes globales d'AVFAudio.
        if let Some(n) = unsafe { AVAudioSessionInterruptionNotification } {
            observers.push(observe(n, move |note| {
                // SAFETY : clés statiques d'AVFAudio.
                let (tk, ok) = unsafe {
                    (
                        AVAudioSessionInterruptionTypeKey,
                        AVAudioSessionInterruptionOptionKey,
                    )
                };
                let kind = uint_in(note, tk);
                let opts = uint_in(note, ok).unwrap_or(0);
                if kind == Some(AVAudioSessionInterruptionType::Ended.0) {
                    let resume = opts & AVAudioSessionInterruptionOptions::ShouldResume.bits() != 0;
                    diag::log(format!("fin d'interruption (reprendre : {resume})"));
                    on_event(PlaybackEvent::InterruptionEnded { resume });
                } else {
                    diag::log("interruption (appel, alarme, Siri...)");
                    on_event(PlaybackEvent::Interrupted);
                }
            }));
        }
        // Changement de sortie audio : seul « l'ancienne sortie a disparu » (casque débranché)
        // met la lecture en pause ; les autres (nouveau casque, réveil...) ne changent rien.
        if let Some(n) = unsafe { AVAudioSessionRouteChangeNotification } {
            observers.push(observe(n, move |note| {
                // SAFETY : clé statique d'AVFAudio.
                let reason = uint_in(note, unsafe { AVAudioSessionRouteChangeReasonKey });
                diag::log(format!("changement de sortie audio (raison {reason:?})"));
                if reason == Some(AVAudioSessionRouteChangeReason::OldDeviceUnavailable.0) {
                    on_event(PlaybackEvent::RouteLost);
                }
            }));
        }
        // Redémarrage du service audio du système (rare) : tous les lecteurs sont morts.
        if let Some(n) = unsafe { AVAudioSessionMediaServicesWereResetNotification } {
            observers.push(observe(n, move |_| {
                diag::log("service audio du système redémarré");
                on_event(PlaybackEvent::ServiceReset)
            }));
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
            next_path: None,
            wanted_next: None,
            current_secs: 0.0,
            next_secs: 0.0,
            category_set: false,
            mtm,
            speed: 1.0,
            artwork: RefCell::new(Vec::new()),
            _observers: observers,
            _targets: targets,
        })
    }

    /// Session audio « lecture » : le son continue écran verrouillé et en arrière-plan.
    /// Demandée seulement au moment de lire (sinon, ouvrir onde couperait la musique d'une
    /// autre app), mais **à chaque** lecture : pendant une longue pause, le système ou une
    /// autre app (vidéo, appel...) a pu nous la retirer, et sans elle `play()` reste muet.
    /// La redemander quand on l'a déjà ne coûte rien.
    fn activate_session(&mut self) {
        // SAFETY : API standard d'AVAudioSession.
        unsafe {
            let session = AVAudioSession::sharedInstance();
            if !self.category_set
                && let Some(cat) = AVAudioSessionCategoryPlayback
            {
                match session.setCategory_error(cat) {
                    Ok(()) => self.category_set = true,
                    Err(e) => diag::log(format!("catégorie audio refusée : {}", error_text(&e))),
                }
            }
            if let Err(e) = session.setActive_error(true) {
                diag::log(format!("session audio refusée : {}", error_text(&e)));
            }
        }
    }

    /// Le lecteur peut-il reprendre là où il en était ? Faux s'il est en erreur, si son
    /// élément l'est, ou s'il n'a plus l'élément attendu (file vidée par le système).
    pub fn healthy(&self) -> bool {
        // SAFETY : lectures simples sur le thread principal.
        unsafe {
            if self.player.status() == AVPlayerStatus::Failed {
                diag::log(format!(
                    "lecteur en erreur : {}",
                    self.player.error().map_or("?".into(), |e| error_text(&e))
                ));
                return false;
            }
            match (self.player.currentItem(), &self.current) {
                (Some(a), Some(b)) if Retained::as_ptr(&a) == Retained::as_ptr(b) => {
                    if a.status() == AVPlayerItemStatus::Failed {
                        diag::log(format!(
                            "élément en erreur : {}",
                            a.error().map_or("?".into(), |e| error_text(&e))
                        ));
                        return false;
                    }
                    true
                }
                (None, _) => {
                    diag::log("le lecteur n'a plus de morceau");
                    false
                }
                _ => {
                    diag::log("le lecteur joue un autre élément que celui attendu");
                    false
                }
            }
        }
    }

    /// Le morceau que l'appli croit en cours est-il bien dans la file du lecteur système, et
    /// lisible ? (Un élément illisible est retiré de la file par le système, sans prévenir.)
    pub fn current_alive(&self) -> bool {
        let Some(cur) = &self.current else {
            return false;
        };
        // SAFETY : lectures simples sur le thread principal.
        unsafe {
            self.player.status() != AVPlayerStatus::Failed
                && cur.status() != AVPlayerItemStatus::Failed
                && self.player.items().containsObject(cur)
        }
    }

    /// Repart d'un lecteur neuf (l'ancien est en erreur ou ne répond plus). L'appli recharge
    /// ensuite le morceau avec `load`.
    pub fn reset(&mut self) {
        // SAFETY : thread principal ; l'ancien lecteur est vidé puis libéré.
        unsafe {
            self.player.pause();
            self.player.removeAllItems();
            self.player = AVQueuePlayer::new(self.mtm);
            self.player.setDefaultRate(self.speed);
        }
        self.current = None;
        self.next = None;
        self.next_path = None;
        self.wanted_next = None;
        self.category_set = false;
        diag::log("lecteur recréé");
    }

    /// Pochette prête pour l'écran verrouillé. Le fichier n'est lu et décodé qu'une fois
    /// (deux pochettes gardées : morceau en cours et suivant).
    fn artwork_for(&self, path: &Path) -> Option<Retained<MPMediaItemArtwork>> {
        let mut cache = self.artwork.borrow_mut();
        if let Some(i) = cache.iter().position(|(p, _)| p == path) {
            let hit = cache.remove(i);
            let art = hit.1.clone();
            cache.push(hit);
            return Some(art);
        }
        let ns = NSString::from_str(&path.to_string_lossy());
        let img = UIImage::imageWithContentsOfFile(&ns)?;
        // Décodage fait maintenant (et non au moment où l'écran verrouillé l'affiche).
        let img = img.imageByPreparingForDisplay().unwrap_or(img);
        // SAFETY : initialiseur standard de MPMediaItemArtwork avec une image valide.
        let art: Retained<MPMediaItemArtwork> =
            unsafe { msg_send![MPMediaItemArtwork::alloc(), initWithImage: &*img] };
        if cache.len() >= 2 {
            cache.remove(0);
        }
        cache.push((path.to_path_buf(), art.clone()));
        Some(art)
    }

    /// Prépare à l'avance la pochette du morceau suivant : au changement de morceau, l'écran
    /// verrouillé n'attend plus la lecture ni le décodage de l'image.
    pub fn preload_artwork(&self, path: Option<&Path>) {
        if let Some(p) = path {
            let _ = self.artwork_for(p);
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
        diag::log(format!(
            "chargement {} (suivant : {})",
            diag::name(current.0),
            next.map_or("aucun".into(), |(p, _)| diag::name(p))
        ));
        // SAFETY : manipulation de la file du lecteur sur le thread principal (la file vient
        // d'être vidée : les deux insertions sont toujours acceptées).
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
        self.next_path = next.map(|(p, _)| p.to_path_buf());
        self.wanted_next = next.map(|(p, s)| (p.to_path_buf(), s));
    }

    /// Morceau à lire après celui en cours. Retenu, puis placé dans la file du lecteur
    /// système dès que c'est possible ([`Playback::apply_next`]).
    pub fn set_next(&mut self, next: Option<Entry<'_>>) {
        self.wanted_next = next.map(|(p, s)| (p.to_path_buf(), s));
        self.apply_next();
    }

    /// Met la file du lecteur système en accord avec le morceau suivant voulu.
    ///
    /// Le lecteur système et l'appli ne changent pas de morceau au même instant : la
    /// notification de fin arrive avant ou après que le lecteur soit passé au suivant. La
    /// seule question sûre est donc « notre morceau en cours est-il encore dans sa file ? ».
    /// - oui (qu'il joue déjà ou qu'il attende encore son tour) : on place le suivant juste
    ///   après lui ;
    /// - non (le lecteur l'a déjà fini, la notification n'est pas encore traitée) : on attend ;
    ///   [`Playback::item_ended`] rappelle cette fonction.
    ///
    /// Ancienne version (cause du bug « la lecture s'arrête à la fin d'un morceau ») : on
    /// exigeait que le morceau en cours soit **celui qui joue**. Quand l'appli traitait la fin
    /// avant que le lecteur ait changé de morceau, le suivant n'était jamais placé, et la
    /// lecture s'arrêtait au morceau d'après.
    fn apply_next(&mut self) {
        let Some(cur) = self.current.clone() else {
            return;
        };
        // SAFETY : manipulation de la file du lecteur sur le thread principal. Chaque
        // insertion est vérifiée par `canInsertItem:afterItem:` (sinon exception Objective-C).
        unsafe {
            let items = self.player.items();
            if !items.containsObject(&cur) {
                diag::log("suivant mis en attente (le lecteur a déjà fini le morceau en cours)");
                return;
            }
            let want = self.wanted_next.clone();
            if let Some(n) = &self.next
                && self.next_path.as_deref() == want.as_ref().map(|(p, _)| p.as_path())
                && items.containsObject(n)
            {
                return; // déjà en place
            }
            if let Some(old) = self.next.take()
                && items.containsObject(&old)
            {
                self.player.removeItem(&old);
            }
            self.next_path = None;
            let Some((p, secs)) = want else {
                return;
            };
            let item = item_for(&p, self.mtm);
            set_end(&item, secs, self.speed);
            if self.player.canInsertItem_afterItem(&item, Some(&cur)) {
                self.player.insertItem_afterItem(&item, Some(&cur));
                self.next = Some(item);
                self.next_path = Some(p);
                self.next_secs = secs;
            } else {
                diag::log(format!("insertion de {} refusée", diag::name(&p)));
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
        // Le « suivant voulu » était le morceau qui commence : l'appli va donner le nouveau.
        self.next_path = None;
        self.wanted_next = None;
        diag::log(format!(
            "fin d'élément{} ; suivant dans la file : {}",
            if failed { " (en erreur)" } else { "" },
            if self.current.is_some() { "oui" } else { "non" }
        ));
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

    /// Diagnostic : état du lecteur système en une ligne.
    pub fn describe(&self) -> String {
        // SAFETY : lectures simples sur le thread principal.
        unsafe {
            format!(
                "vitesse {:.2}, {} élément(s) dans la file, en cours attendu : {}",
                self.player.rate(),
                self.player.items().count(),
                if self.current_alive() { "oui" } else { "non" }
            )
        }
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
            // grand quand on la touche.
            let art = i.artwork.and_then(|p| self.artwork_for(p));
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
            if let Some(art) = art.as_ref() {
                keys.push(MPMediaItemPropertyArtwork);
                values.push(art);
            }
            let dict = NSDictionary::from_slices(&keys, &values);
            center.setNowPlayingInfo(Some(&dict));
        }
    }
}

/// Entier d'une notification (`userInfo[clé]`), s'il y est.
fn uint_in(note: &NSNotification, key: Option<&NSString>) -> Option<usize> {
    let info = note.userInfo()?;
    let v = info.objectForKey(key?.as_ref())?;
    Some(v.downcast_ref::<NSNumber>()?.unsignedIntegerValue())
}

/// Erreur d'Apple en texte (domaine, code, description) pour le journal.
fn error_text(e: &NSError) -> String {
    format!("{} {} ({})", e.domain(), e.code(), e.localizedDescription())
}
