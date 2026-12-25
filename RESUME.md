# RESUME.md — reprendre le projet `onde`

Document de passation : **tout ce qu'il faut savoir pour reprendre onde** (PC Windows et iPhone)
sans relire l'historique des conversations. À lire avec `CLAUDE.md` (règles de travail, auto-chargé),
`PROMPT.md` (cahier des charges d'origine), `PERF.md` (toutes les mesures) et `DEPENDENCIES.md`
(chaque crate, sa version épinglée et pourquoi).

---

## 1. Le projet en bref

**onde** est un lecteur de musique **hors ligne**, écrit **en Rust**, dont la priorité absolue est
l'efficacité (RAM, CPU, batterie, démarrage, fluidité). Deux applis partagent le même cœur :

| Appli | Plateforme | Interface | Lecture audio |
|---|---|---|---|
| `onde` (bureau) | Windows 11 (Linux : doit compiler, pas encore testé) | Slint 1.19, **rendu logiciel** | moteur maison `onde-audio` (symphonia + cpal) |
| `onde-mobile` | iPhone (iOS 17+), testé dans une fenêtre sur PC | Slint 1.19, **rendu Skia/Metal** | `AVQueuePlayer` d'Apple (décodage matériel) |

Fonctions : bibliothèque (scan incrémental, recherche floue tolérante aux fautes), albums / artistes,
playlists (M3U8), favoris, écoutes, récemment ajoutés, multi-sélection et glisser-déposer, égaliseur
10 bandes (PC), import des titres / pochettes / playlists de l'appli **eSound**, et **synchronisation
PC ↔ iPhone** par câble USB ou par le Wi-Fi de la maison.

### L'utilisateur
- Débute en Rust (à l'aise en C) : **expliquer les choix importants en 2-3 phrases, en français**.
  Tout est en français (commentaires, docs, messages, interface) ; identifiants de code en anglais.
- Windows 11, i5-12600KF, écran 400 Hz, **clavier AZERTY**, **iPhone 15 Pro**, pas de Mac.
- PC **en Ethernet seulement** (pas de carte Wi-Fi) sur le réseau de l'**école des Mines de
  Saint-Étienne** (10.163.x.x/16, portail captif, appareils probablement isolés entre eux) → la synchro
  utilisée en pratique est **par câble USB**.
- Sa musique : l'appli **eSound** (`%APPDATA%\eSound Music`), fichiers `tracks\<id>.mp4` (AAC, MP4
  fragmenté) **sans aucun tag**, ~3 600 fichiers dont 1 513 doublons. **Lecture seule : ne jamais rien
  écrire dans ce dossier.** Ses données onde : `%APPDATA%\onde` (ne pas toucher sans raison).
- Il utilise l'appli : la version compilée est `target\release\onde.exe` (s'il l'a ouverte, l'exe est
  verrouillé : le renommer suffit pour recompiler à côté, puis lui dire de relancer).

---

## 2. Règles et décisions qui ne sont pas dans le code

Règles complètes : `CLAUDE.md`. Les décisions prises **avec l'utilisateur** :

| Sujet | Décision | Pourquoi / conséquence |
|---|---|---|
| UI bureau | Slint + **rendu logiciel seul** (phase 0) | mesuré : 0 frame perdue à 144 Hz, quelques-unes à 400 Hz en plein écran ; pas de C++ |
| Opus | `symphonia-opus` (pur Rust, jeune) | enregistré en `Tier::Fallback`, vérifié contre libopus (92 dB) |
| Dépendances C/C++ | **interdites sans accord** | seule exception acceptée : **Skia pour iOS** (rendu Slint Metal) |
| Réseau | « zéro réseau » **assoupli pour le réseau local uniquement** (synchro) | jamais Internet, jamais de télémétrie ; pas de TLS (demanderait du C) |
| Version téléphone | iPhone d'abord, **Slint + Skia**, compilation **dans le cloud** (GitHub Actions macOS), installation par **Sideloadly** + Apple ID gratuit (réinstaller tous les 7 jours) | l'utilisateur n'a pas de Mac |
| Synchro | miroir PC → iPhone (un morceau retiré du PC disparaît du téléphone) ; musique + noms + pochettes + playlists ; **favoris et écoutes dans les deux sens** ; à l'ouverture de l'app ; **câble USB** (réseau de l'école) | voir §6 |
| eSound | noms retrouvés dans sa base SQLite, doublons masqués (jamais supprimés), playlists importées **une seule fois** | voir §5 |

---

## 3. Architecture

### 3.1 Les crates (`crates/`)

```
                ┌──────────────┐        ┌────────────────┐
                │ app-desktop  │        │  app-mobile    │   ← seules à dépendre de Slint / de l'OS
                │ (binaire     │        │ (binaire       │
                │  `onde`)     │        │  `onde-mobile`)│
                └──┬───┬───┬───┘        └──┬───┬───┬─────┘
       onde-audio ─┘   │   └── onde-sync ──┘   │   └── objc2-* (iOS : AVFoundation, MediaPlayer, UIKit)
                       │                        │
             onde-appdata (persist, userdata, pathindex)
                       │
        onde-import (SQLite pur Rust, eSound) ── onde-library (index, scan, recherche, pochettes)
                                                      │
                                                 onde-core (file, playlists, favoris, M3U8)
```

| Crate | Rôle | Fichiers clés |
|---|---|---|
| `core` (`onde-core`) | logique pure, **zéro dépendance** : file d'attente (aléatoire Fisher-Yates réversible, répétition), playlists, favoris, compteur d'écoutes, M3U8 | `queue.rs`, `playlist.rs`, `m3u.rs` |
| `audio` (`onde-audio`) | moteur de lecture PC : décodage symphonia, rééchantillonnage rubato, ring buffer rtrb, sortie cpal, gapless, seek, égaliseur | `engine.rs`, `pipeline.rs`, `output.rs`, `decode.rs`, `resample.rs`, `eq.rs` |
| `library` (`onde-library`) | index compact (rkyv), scan incrémental parallèle (lofty), tris précalculés, recherche (nucleo + vocabulaire pour les fautes), miniatures de pochettes, **métadonnées externes** (`overlay.rs`) | `index.rs`, `scan.rs`, `search.rs`, `covers.rs`, `store.rs`, `overlay.rs` |
| `import` (`onde-import`) | **lecteur SQLite en pur Rust** (lecture seule), interprétation de la base eSound, conversion en overlay pour le scan | `sqlite.rs`, `esound.rs`, `external.rs` |
| `appdata` (`onde-appdata`) | partagé PC/téléphone : écritures de fichiers en arrière-plan (`persist`), sauvegarde playlists/favoris/écoutes (`userdata`), chemin → morceau (`pathindex`) | |
| `sync` (`onde-sync`) | synchro PC ↔ téléphone : protocole, serveur (PC), client (téléphone), liste des morceaux, **client usbmux** (câble USB via le service d'Apple) | `wire.rs`, `server.rs`, `client.rs`, `manifest.rs`, `userdata.rs`, `usbmux.rs` |
| `cli` (`onde-cli`) | outil en ligne de commande : lecture, sondage de fichiers, **mesures** du moteur et de la bibliothèque | `main.rs`, `libcmd.rs` |
| `app-desktop` (`onde`) | appli Windows | voir 3.3 |
| `app-mobile` (`onde-mobile`) | appli iPhone (et fenêtre de test sur PC) | voir 3.4 |

### 3.2 Principes transverses (à respecter partout)
- **Le thread UI ne fait jamais d'I/O, de décodage ni de recherche.** Les autres threads repassent
  leurs résultats par `app::post(|app| ...)` (= `slint::invoke_from_event_loop`). L'état de l'appli vit
  dans un `thread_local! APP` accessible par `with_app(|a| ...)`.
- **Aucune boucle de polling.** Canaux bloquants, `accept`/`read` bloquants, timers à un coup.
  Exceptions documentées : le moteur audio se réveille quand le tampon tombe à 70 % (~8 fois/s,
  seulement en lecture) ; le PC réessaie d'ouvrir le tunnel USB toutes les 3 s **seulement pendant
  qu'un iPhone est branché**.
- **Les morceaux sont identifiés par leur chemin**, jamais par leur `TrackId` (= position dans l'index,
  change à chaque rescan). `PathIndex` fait le lien (empreinte FNV-1a 64 bits **vérifiée**).
- **Les fichiers de l'utilisateur sont sacrés** : jamais écrits, déplacés ni supprimés. Seuls les
  fichiers qu'onde a lui-même copiés sur le téléphone peuvent être supprimés (miroir).
- **Écritures atomiques** (fichier `.tmp` puis `rename`) par le thread `persist` ; `persist::flush()`
  à la fermeture.
- Callback audio temps réel : aucune allocation, aucun verrou, aucun appel système, aucun log.

### 3.3 Appli de bureau (`crates/app-desktop`)
- `ui/app.slint` : toute l'interface (barre latérale, listes virtualisées, grille d'albums, lecteur,
  égaliseur, vue « iPhone »), dans le langage visuel de l'iPhone (voir **9 nonies**) : jetons dans
  `ui/theme.slint`, composants dans `ui/widgets.slint`, icônes dans `ui/icons.slint`. Le thème suit le
  mode clair / sombre et l'accent de Windows (`src/theme_watch.rs`).
- `src/app.rs` : état + toutes les actions (vues, sélection, lecture, playlists, favoris, écoutes,
  synchro). `src/models.rs` : modèles Slint qui lisent l'index **sans copie** (`TracksModel` avec
  sélection et `TrackState` favori/écoutes indexé par `TrackId`). `src/workers.rs` : threads de scan
  et de recherche. `src/covers_ui.rs` : chargement des miniatures hors thread UI + cache plafonné.
  `src/sync_host.rs` : serveur de synchro (Wi-Fi) + détection des iPhone branchés (USB).
  `src/settings.rs` : volume, égaliseur. `src/bench.rs` : protocole de mesure. `src/platform.rs` :
  appels Win32 (priorité des threads, délestage de la mémoire quand la fenêtre est réduite).
