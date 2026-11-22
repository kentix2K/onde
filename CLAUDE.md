# CLAUDE.md — projet `onde`

Lecteur de musique **hors ligne**, **100 % Rust**, ultra fluide et ultra léger. Le cahier des charges complet est dans `PROMPT.md` : le relire en entier en début de session.

## Règles de travail (résumé de PROMPT.md)

- L'utilisateur débute en Rust (à l'aise en C) : expliquer chaque choix important en 2-3 phrases **en français**.
- Identifiants du code en anglais ; commentaires, README, rapports et échanges en **français**.
- Travail **par phases** (PROMPT.md §6). Fin de phase = build release + mesures + rapport (format §8) + commit git, puis **attendre le « go »**.
- **Ne jamais se fier à la mémoire pour les API des crates** : vérifier version, maintenance et doc (crates.io / docs.rs / `cargo info`) avant d'ajouter une dépendance. Versions épinglées dans `Cargo.toml`, justifiées dans `DEPENDENCIES.md`.
- Ne jamais déclarer une tâche terminée sans l'avoir compilée, lancée et testée. Dire explicitement ce qui n'a pas pu être testé (son réel, Linux...).
- Exigence impossible ou trop chère en perf → le dire chiffres à l'appui et proposer une alternative.

## Contraintes non négociables

1. 100 % Rust : pas de WebView (pas de Tauri/Dioxus desktop/Electron), pas de HTML/CSS/JS, pas de GC. Bindings système (`windows`, `windows-sys`, WASAPI via `cpal`) OK.
2. **Dépendance C/C++ = demander avant** (libopus, SQLite, skia...).
3. Zéro réseau, zéro télémétrie.
4. Windows 11 x64 d'abord ; doit aussi compiler et tourner sous Linux (Fedora).
5. Logique (biblio, lecture, playlists, recherche) dans des crates **sans dépendance UI ni Windows** (Android plus tard).
6. Fichiers de l'utilisateur sacrés : jamais déplacés, supprimés ni réécrits.
7. Interdits : `tokio` / tout runtime async, crates tirant une WebView, gros frameworks tout-en-un.

## Budgets de performance (build release, Windows 11, biblio 10k ; stress UI 100k)

| Métrique | Cible | Plafond |
|---|---|---|
| RAM repos, fenêtre ouverte (working set privé) | ≤ 25 Mo | ≤ 40 Mo |
| RAM en lecture | ≤ 35 Mo | ≤ 50 Mo |
| RAM fenêtre réduite + lecture | ≤ 15 Mo | ≤ 25 Mo |
| Démarrage à froid → fenêtre interactive | ≤ 150 ms | ≤ 300 ms |
| Défilement 10k / 100k | 0 frame perdue à 400 Hz (2,5 ms) | 0 saccade à 144 Hz |
| Latence entrée → frame | ≤ 1 frame | ≤ 2 frames |
| CPU repos | 0 % | < 0,1 % |
| CPU lecture, fenêtre réduite | < 0,5 % d'un cœur | < 1 % |
| Recherche fuzzy 10k par frappe | < 5 ms | < 16 ms |
| Scan initial SSD | ≥ 1000 fichiers/s | ≥ 500 fichiers/s |
| Rescan incrémental 10k inchangés | < 500 ms | < 1 s |
| Seek | < 30 ms | < 50 ms |
| Binaire release | ≤ 10 Mo | ≤ 20 Mo |
| Audio | zéro craquement, gapless si possible | — |

Mesures **outillées** (`tools/bench`), jamais « à l'œil ». Historique dans `PERF.md`.

## Règles de code

- Rust stable, dernière édition. `cargo fmt` + `cargo clippy --all-targets -- -D warnings` propres à chaque commit.
- Pas de `unwrap()`/`expect()` en production (sauf invariant prouvé et commenté). Un fichier corrompu est ignoré et logué, jamais de crash.
- `unsafe` interdit sauf nécessité absolue, avec `// SAFETY:`.
- Callback audio : aucune allocation, aucun verrou, aucun appel système, aucun log.
- Thread UI : jamais d'I/O, de décodage ni d'accès base. Redessin uniquement quand quelque chose change.
- Aucune boucle de polling (`loop { sleep(..) }` interdit) : canaux bloquants, callbacks, timers si nécessaire.
- `default-features = false` partout où c'est possible.