- Lecture : `onde_core::PlayQueue` décide de l'ordre ; le moteur ne reçoit que le morceau courant et le
  suivant (`Command::Load`), puis `SetUpcoming` à chaque `TrackStarted` → gapless conservé.
- Icône de l'exe : `assets/onde.res` (généré par `tools/make-icon`) lié par `build.rs` (MSVC).

### 3.4 Appli iPhone (`crates/app-mobile`)
- `ui/` : interface « Obsidienne » (voir **9 undecies**) : `mobile.slint` (composition), `theme.slint`
  (couleurs et mesures), `state.slint` (globaux d'état), `components/`, `screens/`. Trois onglets
  (Accueil / Recherche / Bibliothèque), mini-lecteur, « Lecture en cours » avec les paroles dessous,
  file d'attente, Réglages (roue dentée de l'Accueil). 393 × 852 points (iPhone 15 Pro). Gestes : 9 quater.
- `src/app/nav.rs` : navigation. `src/app/queue_view.rs` : file d'attente. `src/app/home.rs`,
  `library_view.rs`, `search_view.rs`, `src/browse.rs` : écrans et leur thread de calcul.
  `src/collections.rs` : lignes et cartes « collection » (favoris, playlists, albums, artistes, dossiers).
  `src/art.rs` : images calculées. `src/waveform.rs` + `crates/waveform` : forme d'onde.
  `src/relocate.rs` : données retrouvées après une mise à jour. `src/platform.rs` : haptique, doigt posé.
- `src/playback/` : même interface sur deux plateformes.
  - `ios.rs` : `AVQueuePlayer` (le système décode, l'app ne se réveille qu'en fin de morceau),
    `AVAudioSession` « playback » (lecture écran verrouillé, activée à la première lecture),
    `MPRemoteCommandCenter` + `MPNowPlayingInfoCenter` (écran verrouillé, casque), notifications UIKit
    premier plan / arrière-plan (aucun timer en arrière-plan), interruptions (appel, casque débranché).
  - `desktop.rs` : `onde-audio`, pour la fenêtre de test sur PC.
- `src/phone_sync.rs` : synchro (USB et Wi-Fi). `src/paths.rs` : musique copiée à la main dans
  `$HOME/Documents` (visible dans l'app Fichiers), données dans `$HOME/Library/Application Support/onde`,
  musique synchronisée dans `.../onde/music` **exclue de la sauvegarde iCloud**.
- Empaquetage : `ios/Info.plist` (fond audio, partage de fichiers, réseau local, scène
  `SlintWindowSceneDelegate`), icônes 120/180 px, `ios/build-ipa.sh` (macOS) → `onde.ipa` **non signé**.
- Bindings Apple en pur Rust : `objc2` 0.6.5, `objc2-*` 0.3.2, `block2` 0.6.2. `cargo check/clippy
  --target aarch64-apple-ios` marchent sous Windows ; **l'édition de liens exige le SDK d'Apple → CI**.

---

## 4. Données et formats

### PC (`%APPDATA%\onde`, ou `ONDE_DATA_DIR`)
| Fichier | Contenu |
|---|---|
| `roots.txt` | dossiers de musique ajoutés, un par ligne |
| `library.bin` | index (snapshot rkyv, en-tête `ONDELIB\0` + version) — un cache : reconstruit par scan s'il est illisible. **Incrémenter `FORMAT_VERSION` si la structure change.** |
| `covers/<clé>_{64,256}.jpg` | miniatures |
| `settings.txt` | `volume=`, `eq_enabled=`, `eq_preset=`, `eq_gains=`, `esound_playlists_imported=` |
| `playlists/<id>.m3u8` | une playlist par fichier, M3U8 standard (`#PLAYLIST:` = nom) |
| `favorites.m3u8` | favoris dans l'ordre d'ajout |
| `plays.tsv` | `nombre \t dernière écoute (s Unix) \t chemin` |
| `sync-devices.tsv` | téléphones associés en Wi-Fi : `nom \t jeton` |
| `lyrics/<clé>.lrc` | paroles synchronisées (format LRC), clé = FNV-1a du chemin du morceau (comme la synchro) ; `lyrics/_etat.tsv` = ce que `tools/fetch-lyrics.py` a déjà demandé |

### iPhone (`Library/Application Support/onde`)
Même chose (`library.bin`, `covers/`, `playlists/`, `favorites.m3u8`) + `music/` (fichiers reçus,
`<clé>.<ext>`, `covers/<clé>.jpg`, `lyrics/<clé>.lrc`, `manifest.tsv` = dernière liste reçue, qui donne
titres et artistes au scan), `sync.txt` (adresse, jeton, nom du PC, dernière synchro), `sync-pending.txt` (favoris et
écoutes à envoyer au PC), `plays.tsv` (écoutes faites sur le téléphone : carrousel « Écoutés récemment »),
`library-view.txt` (vue et tris de l'onglet Bibliothèque), `recent-searches.txt` (« Récents » de la
Recherche, un chemin par ligne), `waves.bin` (formes d'onde déjà calculées). `appearance.txt` n'est plus lu.

---

## 5. eSound (source de la musique de l'utilisateur)
- Base : `eSound Music\sql-data\esound_main.db` (SQLite, journal `delete`, pages de 4 Ko). Lue par
  `onde-import::sqlite` (B-arbres, débordement, affinité REAL), **jamais écrite**.
- Fichier → morceau : le nom du fichier est la clé `songs.id`, sinon `source_id` (souvent un identifiant
  YouTube), sinon `provider_id`. Artistes : `song_authors` → `authors` (sans le suffixe « - Topic »).
  Album : `releases` (rare : 69 morceaux sur 2 081). Pochette : `thumbs\<clé>_l.jpg`. Playlists :
  `collections` (types 0-2, `user_created` ou `is_saved`) + `collection_items`.
- Vidéos YouTube (`provider_type = 0`) : « Artiste - Titre (Official Audio) » est découpé.
- **Doublons** : eSound garde souvent 2 fichiers par morceau (id eSound + id YouTube) → 1 513 copies
  masquées par `Overlay::hide` (le premier fichier non vide par ordre alphabétique est gardé ; les
  playlists/favoris qui visaient la copie sont redirigés). Il reste 37 couples « même titre, même
  artiste » : deux entrées différentes chez eSound, gardées.
- Métadonnées externes (`onde-library::overlay`) : appliquées au scan **seulement aux fichiers sans
  titre dans leurs tags** (indicateur `EXTERNAL_META`) ; sans album → regroupés par artiste.
- Résultat chez l'utilisateur : 2 109 morceaux, 13 playlists ; lecture de la base en ~40 ms.

---

## 6. Synchronisation PC ↔ iPhone (`crates/sync`)

**Protocole** (`wire.rs`) : en-tête texte `VERBE longueur\n` puis la charge utile ; réponses `OK n` /
`ERR n`. Tout est borné (en-tête 256 o, charge 64 Mo). Verbes : `HELLO` (version, jeton → nom du PC,
autorisé ?), `PAIR` (code → jeton), `MANIFEST`, `FILE clé offset` (flux avec reprise), `COVER clé`,
`USERDATA` (changements du téléphone → état du PC), `LYRICS` (liste `clé taille` des paroles du PC),
`LYRIC clé` (un fichier `.lrc`), `BYE`. Un PC plus ancien répond `ERR` à `LYRICS` : le téléphone ne touche
alors pas à ses paroles. **Le téléphone pose toujours les questions,
le PC répond**, quel que soit celui qui a ouvert la connexion.

**Liste des morceaux** (`manifest.rs`) : TSV `onde-manifest 1`, une ligne par morceau (clé, extension,
taille, date, durée, piste, disque, année, pochette, titre, artiste, album, artiste de l'album).
Clé = FNV-1a 64 bits du chemin **sur le PC**. Construite hors du thread UI par `manifest::build`.

**Favoris / écoutes / playlists** (`userdata.rs`) : le téléphone envoie ses changements depuis la
dernière synchro (`fav+`/`fav-`/`play`) ; le PC les applique puis renvoie l'état de référence (tous ses
favoris et playlists, en clés). **Le PC est la référence.**

**Par câble USB** (le mode utilisé) — `usbmux.rs` :
- Le service d'Apple (« Apple Mobile Device Service », installé avec iTunes ; présent et démarré chez
  l'utilisateur) écoute sur `127.0.0.1:27015`. Messages : en-tête 16 octets petit-boutiste (longueur,
  version 1, type 8, étiquette) + plist XML. `Listen` → événements `Attached`/`Detached` (lecture
  bloquante) ; `Connect` (DeviceID, `PortNumber` **octets inversés**) → tunnel TCP vers l'iPhone.
- Le PC ouvre le tunnel vers `127.0.0.1:47381` de l'iPhone (l'app y écoute, boucle locale seulement),
  puis sert la connexion avec `Service::serve(stream, trusted)` : une connexion USB est **de confiance**
  (pas de code ni de jeton : l'iPhone a déjà fait « Faire confiance à cet ordinateur »).
- Le téléphone synchronise (`client::sync_conn`) puis **garde la connexion ouverte** (0 trafic).
  Changement sur le PC (bibliothèque, favoris, playlists) → `SyncHost::kick_usb` ferme la connexion →
  le PC la rouvre → resynchro. Changement sur le téléphone (favori, écoute) → `App::kick_usb`, même effet.
- Validé contre le **vrai** service d'Apple (abonnement accepté, iPhone vu). Bout en bout testé sur PC
  avec `ONDE_USB_DIRECT=127.0.0.1:47381` (connexion directe à la place du tunnel). Linux (usbmuxd en
  socket Unix) non pris en charge.

**Par le Wi-Fi** : le PC écoute sur le port 47380 (seulement si un téléphone est associé ou pendant un
appairage). Appairage : code à 6 chiffres affiché par le PC (5 min, 5 essais) → jeton de 256 bits
(`getrandom`). Le téléphone cherche le PC à la dernière adresse connue, à l'adresse tapée, et parcourt
le /24 **seulement sur un réseau `192.168.x.x`** (sur un grand réseau d'école, ce serait un balayage de
ports). **Non chiffré** (sur le réseau local seulement).

**Ce qui est synchronisé et où** : fichiers dans `music/<clé>.<ext>` avec reprise (`.part`), pochettes,
miroir (suppression des seuls fichiers `<clé>.*` gérés par onde), puis `manifest.tsv` → overlay du scan.

---

## 7. Compiler, tester, mesurer

Pré-requis installés sur le PC : rustup / rustc 1.100 (MSVC, édition 2024), VS Build Tools 2022, cibles
`aarch64-apple-ios` et `aarch64-apple-ios-sim`, ffmpeg (outil de dev seulement), `gh` (connecté au
compte GitHub `kentix2K`), Python (scripts annexes). Dans Git Bash : `export PATH="$USERPROFILE/.cargo/bin:$PATH"`.

| Quoi | Commande |
|---|---|
| Vérifs avant commit (fmt + clippy -D warnings + tests) | `powershell -ExecutionPolicy Bypass -File check.ps1` |
| Appli PC | `cargo build --release -p onde` → `target\release\onde.exe` |
| Installeur Windows | `cargo build --release -p onde` **puis** `cargo build --release -p onde-setup` → `target\release\onde-setup.exe` (copie : `dist\Onde-<version>-installeur.exe`). Installe pour l'utilisateur sans droits admin dans `%LOCALAPPDATA%\Programs\Onde`, raccourci du menu Démarrer, entrée dans « Applications installées » ; désinstalleur `desinstaller.ps1` qui garde `%APPDATA%\onde`. Essais : `ONDE_SETUP_DIR`, `ONDE_SETUP_MENU`, `ONDE_SETUP_KEY`, `ONDE_SETUP_NO_PROMPT=1` (`tools/setup`) |
| Fenêtre de test « iPhone » sur PC | `cargo build --release -p onde-mobile` puis `ONDE_MOBILE_MUSIC=… ONDE_MOBILE_DATA=… target/release/onde-mobile.exe` |
| Vérif du code iOS sous Windows | `cargo clippy --release --target aarch64-apple-ios -p onde-mobile -- -D warnings` |
| IPA iPhone (cloud) | `gh workflow run ios.yml` → `gh run watch <id>` → `gh run download <id> --name onde-ipa --dir <dossier neuf>` (~3 min ; dernier IPA : `target\ios-latest\onde.ipa`) |
| Installer sur l'iPhone | Sideloadly (iTunes **du site d'Apple**, pas du Store), Apple ID ; sur l'iPhone : mode développeur + « VPN et gestion de l'appareil » → faire confiance |
| Mesures appli PC | `tools/bench-app.sh` (onde-bench, données isolées `target\bench-data`) |
| Mesures moteur audio | `tools/bench-audio.sh` (onde-cli bench) |
| Mesure lecture / fenêtre réduite | `powershell -File tools\ui-test\measure-play.ps1` |
| Test du service USB d'Apple | `cargo run --release -p onde-sync --example usb_probe` |
| Dump de l'import eSound | `cargo run --release -p onde-import --example esound_dump -- "<dossier eSound Music>"` |
| Bibliothèque de test (10k morceaux, 2,6 Go) | `cargo run --release -p gen-test-library -- sources` puis `-- build` → `test-library/` (+ `test-sources/`) |
| Paroles synchronisées (outil de dev, **seul à aller sur Internet**) | `onde-cli lib export --db %APPDATA%\onde\library.bin > target\lyrics-work\tracks.tsv` puis `python tools/fetch-lyrics.py target\lyrics-work\tracks.tsv` (LRCLIB ; ne redemande que les nouveaux morceaux, `--retry` pour les absents) |
| Fixtures audio / SQLite / logo | `tools/make-audio-fixtures.sh`, `python tools/make-sqlite-fixture.py`, `cargo run -p make-icon` |