## Environnement constaté (2026-11-21)

- PC : i5-12600KF (10 cœurs / 16 threads), 32 Go, RX 6950 XT, écran principal 1920×1080 @ 400 Hz (un seul écran détecté par Windows au moment du constat).
- Git 2.55 présent. **Rust, rustup et les MSVC Build Tools absents** au démarrage de la phase 0 (installation demandée à l'utilisateur).
- Pas de WSL : la compilation Linux ne peut pas être vérifiée sur cette machine ; elle sera validée par l'utilisateur sur son portable Fedora **à la fin** (décision de l'utilisateur).
- L'utilisateur m'autorise à installer moi-même les outils nécessaires (winget).

## Fichiers audio réels de l'utilisateur (sources de test)

- `C:\Users\quent\AppData\Roaming\eSound Music\tracks` : ~3 600 fichiers `.mp4` (13 Go), **lecture seule**, ne jamais rien y écrire.
  - Constat : MP4 **fragmenté** (brand `dash`, `moof`/`sidx`), codec **AAC** (`mp4a`), **aucun tag** (noms = identifiants opaques), **76 fichiers de 0 octet** → bon cas de test « fichier corrompu ignoré sans crash ».
- L'utilisateur accepte aussi des FLAC / MP3 / WAV de test générés.

## Décisions prises (et pourquoi)

- **Racine du workspace = ce dossier** (`C:\code\music app`) : il joue le rôle du dossier `onde/` de PROMPT.md §5.
- **Spikes UI** dans `spikes/` (jetables, hors produit final) : ils servent uniquement à la mesure de la phase 0.
- **Renderer GPU de Slint pour le spike = FemtoVG** (OpenGL, pur Rust) plutôt que Skia (C++, interdit sans accord).
- **Arbitrage UI (utilisateur, 2026-11-21) : option A = Slint 1.19 + renderer logiciel seul.** Pas de renderer GPU. Accepté en connaissance de cause : environ 4-7 % de frames perdues à 400 Hz en quasi plein écran pendant un défilement très rapide, 0 à 144 Hz (voir `PERF.md`). En phase 3 : tenter d'alléger le rendu des lignes pour réduire le travail par frame (p99 ≈ 4 ms en 1920×1040).
- **Opus (utilisateur, 2026-11-21) : utiliser `symphonia-opus`** (pur Rust, très jeune). Précautions : derrière une feature cargo, enregistré en `Tier::Fallback`, décodage vérifié contre une référence (ffmpeg) dans les tests.

- Toolchain : **rustc 1.100.0** (stable, MSVC), édition 2024, VS Build Tools 2022 (17.14). Le PATH de la session ne contient pas toujours `~/.cargo/bin` : préfixer `export PATH="$USERPROFILE/.cargo/bin:$PATH"`.
- ffmpeg 9.1 (winget `Gyan.FFmpeg`) installé **comme outil de dev** pour les fixtures audio, jamais lié à l'appli.
- Membres du workspace listés **explicitement** dans `Cargo.toml` (`cargo new` réécrit la liste ; un glob sur `tools/*` casse à cause des scripts `.sh`).

## Outillage

- `check.ps1` : fmt + clippy `-D warnings` + tests (à lancer avant chaque commit).
- `tools/build-spikes.sh` : builds release des spikes vers `target/spikes-bin/`.
- `tools/run-bench-phase0*.sh` : campagnes de mesure. Résultats bruts versionnés dans `bench-results/*.jsonl`.
- `onde-bench` : protocole stdout `READY` (première frame) / `FRAMES {json}`. Fenêtre surchargeable par `ONDE_SPIKE_SIZE=LxH`.
- `gen-test-library sources|build` : bibliothèque de test déterministe dans `test-library/` (ignoré par git) + `manifest.tsv` (tags attendus).

## Enseignements techniques (à ne pas redécouvrir)

- **Slint 1.19** :
  - Le renderer logiciel n'a pas de `set_rendering_notifier`. Pour chronométrer une frame, il faut un `CustomApplicationHandler` (feature `unstable-winit-030`, à épingler `=1.19.x`).
  - Le code généré par `include_modules!` contient des `unwrap()` : l'isoler dans un `mod generated` avec `#[allow(clippy::unwrap_used, clippy::expect_used)]`.
  - Le glisser-déposer depuis l'Explorateur n'arrive **pas** dans `DropArea` sous winit. Il faut passer par `on_winit_window_event` (`DroppedFile`), et toute la fenêtre devient la zone de dépôt.
  - winit appelle `OleInitialize` sur le thread UI : **ne jamais initialiser COM en MTA sur le thread UI**, garder WASAPI/COM sur le thread audio.
- **Mesure** :
  - Le premier lancement d'un exe neuf est faussé par le scan de Defender (démarrage × 5-10, CPU parasite) : toujours jeter le premier lancement après un build.
  - `GetProcessTimes` a une granularité de 15,6 ms : pour vérifier « CPU < 0,1 % », mesurer sur 30 s ou plus, ou passer à `QueryProcessCycleTime`.
  - Avec le renderer logiciel, la présentation est un BitBlt GDI mis en file : appeler `GdiFlush` avant de chronométrer.
- **Écosystème** : `bincode` est mort (3.0.0 = `compile_error!`), `jwalk` est archivé, `symphonia` 0.6 casse l'API de la 0.5, et `cpal` 0.18 ne démarre plus les flux tout seul (`play()`). Détails dans `DEPENDENCIES.md`.

## Moteur audio (phase 1) : ce qu'il faut savoir

- Threads : appelant (UI/CLI) → `Player` (canal de commandes) → thread `onde-audio` (décodage, ring buffer de 400 ms, seek, périphérique) → callback cpal (temps réel : lecture du ring, volume, fondus de 8 ms, position atomique).
- **Seul réveil temporisé** du code : le thread moteur attend les commandes avec une échéance quand une lecture est en cours (le tampon redescend à 70 %, soit environ 8 réveils/s), parce que le callback n'a pas le droit de le réveiller. En pause ou à l'arrêt : attente sans échéance, et flux cpal suspendu, donc **0 % de CPU**.
- Seek / changement de périphérique : on crée un **nouveau** ring buffer et on le passe au callback par une file sans verrou. L'ancien revient au moteur pour être libéré hors temps réel.
- Gapless : les morceaux consécutifs à la même fréquence **partagent le rééchantillonneur**. Les longueurs rééchantillonnées se calculent **en entiers** (le flottant donnait +1 trame).
- Pièges symphonia 0.6 et `symphonia-opus` 0.1.3 :
  - `symphonia-opus` ignore `trim_start`/`trim_end` et le pré-skip. `TrackDecoder` découpe lui-même quand un décodeur rend des trames non découpées.
  - Les MP3 (réservoir de bits) et Opus ont besoin d'un pré-roll après un seek : on se place 100 ms avant la cible, puis on jette jusqu'à la position exacte.
  - **AAC/M4A n'est pas gapless** : symphonia ignore la liste d'édition MP4 (`elst`) et l'amorce de l'encodeur reste, soit environ 23-46 ms de silence en tête.
  - symphonia refuse un FLAC dont STREAMINFO a `min_blocksize ≠ max_blocksize` avec des blocs de taille fixe ; ffmpeg l'accepte. `flacenc` produit ce cas (corrigé dans le générateur).