**Piloter les interfaces sans l'utilisateur** (`tools/ui-test/`) : `shot.ps1` (capture **de la fenêtre
d'onde seulement**, par `PrintWindow` — ne **jamais** capturer l'écran : on capturerait ses fenêtres
privées), `input.ps1` (clics, double-clic, clic droit, Ctrl/Maj+clic, touches, frappe, `digits` par le
pavé numérique à cause de l'AZERTY, glisser), `gesture.ps1` (suite de gestes avec captures bouton
maintenu), `findwin.cs` (trouve la fenêtre). Option `-Proc onde-mobile`.
Pour les tests, utiliser des **données isolées** (`ONDE_DATA_DIR`, `ONDE_MOBILE_DATA`) et, si l'utilisateur
a onde ouvert, une **copie de l'exe sous un autre nom** (sinon les scripts visent sa fenêtre). Les
fenêtres de test s'ouvrent devant lui : faire vite et les fermer.

Variables utiles : `ONDE_DATA_DIR`, `ONDE_BENCH=1`, `--bench-scroll S`, `ONDE_WINDOW_SIZE=LxH`,
`ONDE_SYNC_BIND=127.0.0.1` (Wi-Fi sans pare-feu), `ONDE_USB_DIRECT=127.0.0.1:47381` (USB simulé),
`ONDE_MOBILE_MUSIC`, `ONDE_MOBILE_DATA`, `ONDE_MOBILE_TOUCH=1` (fenêtre de test : la souris fait
défiler les listes comme un doigt, voir 9 quater), `ONDE_MOBILE_SAFE=59,34` (marges du système d'un
iPhone dans la fenêtre de test), `ONDE_MOBILE_MUTE=1` (son coupé).

**Tests** : 65 (`check.ps1`), dont un gapless au bit près, Opus contre libopus, le lecteur SQLite contre le vrai SQLite et contre 200 fichiers corrompus,
et une synchro de bout en bout avec un vrai serveur TCP.

---

## 8. Où on en est (chiffres principaux, détail dans `PERF.md`)

| Mesure (PC, release, bibliothèque 10k) | Résultat | Cible |
|---|---|---|
| Démarrage | 110–130 ms | ≤ 150 ms ✅ |
| RAM au repos / en lecture / fenêtre réduite | 13 / 16 / 8,6 Mo | 25 / 35 / 15 ✅ |
| CPU au repos | 0 % | 0 % ✅ |
| CPU en lecture fenêtre réduite (AAC) | 0,52 % | < 0,5 % ⚠️ (plafond 1 % ✅) |
| Défilement 400 Hz | 1–5 frames perdues / 2 000 ; 0 à 144 Hz | ⚠️ quasi |
| Recherche (p99) / rescan 10k / scan | 3,96 ms / 60 ms / 1 680 fichiers/s | ✅ |
| Binaire `onde.exe` | 15,6 Mo | ≤ 10 Mo ⚠️ (plafond 20 ✅) |
| IPA iPhone | 7,6 Mo (exécutable 14,6 Mo avec Skia) | — |

Phases (PROMPT.md §6) : 0 à 4 **terminées** + iPhone et synchro (hors plan d'origine). Phase 5 et 6
**pas commencées**.

---

## 9. Problèmes rencontrés et solutions (à ne pas redécouvrir)

**Outillage / Windows**
- `cargo new` réécrit la liste des membres du workspace ; un glob sur `tools/*` casse → membres listés
  explicitement dans `Cargo.toml`.
- PowerShell 5.1 lit mal les `.ps1` UTF-8 sans BOM (accents) → BOM sur les scripts.
- Le premier lancement d'un exe neuf est ralenti par Defender (×5-10) → jeter la première mesure.
- `GetProcessTimes` a une granularité de 15,6 ms → mesurer le CPU sur ≥ 30-60 s.
- Un clic posté doit être précédé d'un `WM_MOUSEMOVE` ; une frappe d'un `WM_KEYDOWN`. **AZERTY** : la
  rangée des chiffres sans Maj donne « &é"'(… » → taper les chiffres par le pavé numérique.
- `MainWindowHandle` désigne parfois un menu ou la fenêtre d'IME → `findwin.cs` (plus grande fenêtre).
- Heredoc bash avec certains caractères → erreurs de citation : écrire les scripts dans des fichiers.
- `printf '...\t...'` interprète `\t` (chemin « music app\test-library » cassé) → écrire en Python.
- Le garde-fou de Claude Code refuse `rm -rf` sur un glob ou une variable → chemins littéraux.

**Slint 1.19**
- Rendu logiciel sans `set_rendering_notifier` → `CustomApplicationHandler` (`unstable-winit-030`).
- Code généré avec `unwrap()` → isolé dans `mod generated` avec `#[allow]`.
- Glisser-déposer depuis l'Explorateur : pas via `DropArea` → `on_winit_window_event(DroppedFile)`.
- `DragArea`/`DropArea` existent mais `DataTransfer` n'est pas public en Rust → glisser-déposer interne
  fait main (ligne pressée qui suit la souris, cible calculée dans le `.slint`).
- Les widgets standard prennent la couleur d'accent de Windows et n'exposent pas « en cours de
  glisser » → curseurs maison `Bar`/`VBar` (corrige aussi le bug « la barre revient au départ »).
- Glyphes ⏮ ⏭ ⤮ absents des polices Windows → icônes en tracés SVG.
- Un `Text` étiré doit avoir `preferred-width: 0; min-width: 0` (colonnes alignées).
- Propriété nommée `color` sur un composant hérité de `Rectangle` : interdit (renommée `tint`).
- `ContextMenuArea` = **menu natif Windows** (fenêtre séparée).
- `LineEdit` avec `input-type: number` refusait la saisie simulée → retiré.
- winit appelle `OleInitialize` sur le thread UI : ne jamais y initialiser COM en MTA.

**Audio** (symphonia 0.6 / cpal 0.18)
- `cpal` 0.18 ne démarre plus le flux tout seul → `play()`. `symphonia` 0.6 casse l'API de la 0.5.
- `symphonia-opus` ignore `trim_start/trim_end` et le pré-skip → découpe manuelle dans `TrackDecoder`.
- MP3 / Opus : pré-roll de 100 ms après un seek.
- Gapless avec rééchantillonnage : partager le rééchantillonneur entre morceaux de même fréquence ;
  longueurs calculées en entiers (le flottant donnait +1 trame).
- Fuite mémoire du tampon « staged » (RAM jusqu'à 77 Mo) → compactage dans `fill` + test.
- FLAC avec `min_blocksize ≠ max_blocksize` refusé par symphonia (cas produit par `flacenc`).
- AAC/M4A **pas gapless** (symphonia ignore `elst`) ; HE-AAC non pris en charge (1 fichier eSound).
- Le Realtek de l'utilisateur mixe à 192 kHz : tout est rééchantillonné.

**Bibliothèque / données**
- `TrackId` change à chaque rescan → tout rattacher au chemin.
- Index chemin → morceau en `String` = +2,7 Mo de RAM → empreintes vérifiées (`PathIndex`).
- Albums multi-disques : pochette dans le dossier parent → héritage.
- Recherche « fautes de frappe » à 2,2 s sur 100k → index de vocabulaire + distance OSA sur la pile.
- rkyv choisi contre redb (chargement 0,8 ms contre 17 ms à 10k). `bincode` est mort, `jwalk` archivé.
- SQLite range `1.0` comme l'entier `1` dans une colonne REAL → appliquer l'affinité.
- eSound : doublons de fichiers, artistes « - Topic », titres YouTube « Artiste - Titre (Audio) ».

**iPhone / synchro**
- Pas de Mac : compilation sur GitHub Actions (`macos-15`, dépôt **privé** `kentix2K/onde`). Le jeton
  `gh` a dû recevoir le droit `workflow` (`gh auth refresh -s workflow`, connexion par code d'appareil).
- iOS 27 exige le cycle de vie par scènes → `UIApplicationSceneManifest` + `SlintWindowSceneDelegate`.
- Réseau de l'école : isolation probable, /16 trop grand à parcourir → **USB** ; pas de balayage hors
  `192.168.x.x`.
- Une connexion USB inactive ne doit pas expirer (pas de délai de lecture côté PC pour les connexions
  de confiance), sinon resynchro toutes les minutes.
- Le PC ne doit pas refermer la connexion USB pendant l'échange `USERDATA` (pas de `kick_usb` dans
  `sync_exchange`).

---

## 9 bis. Ajouts depuis la rédaction (fin novembre – 1er décembre 2026)
- **eSound, second passage de doublons** : même titre + même artiste + durée à 3 s près → un seul gardé.
- **iPhone** : clavier refermé (`blur := FocusScope`, `clear-focus()` sur `accepted`) ; écoute USB recréée après suspension (plus de boucle serrée) ; `set_next` ne touche plus la file d'`AVQueuePlayer` si le système a déjà avancé ; `onde-crash.log` dans Documents (panic hook) ; version affichée dans l'onglet Synchro (`ONDE_BUILD`, posée par `build-ipa.sh`).
- **État conservé** : aléatoire / répétition (PC : `settings.txt` ; iPhone : `player.txt`), dernier morceau et position sur iPhone (`session.txt`, reprise en pause).
- **Vitesse nightcore / daycore** (0,70 à 1,40, hauteur liée) : PC = `Command::SetSpeed`, le pipeline présente au rééchantillonneur une fréquence « apparente » (`effective_rate`, arrondie à 300 Hz), `Mark::speed` corrige la position ; iPhone = `AVAudioTimePitchAlgorithmVarispeed` + `defaultRate` / `rate`. Réglage : vue Égaliseur (PC), Réglages → Lecture + curseur dans le lecteur (iPhone).
- **Fin de morceau à vitesse modifiée (iPhone)** : signalé par l'utilisateur, le compteur dépassait la durée et l'enchaînement arrivait très tard. Cause supposée (non observable sans Mac) : avec Varispeed, `AVPlayer` s'arrête à la durée annoncée par l'en-tête du fichier au lieu de la fin réelle du son. Parade : `set_end` (`playback/ios.rs`) impose `forwardPlaybackEndTime` = durée de la bibliothèque quand la vitesse ≠ 1 ; position affichée bornée à la durée. Le moteur PC a été vérifié (pas de dépassement à ×0,8 et ×1,25).
- **Reprise après une longue pause (iPhone, 2026-12-05)** : signalé par l'utilisateur, « lecture » restait sans effet après un long moment en pause. Trois causes possibles traitées (aucune observable sans Mac) : session audio retirée par le système (elle est maintenant redemandée à chaque lecture, `activate_session`) ; état de l'appli désaccordé du lecteur (`resync_playing` avant toute commande) ; lecteur vidé ou en erreur (`healthy` / `reset` dans `playback/ios.rs`, `resume_playback` / `check_resumed` / `reload_at` dans `app.rs` : lecteur neuf et morceau rechargé à `last_pos`, avec vérification par un timer à un coup 2 s après la reprise). `AVAudioSessionMediaServicesWereResetNotification` → `PlaybackEvent::ServiceReset`.
- **Pochette de l'écran verrouillé** : celle du morceau suivant est lue et décodée à l'avance (`preload_artwork`, deux pochettes gardées), pour ne rien faire au moment du changement de morceau.
- **CarPlay** : une vraie appli CarPlay (icône sur l'écran de la voiture, parcours de la bibliothèque) exige le droit `com.apple.developer.carplay-audio`, accordé par Apple sur demande à un compte développeur payant ; impossible avec Sideloadly et un Apple ID gratuit. Sans lui, onde apparaît quand même dans l'écran « À l'écoute » de CarPlay (titre, pochette, lecture / pause / suivant / précédent, commandes au volant) grâce à `MPNowPlayingInfoCenter` et `MPRemoteCommandCenter`. Non testé en voiture.
- **Pochette sur l'écran verrouillé** : `MPMediaItemArtwork` (`initWithImage:` par `msg_send!`, la liaison objc2 n'expose que la variante macOS). Le PC envoie des pochettes de **600 px** (`covers::ensure_size`, clé = `cache_key ^ 0x600`).
- Pièges : `git checkout` remet les sources en CRLF (autocrlf) → les scripts d'édition doivent lire en mode texte ; `.gitattributes` force LF pour les `.sh` (un CRLF casse `build-ipa.sh` sur la CI) ; un heredoc bash transforme `\n` en saut de ligne → passer par un fichier de script.

## 9 ter. Paroles synchronisées (5 décembre 2026)
- **Source** : LRCLIB (base libre de paroles calées à la main), interrogée par `tools/fetch-lyrics.py`,
  un outil de développement en Python (bibliothèque standard seulement). **L'appli ne va jamais sur
  Internet** : elle lit les `.lrc` rangés dans `lyrics/`. Envoyé à LRCLIB : titre, artiste, durée.
  Seules les paroles **déjà calées** sont gardées, et seulement si la durée colle à ±2 s (c'est ce qui
  garantit que les temps correspondent à ce fichier). Requêtes une par une, ~80/min.
- L'idée d'origine (faire caler les paroles par Haiku) est impossible : les modèles Claude ne
  reçoivent pas d'audio. Pistes non retenues pour les morceaux absents de LRCLIB : Whisper / WhisperX
  en local (long, moins précis).
- **Code** : `onde-core::lyrics` (lecture LRC, recherche dichotomique de la ligne), `onde-appdata::lyrics`
  (`LyricsPane` : quelle ligne montrer, délai avant la suivante). Les applis ne chargent le fichier
  (hors thread UI) que si les paroles sont **à l'écran** ; un timer **à un coup** sonne au début de la
  ligne suivante (rien en pause, rien fenêtre réduite, rien en arrière-plan sur iPhone).
- **PC** : vue « Paroles » dans la barre latérale. **iPhone** : bouton « Paroles » en haut du lecteur
  plein écran (remplace la pochette). 7 lignes calculées, celle en cours au milieu.
- **Synchro** : les `.lrc` suivent la musique (`LYRICS` / `LYRIC`), miroir compris.
- Résultat chez l'utilisateur : 1 271 morceaux avec paroles sur 2 080 (5,6 Mo).
- **iPhone, balayage d'une ligne vers la droite = « Lire ensuite »** (`SwipeGestureHandler` de Slint,
  seuil 72 px) : le morceau est placé après celui en cours et après les ajouts précédents
  (`App::queue_next_row`, `queued_next`). **Geste refait le 10 décembre : voir 9 quater.**

## 9 quater. Gestes des listes et écran File d'attente (iPhone, 10 décembre 2026)
- **Pourquoi le balayage « n'était pas validé au relâchement » sur le vrai iPhone** (et marchait à
  la souris) : le `Flickable` de Slint (dans `ListView`) garde la priorité sur ses enfants pendant
  les **500 ms** qui suivent l'appui ; dès que le doigt dévie de **10 points à la verticale**, il
  reprend le geste, la ligne reçoit `cancelled` au lieu de `swiped` et la liste défile
  (`i-slint-core/items/flickable.rs`, `DISTANCE_THRESHOLD` / `DURATION_THRESHOLD`). À la souris, le
  `Flickable` ignore les glissers (`mouse-drag-pan-enabled: false`), d'où le test PC trompeur.
  **Reproduire sur PC** : `ONDE_MOBILE_TOUCH=1` (la souris fait défiler comme un doigt).