- Le moteur ne ré-annonce pas `TrackStarted` après un seek ou un changement de périphérique (important pour le compteur d'écoutes).
- Le Realtek de l'utilisateur a un mix WASAPI à **192 kHz** : tout y est rééchantillonné.
- `onde-cli` : `play`, `devices`, `probe <dossier>` (lisibilité de chaque fichier), `speed` (coût de décodage), `bench` (CPU/RAM/seek/charge).
- Fichiers de test audio commités dans `crates/audio/tests/fixtures`, générés par `tools/make-audio-fixtures.sh` (ffmpeg).

## Bibliothèque (phase 2) : ce qu'il faut savoir

- **Index** : `StringPool` (un seul tampon pour toutes les chaînes) ; `TrackRec` de 64 octets ; dossiers internés (chemin = dossier + nom). Tris précalculés et **sauvegardés** (`Sorts`), insensibles à la casse et aux accents, articles « The / Le / La / Les / L' » ignorés pour les artistes.
- **`TrackId` = position dans l'index courant, elle change à chaque rescan.** Playlists, favoris et compteur d'écoutes (phase 4) doivent se rattacher au **chemin** du fichier.
- Albums = (artiste de l'album, sinon artiste ; titre). Les morceaux sans album sont regroupés par dossier. Un dossier « disque » (`CD 1`, `Disc 2`, `Disque 1`…) hérite de la pochette du dossier parent.
- Persistance : snapshot **rkyv** (`store.rs`), en-tête `ONDELIB\0` + version, écriture via fichier temporaire puis `rename`. Un snapshot illisible ou d'une autre version se reconstruit par un scan (c'est un cache). **Incrémenter `FORMAT_VERSION` à chaque changement de structure.**
- Scan : `walkdir` (les métadonnées viennent du listing), lecture des tags par lofty sur min(cœurs, 8) threads. Le crochet `ScanOptions::on_worker_start` sert à l'appli pour baisser la priorité des threads (le crate reste sans dépendance à Windows).
- Recherche : passe fuzzy nucleo (parallèle au-delà de 16 384 candidats), puis passe « fautes de frappe » sur un **index de vocabulaire** construit une fois (`Searcher::prepare`, à appeler en arrière-plan après le chargement). Le `Searcher` doit être **unique et persistant** ; appeler `reset()` quand l'index change.
- Pochettes : miniatures de 64 et 256 px en JPEG dans un cache disque, clé = FNV-1a(source + taille + date) ; `CoverCache` en RAM plafonné en octets, `clear()` quand la fenêtre est réduite.
- `onde-cli lib scan|bench|synth|verify|search` ; `probe --all` affiche tous les échecs.
- Les vrais fichiers eSound n'ont **aucun tag** : un seul album « sans titre », artiste vide, titre = nom du fichier. **1 fichier est en HE-AAC, non décodable par symphonia** (AAC-LC seulement).

## Interface (phase 3) : ce qu'il faut savoir

- `crates/app-desktop` (binaire `onde`) : `ui/app.slint` (toute l'UI) + `app.rs` (état et actions, thread UI) + `models.rs` (modèles Slint qui lisent l'index sans copie) + `covers_ui.rs` (images) + `workers.rs` (recherche, scan) + `bench.rs` (mesure) + `platform.rs` (Win32).
- État global du thread UI : `thread_local! APP` + `with_app(|a| ...)` ; les autres threads passent par `app::post(...)`, qui s'appuie sur `invoke_from_event_loop`. **Le thread UI ne fait ni I/O, ni décodage, ni recherche.**
- File ↔ moteur : `onde_core::PlayQueue` décide de l'ordre ; le moteur ne reçoit que le morceau courant et le suivant (`Load`), puis `SetUpcoming` à chaque `TrackStarted`. Le vecteur `App::engine` aligne les indices du moteur sur les morceaux.
- Icônes : tracés vectoriels Material dans `global Icons` (les glyphes ⏮ ⏭ ⤮ manquent dans les polices Windows).
- Colonnes : un `Text` à étirement proportionnel doit avoir `preferred-width: 0px; min-width: 0px`, sinon sa largeur naturelle fausse l'alignement.
- Fenêtre réduite (`WindowEvent::Occluded` / taille nulle) : caches vidés, timer arrêté, `platform::trim_working_set()`.
- Mesures et tests manuels : `ONDE_DATA_DIR=target\bench-data` (copie d'index + covers + `roots.txt` qui pointe vers `test-library`), `ONDE_BENCH=1`, `--bench-scroll S`, `ONDE_WINDOW_SIZE=LxH`. Pour piloter l'UI sans l'utilisateur, utiliser `%TEMP%\input.ps1` et `%TEMP%\shot.ps1` : messages postés et `PrintWindow`. Ne **jamais** capturer l'écran par `CopyFromScreen` (on capture les fenêtres privées de l'utilisateur). Un clic posté doit être précédé d'un `WM_MOUSEMOVE` ; un caractère, d'un `WM_KEYDOWN`.

## Ajouts avant la phase 4 (demandés par l'utilisateur, 2026-11-22)

- **Logo** (carré noir, onde rose `#ff5c9d`) : dessiné par calcul dans `tools/make-icon` → `crates/app-desktop/assets/` (`logo-*.png`, `onde.ico`, `onde.res`). Régénérer : `cargo run -p make-icon`. Icône de l'exe : `build.rs` passe `onde.res` à `link.exe` (cible MSVC seulement).
- **Thème** : noir + accent rose (`Theme.accent`). Curseurs maison `Bar` (progression, volume) et `VBar` (égaliseur) : les widgets standard de Slint prennent la couleur d'accent de Windows et n'exposent pas « en cours de glisser ».
- **Bug corrigé — barre de progression** : le timer de position réécrivait la valeur pendant un glisser, et le relâchement renvoyait au point de départ. `Bar` affiche la valeur glissée tant que le bouton est enfoncé et ne seek qu'au relâchement.
- **Égaliseur** : `onde-audio::eq` (10 bandes RBJ en cloche, Q 1,41, `f64`, préampli auto = −gain max). Appliqué dans `Pipeline::step` à la fréquence du fichier, donc audible après le délai du tampon (≤ 400 ms). 12 préréglages (`EQ_PRESETS`). Commande `Command::SetEq`. Réglages persistés dans `settings.txt` (`app-desktop/src/settings.rs`), écrits par le thread `persist` (jamais sur le thread UI).
- **Import eSound** (`crates/import`, `onde-import`, sans dépendance) : `sqlite.rs` = lecteur SQLite en lecture seule (B-arbres, débordement, affinité REAL), testé contre une base produite par le vrai SQLite (`tests/fixtures/sample.db`) et contre des fichiers corrompus. `esound.rs` : fichier `tracks\<clé>.mp4` → `songs` (clé = `id`, sinon `source_id`, sinon `provider_id`), artistes via `song_authors`/`authors`, album via `releases`, pochette `thumbs\<clé>_l.jpg`, playlists via `collections`/`collection_items`. Vidéos YouTube (`provider_type = 0`) : « Artiste - Titre (Official Audio) » est découpé.
- **Métadonnées externes** (`onde-library::overlay`) : appliquées au scan aux seuls fichiers **sans titre dans leurs tags** ; indicateur `flags::EXTERNAL_META` ; pochette externe = `cover_folder/cover_file` de l'album ; les morceaux sans album d'une source externe sont groupés **par artiste**. Le thread de scan (`workers::external_metadata`) détecte eSound dans les dossiers ajoutés.
- Fixture SQLite régénérable par `python tools/make-sqlite-fixture.py`.

## Playlists, favoris, écoutes (phase 4) : ce qu'il faut savoir

- Logique dans `onde-core` : `playlist.rs` (`Playlist`, `Playlists` avec noms uniques et identifiants jamais réutilisés, `move_indices` pour déplacer une sélection non contiguë, `Favorites`, `PlayCounts`) et `m3u.rs` (lecture tolérante : BOM, CRLF, `file:///` + `%XX`, chemins relatifs, URL réseau ignorées ; écriture `#EXTM3U` / `#PLAYLIST` / `#EXTINF`).
- **Tout est rattaché au chemin** (texte). Stockage dans le dossier de données : `playlists/<id>.m3u8` (M3U8 standard), `favorites.m3u8`, `plays.tsv` (`nombre \t dernière écoute \t chemin`). Écritures par `persist` (thread dédié, atomiques, regroupées ; `persist::flush()` à la fermeture). Un fichier absent de la bibliothèque reste dans la playlist (« introuvable »).
- `pathindex.rs` : chemin → `TrackId` par empreinte FNV-1a 64 bits **vérifiée** (pas de `String` par morceau : 1,3 Mo économisés à 10k).
- `TrackState` (favori, écoutes) : vecteurs indexés par `TrackId`, partagés avec `TracksModel`, reconstruits à chaque nouvel index.
- **Écoute comptée** après min(30 s, moitié du morceau) **entendues** : timer à un coup, mis en pause avec la lecture (pas de polling).
- **Sélection** (`TracksModel::selected`) : clic, Ctrl+clic, Maj+clic, Ctrl+A, Échap ; un clic simple sur une ligne déjà sélectionnée ne réduit la sélection qu'au relâchement (sinon impossible de glisser une multi-sélection). Les actions du menu contextuel portent sur la sélection si la ligne cliquée en fait partie.
- **Glisser-déposer interne** fait main : `DragArea`/`DropArea` existent dans Slint 1.19 mais `DataTransfer` n'est pas dans l'API Rust publique. La ligne pressée suit la souris (`absolute-position` + `mouse-x/y`) ; la cible playlist est calculée dans `app.slint` (`drop-playlist`), la ligne d'insertion à partir de l'indice de la ligne pressée (toutes les lignes ont la même hauteur).
- Menus contextuels : `ContextMenuArea` donne un **menu natif Windows** (fenêtre séparée : une capture `shot.ps1` prise pendant qu'il est ouvert capture le menu).
- **Doublons eSound** : eSound stocke souvent le même morceau deux fois (`<id eSound>.mp4` et `<id YouTube>.mp4`, 1 513 cas chez l'utilisateur). `esound::load` garde un fichier par morceau (le premier non vide par ordre alphabétique) et renvoie les autres dans `duplicates` ; `Overlay::hide` les exclut du scan (`ScanStats::hidden`), sans toucher aux fichiers. Les playlists, favoris et écoutes qui visaient une copie sont redirigés (`App::migrate_duplicates`, alias dans `PathIndex`). Restent 37 couples (titre, artiste) en double : deux entrées distinctes chez eSound, gardées.
- **Playlists eSound** : importées **une seule fois** (`esound_playlists_imported=1` dans `settings.txt`) à la fin du premier scan qui les trouve.
- Glisser un `.m3u`/`.m3u8` depuis l'Explorateur sur la fenêtre = import de playlist.

## Version téléphone (iPhone, commencée le 2026-11-22)

- Décisions de l'utilisateur : **compilation dans le cloud** (GitHub Actions macOS, il n'a pas de Mac), **interface Slint + Skia** (accord pour Skia en C++ **uniquement pour iOS**), installation par **Sideloadly** avec un Apple ID gratuit (réinstallation tous les 7 jours). Objectif : batterie, coût propre de l'app quasi nul en lecture.
- `crates/app-mobile` (`onde-mobile`, binaire `onde-mobile`, exécutable `onde` dans le bundle) : `ui/mobile.slint` (onglets Morceaux / Albums / Playlists / Favoris, mini-lecteur, lecteur plein écran, zones de sécurité `safe-area-insets`), `app.rs`, `models.rs`, `workers.rs`, `covers_ui.rs`, `paths.rs` (iOS : musique dans `$HOME/Documents`, données dans `$HOME/Library/Application Support/onde`).
- **Lecture** (`playback/`) : iPhone = `AVQueuePlayer` (décodage matériel dans le service audio du système, gros tampons, l'app ne se réveille qu'en fin de morceau) + `AVAudioSession` « playback » activée à la première lecture + `MPRemoteCommandCenter` / `MPNowPlayingInfoCenter` (écran verrouillé, mis à jour seulement aux changements) + notifications UIKit premier plan / arrière-plan (aucun timer en arrière-plan). PC = `onde-audio` (fenêtre de test au format téléphone : `ONDE_MOBILE_MUSIC`, `ONDE_MOBILE_DATA`).
- Bindings Apple en pur Rust : `objc2` 0.6.5, `objc2-av-foundation` / `objc2-avf-audio` / `objc2-media-player` / `objc2-ui-kit` / `objc2-core-media` 0.3.2, `block2` 0.6.2. `cargo check` et `clippy --target aarch64-apple-ios` fonctionnent sous Windows ; **l'édition de liens exige le SDK d'Apple** (donc le CI).
- Code partagé PC/téléphone : `crates/appdata` (`onde-appdata` : `persist`, `userdata`, `pathindex`) et `onde_import::external::collect` (détecte eSound à la racine, dans `tracks`, ou dans un sous-dossier direct : sur l'iPhone, l'utilisateur copie le dossier « eSound Music »).
- Empaquetage : `crates/app-mobile/ios/` (`Info.plist` : `UIBackgroundModes=audio`, `UIFileSharingEnabled`, scène `SlintWindowSceneDelegate` ; icônes 120/180 px opaques générées par `make-icon`) ; `build-ipa.sh` (macOS) assemble `target/ios/onde.ipa` non signé ; `.github/workflows/ios.yml` (déclenchement manuel, `macos-15`).
- CI : `.github/workflows/ios.yml` sur le dépôt **privé** `kentix2K/onde` (`gh` connecté ; `gh workflow run ios.yml`, `gh run download --name onde-ipa`). Première compilation : 2 min 30, IPA de 7,5 Mo.
- Non testé tant que l'IPA n'a pas tourné sur l'iPhone : tout le code `playback/ios.rs`, le rendu Skia/Metal, les zones de sécurité réelles, la lecture des MP4 fragmentés d'eSound par AVFoundation.

## Synchronisation PC → iPhone (2026-11-22)

- Décisions de l'utilisateur : **Wi-Fi de la maison uniquement** (connexion directe, aucun serveur Internet : la règle « zéro réseau » est assouplie pour le réseau local seulement), **miroir** (un morceau retiré du PC disparaît du téléphone ; seuls les fichiers gérés par onde sont supprimés), synchronisation **à l'ouverture de l'app** (et au retour au premier plan si la dernière date de plus d'une minute), contenu : musique + noms/pochettes + playlists + favoris et écoutes **dans les deux sens**.
- `crates/sync` (`onde-sync`, dépendances : `onde-library`, `getrandom`) : `wire` (en-tête `VERBE longueur
` + données, borné), `manifest` (liste TSV des morceaux avec métadonnées, construite par `manifest::build` hors du thread UI), `server` (thread `accept` bloquant = 0 % CPU, 4 clients max, appairage par code à 6 chiffres valable 5 min / 5 essais, jeton de 256 bits), `client` (découverte du /24 en ~1 s par 64 threads, synchro avec reprise `.part`, miroir, pochettes), `userdata` (changements du téléphone → PC, état du PC → téléphone ; le PC est la référence). Clé d'un fichier = FNV-1a 64 bits de son chemin sur le PC.
- **Non chiffré** (jeton en clair sur le réseau local) : un chiffrement correct demanderait une crate avec du C (ring / aws-lc) → pas fait, documenté pour l'utilisateur.
- PC : `app-desktop/src/sync_host.rs` (serveur actif seulement si un téléphone est associé ou pendant un appairage ; `sync-devices.tsv`), vue « iPhone » (index 9). `ONDE_SYNC_BIND=127.0.0.1` pour les tests (pas de demande du pare-feu Windows).
- Téléphone : `app-mobile/src/phone_sync.rs` + onglet Synchro ; musique reçue dans `Application Support/onde/music` (exclue de la sauvegarde iCloud), métadonnées via `client::local_overlay` (overlay du scan) ; changements en attente dans `sync-pending.txt`. `NSLocalNetworkUsageDescription` dans `Info.plist` (iOS demande l'autorisation au premier accès réseau).
- Test de bout en bout réel sur le PC (onde PC + onde-mobile en fenêtre) : appairage, 42 morceaux reçus, favoris dans les deux sens, ajout puis retrait d'un morceau sur le PC propagés. Pièges des tests UI simulés : clavier **AZERTY** de l'utilisateur (taper les chiffres avec les touches du pavé numérique : `%TEMP%	ypedigits.ps1`), fenêtre choisie par `%TEMP%indwin.cs` (la plus grande fenêtre visible du processus).

## Synchronisation par câble USB (2026-11-22)

- Contexte : le PC de l'utilisateur n'a **qu'une carte Ethernet** et il est sur le réseau des Mines de Saint-Étienne (10.163.x.x/16, portail captif, isolation probable des clients). Décision de l'utilisateur : **synchro par câble USB**.
- `onde_sync::usbmux` : client du service d'Apple (« Apple Mobile Device Service », installé avec iTunes, **présent et démarré** sur le PC de l'utilisateur, `127.0.0.1:27015`) ; en-tête 16 octets LE (longueur, version 1, type 8, étiquette) + plist XML (`Listen`, `Connect` avec `PortNumber` en ordre réseau). Validé contre le vrai service : abonnement accepté, iPhone vu (`Attached(2, "USB")`), `Connect` refusé tant que l'app n'écoute pas. Linux (socket Unix d'usbmuxd) non pris en charge.
- Sens inversé : le PC ouvre la connexion (tunnel vers `127.0.0.1:47381` de l'iPhone), puis **même protocole** qu'en Wi-Fi (le téléphone pose les questions). `server::Service::serve(stream, trusted)` : une connexion USB est de confiance (pas de jeton, pas de délai d'inactivité). `client::sync_conn` + `Conn::wait_closed` : le téléphone garde la connexion ouverte entre deux synchros (0 trafic). Changement sur le PC (bibliothèque, favoris, playlists) → `SyncHost::kick_usb` ferme les connexions → le PC rouvre → resynchro ; changement sur le téléphone (favori, écoute) → `App::kick_usb` côté téléphone, même effet.
- Seul réveil périodique : le PC réessaie d'ouvrir le tunnel toutes les 3 s **tant qu'un iPhone est branché** et que l'app n'y est pas ouverte (aucun événement ne signale l'ouverture de l'app).
- Test sans iPhone : `ONDE_USB_DIRECT=127.0.0.1:47381` (le PC se connecte directement à onde-mobile en fenêtre). Testé : 42 morceaux reçus, favori du téléphone arrivé sur le PC.
- Prudence réseau : la recherche Wi-Fi ne parcourt le /24 que sur un réseau `192.168.x.x` (`client::home_network`) ; sinon seulement l'adresse tapée par l'utilisateur ou la dernière connue. Plus de recherche automatique après un échec.

## État d'avancement

- **Phase 0 — terminée et arbitrée** :
  - toolchain installée ; workspace, profils, documents, `check.ps1` en place ;
  - générateur de bibliothèque (10k morceaux, 9 formats, 21 corrompus, 2,6 Go, 11,5 s) et outil de bench opérationnels ;
  - 4 spikes UI mesurés (voir `PERF.md`). **Décision : Slint + renderer logiciel (option A)**, Opus via `symphonia-opus`.
- **Phase 1 — terminée, en attente du « go »** : moteur `onde-audio` + `onde-cli`. 13 tests (gapless bit à bit, Opus face à libopus à 92 dB, seek exact, fichiers cassés). CPU en lecture de 0,16 à 0,44 % d'un cœur, 0,000 % en pause ; RAM de 3,6 à 4 Mo ; seek ≤ 3,4 ms côté moteur ; 0 coupure sous charge. Restent à tester par l'utilisateur : l'écoute réelle et le débranchement à chaud du casque.
- **Phase 2 — terminée** (l'utilisateur a autorisé à enchaîner sans attendre de « go » pendant son absence du 2026-11-21) : `onde-library` (scan incrémental, index compact, snapshot rkyv, recherche fuzzy + fautes de frappe, miniatures). 19 tests. Scan des vrais fichiers à 1 680 fichiers/s (cache froid) sans coupure audio ; rescan 10k en 56-60 ms ; chargement 1,1 ms ; recherche p99 3,96 ms à 10k.
- **Phase 3 — terminée** (même autorisation d'enchaîner) : UI Slint complète en MVP. Démarrage en 113 ms, 13,3 Mo au repos, 0 % CPU, 9 Mo fenêtre réduite en lecture, défilement quasi parfait à 400 Hz. Reste au-dessus de la cible : le binaire (13,9 Mo pour une cible de 10).
- **Avant la phase 4** (demandes de l'utilisateur) : logo, thème rose, bug de la barre de progression, égaliseur, import des noms eSound. Fait.
- **Phase 4 — terminée** (2026-11-22) : playlists (CRUD, M3U8, glisser-déposer, réordonnancement), favoris, récemment ajoutés, compteur d'écoutes, multi-sélection, import des 13 playlists eSound. 21 tests dans `onde-core`.
- Phase 5 (touches média / SMTC, restauration de l'état, raccourcis `?`, `notify`, ReplayGain, optimisation finale : binaire 14,65 Mo, CPU réduit 0,52 % en AAC) : pas commencée.