- **Parade** (`ui/mobile.slint`) : composant maison **`ListView`** (un `Flickable` + repère de
  défilement ; le compilateur virtualise le `for` de tout composant nommé `ListView` qui expose
  `content-y`, `content-height`, `content-width`, `visible-height`, `visible-width`) dont le
  défilement est suspendu pendant un balayage (`Gesture.busy` → `interactive: false`). Au
  relâchement, Slint renvoie un événement de survol : le `Flickable`, qui n'a pas vu le
  relâchement, le prendrait pour la suite de son appui (saut de la liste, ou appui suivant sur
  l'en-tête avalé) → **`GestureShield`**, tout devant dans la fenêtre, absorbe ce seul événement
  et le `Flickable` reçoit une sortie du pointeur qui remet son état à zéro.
- **`SwipeRow`** (ligne balayable réutilisable, sens au choix) : suit le doigt (états Slint avec
  transitions : rattrapage 90 ms, retour élastique 260 ms), résiste passé le seuil, valide au
  relâchement si le chemin ≥ **32 % de la largeur** ou si la vitesse ≥ **500 points/s** (et ≥ 24
  points), retour haptique au franchissement du seuil (`src/platform.rs` :
  `UIImpactFeedbackGenerator` léger ; rien sur PC). `dismiss` : la ligne sort de l'écran (160 ms)
  avant l'action. Un geste fini en moins de 100 ms arrive comme un clic (voir limite) : `SwipeRow`
  le reconnaît à son déplacement.
- **Limite de Slint** : un `Flickable` tactile retient chaque appui **100 ms** avant de le donner à
  ses enfants (`FORWARD_DELAY`, non réglable). La ligne ne peut donc commencer à suivre le doigt
  que 100 ms après l'appui ; elle le rattrape alors en 90 ms. Aucun élément de Slint 1.19 ne permet
  de faire mieux sans retarder aussi le défilement (un `SwipeGestureHandler` autour de la liste
  avale les défilements de moins de 100 ms).
- **Animations et réglages du système** : Slint 1.19 coupe toutes les animations quand le système
  demande moins de mouvement. Sur le PC de l'utilisateur, « Effets d'animation » de Windows est
  **désactivé** : aucune animation d'onde n'y est visible (retour de ligne, interrupteurs...).
  Sur iPhone, le backend ne lit pas ce réglage : les animations jouent toujours.
- **Écran File d'attente** (`QueueScreen`, bouton liste du mini-lecteur et du lecteur plein écran) :
  morceau en cours, puis « À suivre » (liste virtualisée). Toucher une ligne = la lire tout de
  suite ; balayage vers la gauche = retirer ; poignée à droite = déplacer ; « Tout vider » garde
  le morceau en cours (`PlayQueue::clear_upcoming`). Les poignées sont une **bande tactile posée
  devant la liste** (pas dans les lignes) : le déplacement commence dès l'appui, sans les 100 ms
  ni la reprise par le défilement ; près d'un bord, la liste défile (timer de 16 ms actif
  seulement à ce moment-là). Logique : `src/app/queue_view.rs` (sous-module de `app` ; le modèle
  ne garde que les identifiants, écran ouvert, et ne signale que les lignes touchées).
- **Tests de gestes** : `tools/ui-test/gesture.ps1` (appui, glisser en plusieurs temps, captures
  bouton maintenu). Pour voir les animations sur ce PC, il a fallu les forcer le temps d'un essai
  (appel interne `set_motion_preference`, non gardé dans le code) ; `SLINT_SLOW_ANIMATIONS=8` les
  ralentit pour les captures.

## 9 quinquies. Thème « Glace » : socle de l'interface iPhone (décembre 2026)

Refonte visuelle d'après les maquettes `docs/design/` (`glace-accueil-bibliotheque-reglages.png` :
Accueil, Bibliothèque, Réglages ; `explorations-6-themes.png` : « Lecture en cours », thème Glace
tout à droite). Consigne de l'utilisateur : **reproduire les maquettes à l'identique** ; ce qui y
figure sans exister dans onde est **retiré** (pas grisé, pas factice).

**Organisation de `crates/app-mobile/ui/`** (un fichier = une responsabilité, pour travailler à
plusieurs sans toucher les mêmes fichiers) :

| Fichier | Contenu |
|---|---|
| `mobile.slint` | composition seulement : écrans des onglets, barres flottantes, écrans plein cadre, lien entre les propriétés historiques de `MobileWindow` et les globaux d'état ; exporte les globaux vers Rust |
| `theme.slint` | jetons de design : `Palette` (structure, une valeur par thème), `Themes` (les palettes), `Theme` (thème courant + tous les jetons), `Motion` (durées, courbes), `Appearance` (réglages demandés à Rust) |
| `state.slint` | état partagé, par domaine : `Tabs`, `NavState`, `LibraryState`, `PlayerState`, `QueueState`, `SyncUi`, `ToastState` |
| `icons.slint` | `Icons` (tracés 24 × 24) et `Glyph` (`path`, `line` = au trait, `holes`) |
| `types.slint` | lignes des modèles (`TrackRow`, `AlbumCell`...) ; `gesture.slint` : `Gesture` (gestes, haptique) |
| `components/` | `icon` (`Icon`), `glass` (`GlassCard`, `GlassBar`, `Hairline`), `buttons` (`IconButton`, `RoundButton`, `PillButton`, `PrimaryButton`, `TextButton`), `chips` (`Chip`, `SegmentedControl`), `inputs` (`Switch`, `Slider`, `ProgressBar`, `TextField`), `cover` (`Cover`), `cards` (`CollectionCard`, `CollectionGrid`), `lists` (`ListView`, `SwipeRow`, `GestureShield`), `track-item` (`TrackItem`), `screen` (`Screen`, `Overlay`, `ScreenHeader`, `ScrollPage`, `SectionHeader`, `EmptyState`), `navigation` (`TabBar`, `MiniPlayer`), `sheet` (`ActionSheet`, `SheetAction`), `toast` |
| `screens/` | un fichier par écran : `home`, `library`, `playlists`, `search`, `settings`, `track-list` (détail album / playlist / favoris), `now-playing`, `queue` |

- **État** : les écrans lisent les globaux (`PlayerState.title`, `LibraryState.tracks`...) et
  appellent leurs rappels (`PlayerState.toggle-play()`), sans rien faire descendre depuis
  `mobile.slint`. Rust continue de poser les valeurs par les propriétés de `MobileWindow`
  (`ui.set_playing(..)` : chacune est liée dans les deux sens au global) et branche les rappels
  sur les globaux (`main.rs`, `app/queue_view.rs`, `app/nav.rs`). **Un nouvel écran qui a besoin
  de nouvelles données déclare son propre global dans son fichier** (exemple : `HomeState` dans
  `screens/home.slint`), l'exporte dans `mobile.slint` et le remplit par `ui.global::<...>()`
  depuis son module Rust. (Les alias de rappels vers un global sont dépréciés par Slint 1.19 ;
  un type `easing` ne peut pas être exporté vers Rust, d'où `Motion` à part.)
- **Brancher un écran** : hériter de `Screen` (`safe-top`, `bottom-inset`), l'instancier par une
  ligne `if ... : MonEcran { safe-top: ...; bottom-inset: ...; }` dans `mobile.slint`. Écran plein
  cadre : hériter d'`Overlay` (monte du bas ; `dismiss()` le fait redescendre puis émet `closed`).
- **Jetons** : aucune couleur ni taille en dur dans les écrans. Couleurs de Glace **relevées sur
  les maquettes** (fond `#dbe8f9 → #d1dff3`, encre `#0a1128`, accent bleu roi `#0050b0`, bleu marine
  des commandes de lecture `#234a75`, rond du mini-lecteur `#08132f`...). Les surfaces « verre »
  (cartes, pastilles, champs) sont des dégradés **opaques** aux couleurs relevées : une ombre
  portée sous une surface translucide se voit au travers et la grise. Seules les barres
  flottantes sont translucides. Tailles relevées à la règle (1 point = 0,83 pixel de la planche) :
  marge 22, ligne de morceau 67 (pochette 52), pastilles 36, mini-lecteur 70, barre d'onglets 61...
- **Ajouter un thème** : (1) une palette dans `Themes` (`theme.slint`) et une ligne dans
  `Themes.named` ; (2) si son fond est sombre, son nom dans `Prefs::dark_background`
  (`src/appearance.rs`, barre d'état en texte clair) et retirer `UIUserInterfaceStyle` de
  `ios/Info.plist` ; (3) une série d'ambiances dans `art.rs` (`ArtStyle`) pour les pochettes
  calculées, rendue par `Prefs::art_style` ; (4) un sélecteur dans Réglages qui appelle
  `Appearance.set-theme("Nom")`. Le choix est gardé dans `appearance.txt` (dossier de données).
- **Flou** (`backdrop-blur` de Slint 1.19, **Skia seulement**) : uniquement `GlassBar` (barre
  d'onglets, mini-lecteur), piloté par `Theme.glass-blur`. `Theme.blur-supported` est mis à faux
  sur PC (rendu logiciel) ; `Theme.blur-enabled` est le réglage « Verre dépoli » (Réglages, visible
  seulement si le flou est possible). Sans flou : barres opaques, avec ombre ; avec flou : voile
  translucide, sans ombre.
- **Contenu sous les barres** : les listes occupent tout l'écran ; la **dernière ligne** d'une
  liste s'allonge de `bottom-inset` (`TrackItem.last`), pour remonter au-dessus des barres.
- **Navigation** (`src/app/nav.rs`, sorti de `app.rs`) : onglets Accueil, Bibliothèque (contrôle
  segmenté Titres / Albums), Playlists (playlists + favoris), Recherche, Réglages ; vue détail
  (album, playlist, favoris) par-dessus n'importe quel onglet. Un seul modèle de morceaux, rempli
  par `refresh_list` selon l'endroit.
- **Lecture en cours** : comme sur la planche, la barre d'onglets reste visible ; toucher un
  onglet ou glisser l'écran vers le bas le referme. Placés sans déplacer le reste : paroles
  (icône en haut à droite), favori (cœur de la rangée du bas), vitesse (curseur sous les temps).
- **Ligne de morceau** : le « ··· » de la maquette ouvre un menu (`ActionSheet`) : « Lire
  ensuite », « Ajouter aux favoris ». Le balayage vers la droite reste « Lire ensuite ».
- **Pochettes calculées** (`src/art.rs`) pour les albums sans image : ciel, lune pâle, nappes de
  vagues, dans trois ambiances relevées sur les maquettes ; **déterministes** (graine = empreinte
  du titre et de l'artiste de l'album), dessinées par le thread des pochettes (64 px pour une
  ligne, 160 px sinon), rangées dans le cache plafonné de `covers_ui.rs` (6 Mo, dont 1 Mo pour les
  petites). Les lignes de morceaux affichent maintenant la pochette de leur album.
- **Barre d'état** : `platform::prepare_status_bar` donne à winit le style voulu avant la création
  de la fenêtre (crochet d'attributs, feature `unstable-winit-030` sur iOS) ; `Info.plist` impose
  en plus l'apparence claire. Sans cela, le texte suivait le mode clair / sombre du téléphone.
- **Tests** : `ONDE_MOBILE_SAFE=59,34` donne à la fenêtre de test les marges d'un iPhone 15 Pro
  (captures comparables aux maquettes). Planches de comparaison maquette / première passe / après
  correction, à la même échelle : `docs/design/verif-socle-glace/`. Méthode : écran de la maquette
  recadré et ramené à 2 pixels par point, positions lues à la règle, couleurs échantillonnées. Écarts qui ne se voient que sur iPhone : flou, police
  (SF Pro ; Segoe UI dans la fenêtre de test, plus large), barre d'état, haptique, 120 Hz.

## 9 sexies. Écran Réglages et version 0.2.0 (décembre 2026)

Écran refait d'après la 3e maquette de `glace-accueil-bibliotheque-reglages.png`. Les rangées de la
maquette qui correspondent à des fonctions **absentes** d'onde sont retirées (Importer depuis
Fichiers, Lecture sans interruption, Fondu enchaîné, Normaliser le volume, Égaliseur) ; une seule
pastille de thème (Glace, sélectionnée : les autres n'existent pas, voir « Ajouter un thème »).
Planche de comparaison : `docs/design/verif-ecrans-glace/reglages.png`.
- **Fichiers** : `ui/screens/settings.slint` (écran, `SettingsState`, feuille `FoldersSheet`),
  `ui/screens/settings-sync.slint` (sous-page `SyncScreen`, un `Overlay`), `ui/components/settings-parts.slint`
  (`SettingsLinkRow`, `SettingsSwitchRow`, `ThemeChoice`, icônes `SettingsIcons`, couleurs `Swatches`) ;
  Rust : `src/app/settings.rs`, `src/storage.rs`. Dans `mobile.slint` : seulement la feuille et la
  sous-page (posées au-dessus des barres) et l'export de `SettingsState`.
- **Bibliothèque** : « Dossiers de musique » ouvre une feuille qui explique où sont les morceaux
  (reçus du PC, ou copiés dans Fichiers → Sur mon iPhone → onde) ; « Analyser à nouveau » appelle
  `App::start_scan` (texte « En cours… » dans la rangée, toast « Bibliothèque analysée : N morceaux » à
  la fin) ; « Synchroniser avec le PC » ouvre la sous-page qui contient **toute** l'ancienne section
  Synchronisation (mêmes données `SyncUi`, mêmes rappels : rien n'a changé côté Rust).
- **Stockage** : « utilisé » = taille des dossiers de musique et de données d'onde (un dossier dans un autre
  n'est compté qu'une fois) ; la barre le rapporte à la capacité de l'appareil (iOS :
  `NSFileSystemSize` ; PC : repli fixe de 64 Go). Mesuré sur un thread à un coup (`onde-storage`) à
  l'ouverture de l'onglet (`init` de l'écran) et à la fin de chaque scan (donc après une synchro) ; pas de polling.
  Les erreurs de lecture (« Morceau illisible ignoré ») restent visibles dans le sous-titre de la
  feuille « Dossiers de musique » (`NavState.status-text`).
- **Version** : `version` du workspace = **0.2.0** (première version Glace) ; les dépendances par
  chemin (`version = "0.2.0", path = ...`) et `CFBundleShortVersionString` suivent. Pied de page :
  « Onde v0.2 · 100 % hors ligne » (`env!("CARGO_PKG_VERSION")`) ; l'identifiant de build de la CI
  (`ONDE_BUILD`) s'affiche en petit dessous quand il existe.
- **Mesures de la maquette** (points, 1 pt = 0,83 px) : cartes à 20,5 pt des bords (le jeton partagé
  `page-margin` vaut 22), rangée de lien 48, rangée à interrupteur 41,5 (44 ici : zone tactile), icônes
  24 (tracé 22 × 20), chevron à 22 du bord, interrupteur à 8 du bord, pastille de thème 52 × 70,5
  (disque 32,6 dans un anneau de 44,5), carte Stockage 55 (barre de 9 à 35,5 du haut).

## 9 septies. Écrans Accueil, Bibliothèque, Playlists, Recherche (thème Glace, décembre 2026)

Les quatre écrans laissés provisoires par le socle (9 quinquies) sont terminés. Maquette :
`docs/design/glace-accueil-bibliotheque-reglages.png` (Accueil, Bibliothèque) ; Playlists et
Recherche n'en ont pas et reprennent le même langage. Planches de comparaison maquette / capture
à la même échelle : `docs/design/verif-ecrans-glace/`.

**Où est le code** (chaque écran a son fichier `.slint`, son global d'état et son module Rust) :

| Écran | Interface (`ui/`) | Global | Rust (`src/`) |
|---|---|---|---|
| Accueil | `screens/home.slint`, `components/carousel.slint` | `HomeState` | `app/home.rs`, `clock.rs` |
| Bibliothèque | `screens/library.slint` (+ `SortSheet`), `components/alpha-index.slint`, `album-grid.slint`, `group-item.slint`, `eq-bars.slint` | `LibraryUi` | `app/library_view.rs`, `browse.rs` |
| Playlists | `screens/playlists.slint` | — | `app/nav.rs` |
| Recherche | `screens/search.slint` | `SearchState` | `app/search_view.rs`, `workers.rs` |
| Vue détail | `screens/track-list.slint` | `NavState` | `app/nav.rs` (`Detail` : album, artiste, dossier, playlist, favoris, écoutes récentes) |

- **Thread `onde-browse`** (`src/browse.rs`) : tout ce qui parcourt la bibliothèque entière se
  fait là, sur demande (il dort sur son canal, ne garde que la dernière demande) : liste filtrée
  et triée d'une vue, regroupement par artiste ou par dossier, découpage par initiale pour
  l'index A–Z, taille totale, albums arrivés récemment. Rien n'y lit le disque (tailles et dates
  sont dans l'index). Le thread UI garde la dernière liste reçue (4 octets par morceau) pour la
  remettre sans passer par une liste vide au retour d'une vue détail.
- **Accueil** : « Bonjour » de 5 h à 17 h 59, « Bonsoir » sinon, d'après l'**heure locale**
  (`clock.rs` : `NSTimeZone.localTimeZone` sur iPhone, `GetLocalTime` sur Windows, UTC ailleurs) ;
  recalculé à l'arrivée sur l'écran et au retour au premier plan, sans timer. « Écoutés
  récemment » : albums des dernières écoutes. **L'iPhone n'écrivait pas `plays.tsv`** (il notait
  seulement les écoutes à envoyer au PC) : `App::note_play` le fait maintenant à chaque écoute
  comptée. « Ajoutés récemment » : date d'arrivée = date de modification du fichier pour la
  musique synchronisée (la synchro ne recopie pas la date du PC ; elle survit à une
  reconstruction de l'index), date d'ajout à l'index pour les fichiers copiés à la main. Une
  section vide n'est pas affichée. « Tout voir » : derniers morceaux écoutés (vue détail),
  onglet Playlists, Bibliothèque triée par ajout récent. Pochettes des carrousels en 160 px
  (`covers_ui::MEDIUM`, réduites de la miniature de 256 px), rendues quand on quitte l'onglet.
- **Bibliothèque** : sous-titre « X titres · X,X Go sur l'appareil » ; champ qui **filtre** la
  liste (chaque mot doit figurer, sans casse ni accents, dans le titre, l'artiste ou l'album :
  `onde_library::WordFilter` ; l'ordre de la liste est gardé, contrairement à la recherche
  floue de l'onglet Recherche) ; bouton de tri (menu par vue : titres = titre, artiste, album,
  durée, ajout récent ; albums = titre, artiste, ajout récent ; artistes et dossiers = nom,
  nombre de titres) ; vue et tris gardés dans `library-view.txt`.
- **Index A–Z** : affiché seulement sur une liste alphabétique d'au moins 20 éléments ; il
  remplace alors le repère de défilement (`ListView.thumb` / `scrubber`). Les frontières des
  lettres viennent de la même clé que les tris de l'index (`onde_library::collation_key`,
  articles ignorés pour les artistes). Une lettre sans élément mène à la section suivante ; ce
  qui commence par un chiffre ou un signe est avant « A ». C'est une bande tactile devant la
  liste (réponse dès l'appui).
- **Segment « Dossiers »** : affiché seulement si la musique est rangée dans **au moins deux
  dossiers**. La synchro range tout à plat dans `music/<clé>.<ext>` et la liste du PC
  (`manifest.rs`) ne contient pas le dossier d'origine : avec de la musique synchronisée
  seulement (le cas de l'utilisateur), il n'y a rien à regrouper et le segment n'apparaît pas.
  Il apparaît avec des fichiers copiés à la main dans des sous-dossiers (app Fichiers). Pour
  l'avoir avec la synchro, il faudrait ajouter le dossier du PC à la liste (changement du
  protocole, non fait).
- **Égaliseur du morceau en cours** (`eq-bars.slint`) : trois barres qui changent de hauteur
  toutes les 300 ms (`Motion.eq-step`), par un `Timer` et sans interpolation, donc 3 redessins
  par seconde d'un carré de 26 points et non une animation à chaque image (à 250 ms le coût
  frôlait 0,2 % d'un cœur ; à 300 ms : 0,10 %). Il ne tourne que si
  la ligne est à l'écran, la lecture en cours, l'appli au premier plan (`Activity.foreground`)
  et la liste non recouverte par « Lecture en cours » ou la file d'attente. Coût : PERF.md.
- **Recherche** : le thread de recherche renvoie morceaux, albums et artistes
  (`Searcher::search_groups` : même correspondance floue sur les noms, sans la passe « fautes
  de frappe », qui reste propre aux morceaux) ; segments Titres / Albums / Artistes.
- **Retour d'une vue détail** : l'écran d'où l'on vient retrouve sa position (les positions
  des listes vivent dans les globaux ; celle de la liste de morceaux, partagée avec la vue
  détail, est notée à l'ouverture et remise par `App::back`).
- **Retiré faute de fonction** : l'icône réglettes en haut à droite des maquettes Accueil et
  Bibliothèque ; le segment « Dossiers » quand il n'y a qu'un dossier ; l'index A–Z sur une
  liste non alphabétique ; une section d'accueil vide.
- **Lire les planches** : dans la fenêtre de test, un texte est dessiné environ 0,06 em plus
  bas que sur iPhone (Segoe UI n'a pas les mêmes ascendantes que SF Pro) : 1,7 point pour un
  titre de 28, 1 point pour un titre de section. Les largeurs de texte diffèrent aussi.
  Outils de mesure utilisés (non gardés) : recadrage de la maquette à une échelle donnée,
  profil des bandes d'encre d'une zone dans la maquette et dans la capture.
- **Pièges** : `row` est un nom de propriété réservé en Slint (grille) ; les propriétés
  `viewport-*` d'un `Flickable` s'appellent `content-*` en 1.19 ; la carte d'`ActionSheet`
  calcule sa position une fois, à sa création : ses lignes doivent être déclarées une à une,
  pas par un `for` (sinon elle déborde en bas) ; `cargo fmt` peut convertir en LF un fichier
  CRLF auquel on a ajouté des lignes LF (diff de tout le fichier : le remettre en CRLF).

## 9 octies. Lecture : corrections de la phase 1 et journal de diagnostic (décembre 2026)

**Bug 1 — la lecture s'arrête en fin de morceau (iPhone).** Cause : `set_next` (`src/playback/ios.rs`)
ne mettait le morceau suivant dans l'`AVQueuePlayer` que si `currentItem` était encore le morceau
courant. Quand l'appli traitait la notification de fin avant que le lecteur ait avancé, le suivant
n'était jamais ajouté et la lecture s'arrêtait un morceau plus loin. Correction : `apply_next`
réconcilie la file du lecteur avec `items()` + `canInsertItem:afterItem:` (le suivant voulu est gardé
dans `wanted_next` et réappliqué dès que possible) ; la file de l'appli fait foi : sur `Ended` alors
que la file continue, l'appli avance elle-même et relance (`start_current`). Non reproductible sur
PC (c'est une course avec AVFoundation) : à confirmer sur le téléphone.

**Bug 1 bis — même symptôme sur PC.** Un fichier qui s'ouvre mais dont le décodage échoue en cours de
route laissait le moteur muet et « en lecture » : `SetUpcoming` effaçait `end_at_frame` alors que plus
rien ne serait décodé. Correction dans `crates/audio` (`engine.rs` : effacement seulement si
`!pipe.decoding_done()` ; `TrackError` retire les marques en attente) et dans l'appli PC (le morceau
suivant en échec est retiré de la file). Tests `decode_error_midway_keeps_the_queue_going` et
`upcoming_can_be_replaced_after_skipped_failures` (fixture `broken_midway.m4a`).

**Bug 2 — après une longue pause, Lecture ne reprend pas (iPhone).** Cause non confirmée sans
appareil. Ajouts : reprise à la fin d'une interruption si iOS le permet (`ShouldResume`) et si la
lecture était en cours, arrêt propre quand le casque est débranché (`RouteLost`), lecteur reconstruit
s'il n'est plus sain (`current_alive`, `healthy`), session audio réactivée à chaque lecture.

**Bug 3 — geste « lire ensuite »** : voir §9 quater.

**Journal de diagnostic** (`src/diag.rs`) : 500 dernières lignes horodatées (UTC) des événements de
lecture (enchaînements, fins, échecs avec l'erreur d'AVFoundation, interruptions, retours au premier
plan). Sur l'iPhone : app Fichiers → onde → `onde-diagnostic.log`. Il est aussi envoyé au PC à chaque
synchro par câble : `%APPDATA%\onde\iphone-diagnostic.log`. **Procédure** quand un bug de lecture se
reproduit : noter l'heure, synchroniser (ou ouvrir le fichier dans Fichiers), lire les lignes autour de
cette heure.

## 9 nonies. Appli PC : thème de l'iPhone, qui suit Windows (décembre 2026)

Demande de l'utilisateur : reprendre sur PC les visuels de la refonte iPhone, et que le thème PC
colle à son environnement Windows (son bureau maison « Astra », `C:\code\DarkShadowWindows`, pose
lui-même le mode sombre et la couleur d'accent de Windows, par exemple orange `#FF8A3D` pour le
thème « Coucher de soleil »). **Seuls les visuels ont changé** : mêmes propriétés et rappels de
`AppWindow`, rien dans `app.rs`.

- **Fichiers** (`crates/app-desktop/ui/`) : `theme.slint` (jetons : `Theme`, `Motion`), `icons.slint`
  (les icônes de l'iPhone, plus quelques-unes propres au PC), `widgets.slint` (`Icon`, `GlassCard`,
  `IconButton`, `RoundButton`, `PillButton`, `Switch`, `Bar`, `VBar`, `TextField`, `NavItem`,
  `HeaderCell`), `app.slint` (composition). Rust : `src/theme_watch.rs`, `apply_theme` dans `main.rs`.
- **Thèmes** : mode sombre = palette **Minuit** (verre sombre, encre blanche, reflet de tranche à
  l'accent), mode clair = palette **Glace** (verre clair, encre bleu nuit). Mêmes rayons (12 / 16 /
  22), graisses et hiérarchie de textes que l'iPhone, un cran plus petits pour la souris. Le violet de
  Minuit et le bleu de Glace sont remplacés par l'**accent de Windows** : ses sept nuances
  (`AccentPalette`), claires sur fond sombre et foncées sur fond clair, comme Windows ; le fond et le
  verre en sont légèrement teintés (`Color.mix`). Sans registre lisible : Minuit et son violet.
- **Suivi de Windows** : `theme_watch` lit `AppsUseLightTheme` et `AccentPalette` au démarrage
  (quelques µs), puis un thread `onde-theme` (pile 64 Kio) dort dans `WaitForMultipleObjects` sur deux
  événements signalés par `RegNotifyChangeKeyValue` : il ne se réveille qu'à un changement de mode ou
  d'accent (pas de polling). Les menus contextuels et barres de défilement (widgets standard) suivent
  par `Palette.color-scheme`. Essais : `ONDE_THEME=clair` / `sombre` impose le mode.
- **Mise en page** : barre latérale à icônes (sections Bibliothèque, Lecture, Playlists ; entrée
  active en voile d'accent), grand titre de 28, champ de recherche de verre, lignes de 44 (au lieu de
  32 ; `main.rs` du mode mesure suit), filets entre les lignes, trois barres d'accent sur le morceau en
  cours, grille d'albums en cartes à liseré (sans pochette : ciel à l'accent), égaliseur et iPhone en
  cartes de verre, lecteur en carte flottante (rond lecture / pause clair, comme le mini-lecteur).
  Largeur de la barre latérale et hauteur des playlists : jetons (`sidebar-width`, `playlist-height`)
  repris par le calcul de dépôt d'un glisser. Marges de 24 : `content-width` est corrigé pour que le
  calcul du nombre d'albums par ligne (`App::layout_changed`, 2 × 16) reste juste.
- **Capture en DPI réel** : `tools/ui-test/shot.ps1` tourne sans conscience du DPI, et rogne la fenêtre
  sur un écran à 125 % ; pour une capture entière, appeler `SetProcessDpiAwarenessContext(-4)` avant.

## 9 decies. Garde-fous de synchro et récupération iPhone → PC (22 décembre 2026)

Contexte : PC réinstallé, bibliothèque vide, la musique n'est plus que sur l'iPhone. Avant ce
changement, une synchro avec un PC vide **effaçait toute la musique de l'iPhone** (miroir de la
liste du PC, `client.rs`), y compris quand l'iPhone se connectait avant le chargement de la
bibliothèque du PC (liste vide).

- **Garde-fou PC** (`server.rs`, `manifest_refusal`) : `MANIFEST` refusé si la liste est vide
  ou si une récupération est en attente. Protège aussi les **anciennes** apps iPhone.
- **Garde-fou iPhone** (`client.rs`, `erase_check`) : avant tout téléchargement, refus
  (`SyncError::WouldErase`) si le PC n'a plus rien ou n'a plus **plus de la moitié** des
  morceaux reçus. Rien n'est touché. Bouton « Les retirer quand même de l'iPhone » sur l'écran
  Synchro (lève le garde-fou pour la synchro suivante).
- **Récupération** (`recover.rs`, câble USB seulement) : bouton « Récupérer depuis l'iPhone… »
  de la vue iPhone du PC → dossier choisi + `Musique de l'iPhone`. Le PC l'annonce dans la
  4e ligne de la réponse à `HELLO` (`recover`, ignorée par les anciennes versions). L'iPhone
  envoie alors (`RLIST`, `RFILE` en flux avec reprise, `RCOVER`, `RLYRIC`, `RUSER`, `RDONE`)
  sa musique, ses pochettes, paroles, favoris et playlists, **en lecture seule**. Le PC écrit
  `Artiste/Album/01 Titre.ext` (`.part` puis renommage, jamais d'écrasement : ` (2)`), les
  morceaux copiés à la main sous `Fichiers de l'iPhone/`, les pochettes sous `Pochettes/`,
  remet la **date d'origine** des fichiers, et un index `onde-iphone.tsv` (`onde-import`,
  `iphone.rs`) : titres pour le scan (overlay, comme eSound) et **clé du téléphone** de chaque
  fichier. `manifest::build` réannonce ces fichiers sous cette clé (paramètre `phone_keys`) :
  même clé + même taille + même date → la synchro suivante ne retélécharge ni ne retire rien.
  Les fichiers copiés à la main ne sont pas renvoyés au téléphone (déjà dessus).
- Favoris envoyés au téléphone : traduits par les clés de la liste (`sync_exchange`), plus par
  `key_for_path`, pour rester cohérents avec ces clés imposées.
- Test : `ONDE_RECOVER_DIR` remplace le dialogue de choix du dossier. Tests auto :
  `crates/sync/tests/recovery.rs`. Essai réel (PC + appli iPhone en fenêtre, `ONDE_USB_DIRECT`) :
  synchro, PC vide refusé, récupération (7 fichiers), resynchro sans rien retélécharger.
- Non testé : vrai iPhone, vrai câble.

## 9 undecies. iPhone « Obsidienne » (0.3.0, 25 décembre 2026)

Refonte complète d'après la maquette de l'utilisateur, `docs/design/obsidienne-5-ecrans.png`. Elle
**remplace** Glace et Minuit sur iPhone (9 quinquies à septies : historique, sauf la mécanique des
gestes, inchangée). L'appli PC n'a pas bougé. Un seul thème, noir mat et orange : plus de choix de
thème ni de flou (`appearance.rs` et `clock.rs` supprimés).

- **Demandes de l'utilisateur** : sur « Lecture en cours », glisser vers le haut descend aux paroles
  (comme Spotify) ; en haut à droite, la file d'attente (et non « ··· »).
- **Écarts voulus avec la maquette** : pastilles Titres / Artistes / Dossiers en plus ; « + » ouvre
  Synchroniser / Dossiers (une playlist créée sur le téléphone serait effacée par la synchro) ;
  carrousels « Écoutés / Ajoutés récemment » gardés sous les playlists de l'Accueil.
- **`screens/now-playing.slint`** : une seule page (`Flickable`) = lecteur + feuille « Paroles ».
  Elle ne s'arrête jamais entre les deux (`settle`), attend que le doigt se lève
  (`Gesture.touching`, relevé par Rust sur les événements winit : Slint ne le dit pas), suit la
  ligne chantée, et laisse la main 3,5 s après un défilement. Toucher une ligne y va. Glisser vers
  le bas tout en haut ferme l'écran.
- **Pièges** : `Timer.restart()` est sans effet sur un minuteur arrêté (passer par `running`) ; une
  zone de réglage posée dans la page doit utiliser `ScrubArea` (horizontal seulement), sinon un
  défilement parti de la forme d'onde déplace la lecture ; `Path` garde les proportions de sa boîte.
- **Forme d'onde** : `crates/waveform` décode quelques paquets par seconde de musique, sur un thread,
  seulement lecteur ouvert ; résultat gardé dans `waves.bin`. Barres plates en attendant.
- **Images** : `art.rs` dessine les motifs des playlists (vagues, planète, braise, soie, montagne),
  `tools/make-icon` la sphère (lancement et icône de l'app iPhone).
- **Données perdues de vue à chaque mise à jour (corrigé)** : iOS change le dossier de l'app à chaque
  installation, et favoris, écoutes et playlists sont enregistrés en chemins complets. `relocate.rs`
  les réécrit au démarrage. Sur une copie des données de l'utilisateur : favoris retrouvés 2 → 169
  sur 174 lignes, écoutes 27 / 109 → 105 / 105 (doublons fusionnés), playlists 0 → toutes. Test :
  `ONDE_RELOCATE_COPY=<copie> cargo test -p onde-mobile relocate -- --nocapture`.
- **Cache de pochettes** : clé indépendante de ce dossier (`covers::cache_key`), et `covers::prune`
  retire les miniatures orphelines (38 600 fichiers, 411 Mo sur l'iPhone de l'utilisateur).
- **Dépôt distant** : `origin` est devenu **public** et son historique a été réécrit avec l'adresse
  GitHub anonyme ; l'historique local garde l'ancienne adresse. Pour publier, reposer les commits sur
  `origin/main` avec l'adresse anonyme (mêmes contenus), jamais pousser les branches locales telles quelles.
- **Non testé** : vrai iPhone (rendu Skia, élan du défilement, fluidité à 120 Hz, haptique, clavier).

## 10. Limites connues et ce qui n'a pas été testé
- **Sur le vrai iPhone, rien n'a encore été confirmé par l'utilisateur** : rendu Skia/Metal, lecture par
  `AVQueuePlayer` (dont les MP4 fragmentés d'eSound), écran verrouillé / casque, zones de sécurité,
  tunnel USB jusqu'à l'app, autorisation réseau local. Premier point à vérifier avec lui.
- Synchro Wi-Fi non chiffrée ; synchro USB seulement sous Windows (pas Linux).
- Pas de surveillance des dossiers : une musique ajoutée hors d'onde n'est vue qu'au redémarrage.
- Linux jamais compilé (pas de WSL) ; l'utilisateur testera sur Fedora.
- Non testés à la main : dialogues natifs (ajout de dossier, import/export M3U8), clic dans les
  sous-menus du menu contextuel, débranchement à chaud du casque sur PC, écoute réelle de l'égaliseur.
- Recherche : à égalité, ordre alphabétique (pas de priorité au titre).
- Binaire PC au-dessus de la cible (15,6 Mo pour 10) ; CPU fenêtre réduite en AAC à 0,52 %.

## 11. Suite proposée
1. **Retours de l'utilisateur sur l'iPhone** (installation, synchro USB, lecture) → corriger.
2. **Phase 5** (PROMPT.md) : touches média / overlay Windows (`souvlaki`), restauration complète de
   l'état au démarrage, liste des raccourcis (`?`), surveillance des dossiers (`notify`), ReplayGain,
   passe d'optimisation (taille du binaire : essayer `opt-level = "s"`, `release-small`, retirer des
   features ; CPU AAC), vérification de tous les budgets.
3. Côté iPhone : pochette sur l'écran verrouillé (`MPMediaItemArtwork`), recherche, édition des
   playlists, file d'attente, gapless AAC.
4. **Phase 6** : exe portable, installateur facultatif, README en français.
5. Linux (Fedora) : compilation et test par l'utilisateur ; usbmuxd en socket Unix si la synchro USB
   y est voulue.

## 12. Historique git
`e07e5ef` phase 0 (outillage, spikes) · `ce8ae93` arbitrage · `0aa1785` phase 1 (moteur) · `66e2758`
phase 2 (bibliothèque) · `af7057e` phase 3 (UI) · `0f7cd41` logo, thème rose, égaliseur, import eSound,
correctif de la barre · `a78ac1a` phase 4 (playlists, favoris…) · `838f618` doublons eSound · `39f64d2`
iPhone · `c072ec5` synchro Wi-Fi · `dc98f08` synchro USB · puis nettoyage et ce document.
