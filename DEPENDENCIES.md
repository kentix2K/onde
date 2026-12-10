# DEPENDENCIES.md — justification de chaque dépendance

Versions vérifiées le **2026-11-21** (crates.io API, docs.rs, sources téléchargées par cargo, double vérification adversariale). Toutes épinglées en `=x.y.z`.

## 1. Utilisées en phase 0

### Produit (crates `crates/*`)
`core` : aucune dépendance (logique pure). `import` (`onde-import`, lecture des bases d'autres lecteurs) : **aucune dépendance**, son mini-lecteur SQLite est écrit en pur Rust (pas de `rusqlite`/libsqlite3, qui est du C). `audio`, `library`, `app-desktop` : voir ci-dessous.

### Moteur audio (`crates/audio`, phase 1)

| Crate | Version | Pourquoi | Pur Rust ? | Features |
|---|---|---|---|---|
| `symphonia` | 0.6.1 | Démultiplexage + décodage de tous les formats ciblés | Oui | `mp3 flac aac alac isomp4 vorbis ogg wav aiff pcm opt-simd id3v1 id3v2 ape` (les `id3`/`ape` servent à sauter les tags en tête des MP3) |
| `symphonia-opus` | 0.1.3 | Opus en pur Rust (validé par l'utilisateur) | Oui | feature `opus` d'onde-audio (activée par défaut, désactivable) |
| `cpal` | 0.18.2 | Sortie audio (WASAPI partagé / ALSA) | Windows : oui ; Linux : lie `libasound` (C système) | aucune |
| `rtrb` | 0.4.1 | Ring buffer SPSC sans verrou décodeur → callback | Oui, 0 dépendance | défaut |
| `rubato` | 5.1.0 | Rééchantillonnage FFT synchrone | Oui | défaut (`fft_resampler`) |
| `crossbeam-channel` | 0.5.17 | Commandes et événements (`select!`, `recv_timeout`) | Oui | défaut |
| `thiserror` | 2.0.21 | Type d'erreur `AudioError` | Oui | défaut |
| `hound` (dev) | 3.5.1 | Lecture des WAV de référence dans les tests | Oui | — |

### Bibliothèque (`crates/library`, phase 2)

| Crate | Version | Pourquoi | Pur Rust ? | Features |
|---|---|---|---|---|
| `lofty` | 0.25.5 | Lecture des tags et des pochettes intégrées (lecture seule) | Oui | défaut |
| `walkdir` | 2.5.1 | Parcours des dossiers (`jwalk` est archivé) | Oui | — |
| `nucleo-matcher` | 0.3.1 | Recherche fuzzy façon fzf (passe 1) | Oui | défaut (normalisation Unicode) |
| `rkyv` | 0.8.18 | Snapshot de l'index (validé au chargement) | Oui | défaut (`std`, `bytecheck`) |
| `zune-jpeg` | 0.5.15 | Décodage des pochettes JPEG (0.5.16 n'est qu'une release candidate) | Oui | défaut |
| `png` | 0.18.1 | Décodage des pochettes PNG | Oui | — |
| `fast_image_resize` | 6.2.0 | Miniatures (SIMD), **sans** la crate `image` | Oui | `std` seulement |
| `jpeg-encoder` | 0.7.1 | Encodage des miniatures dans le cache disque | Oui | défaut |
| `crossbeam-channel` | 0.5.17 | Avancement du scan | Oui | défaut |
| `thiserror` | 2.0.21 | `LibraryError` | Oui | défaut |
| `redb` (dev) | 5.0.0 | **Comparaison seulement** (`examples/store_compare.rs`), pas livré | Oui | défaut |

### Application (`crates/app-desktop`, phase 3)

| Crate | Version | Pourquoi | Pur Rust ? | Features |
|---|---|---|---|---|
| `slint` / `slint-build` | 1.19.0 | UI (décision de la phase 0 : renderer logiciel seul) | Oui | `std compat-1-2 backend-winit renderer-software unstable-winit-030` (glisser-déposer, fenêtre réduite, mesure des frames) |
| `rfd` | 0.18.0 | Dialogue « Ajouter un dossier » (natif Win32 ; portail XDG sous Linux) | Oui (Windows) | défaut |
| `directories` | 6.0.0 | `%APPDATA%\onde` / `~/.local/share/onde` | Oui | — |
| `crossbeam-channel` | 0.5.17 | Threads de recherche et de pochettes | Oui | défaut |
| `windows-sys` | 0.61.2 | Priorité basse des threads de fond, délestage du working set, `GdiFlush` (mesure) | Bindings | `Win32_Foundation Win32_System_Threading Win32_Graphics_Gdi` |

**Icônes** : tracés SVG de **Material Icons** (Google, licence Apache-2.0), intégrés dans `ui/app.slint` (`global Icons`).

### Synchronisation (`crates/sync`)

| Crate | Version | Pourquoi | Pur Rust ? |
|---|---|---|---|
| `getrandom` | 0.3.4 | Codes d'appairage et jetons secrets tirés par le générateur aléatoire du système (déjà présente dans l'arbre des dépendances) | Oui (appels système) |

Réseau : `std::net` uniquement (TCP bloquant, un thread par connexion) ; pas de runtime asynchrone, pas de TLS (voir CLAUDE.md).

### Application mobile (`crates/app-mobile`)

| Crate | Version | Cible | Pourquoi | Pur Rust ? |
|---|---|---|---|---|
| `slint` (`unstable-winit-030`) | 1.19.0 | iOS | Accès à la fenêtre winit pour la couleur du texte de la barre d'état (`src/platform.rs`). Une feature, aucune crate en plus (winit est déjà là) | Oui |
| `slint` (`renderer-skia`) | 1.19.0 | iOS | Rendu Metal par Skia : **dépendance C++ acceptée par l'utilisateur pour iOS seulement** (2026-11-22) | Non (Skia) |
| `slint` (`renderer-software`) | 1.19.0 | PC | Fenêtre de test au format téléphone | Oui |
| `objc2` | 0.6.5 | iOS | Appels aux API Objective-C d'Apple | Bindings |
| `block2` | 0.6.2 | iOS | Blocs (rappels) des API d'Apple | Bindings |
| `objc2-foundation` | 0.3.2 | iOS | NSString, NSURL, notifications ; feature `NSFileManager` (capacité de l'appareil pour la carte « Stockage » des Réglages : `attributesOfFileSystemForPath` → `NSFileSystemSize`, `src/storage.rs`) ; feature `NSTimeZone` (fuseau horaire du téléphone pour « Bonjour » / « Bonsoir », `NSTimeZone.localTimeZone`, `secondsFromGMT`) : aucune crate en plus (`bitflags` 2.x était déjà dans `Cargo.lock`) | Bindings |
| `objc2-av-foundation` | 0.3.2 | iOS | `AVQueuePlayer` (lecture par le système, décodage matériel) | Bindings |
| `objc2-avf-audio` | 0.3.2 | iOS | `AVAudioSession` (lecture en arrière-plan, interruptions) | Bindings |
| `objc2-media-player` | 0.3.2 | iOS | Écran verrouillé, Centre de contrôle, boutons du casque | Bindings |
| `objc2-ui-kit` | 0.3.2 | iOS | Notifications premier plan / arrière-plan ; retour haptique des gestes (`UIImpactFeedbackGenerator` : features `UIFeedbackGenerator` et `UIImpactFeedbackGenerator`, aucune crate en plus) | Bindings |
| `objc2-core-media` | 0.3.2 | iOS | `CMTime` (position, seek) | Bindings |
| `onde-audio` | — | PC | Lecture dans la fenêtre de test | Oui |
| `windows-sys` | 0.61.2 | Windows | Heure locale de la fenêtre de test (`GetLocalTime`, `src/clock.rs`) : la bibliothèque standard ne donne que l'heure UTC. Features `Win32_Foundation`, `Win32_System_SystemInformation`. Crate déjà dans l'arbre (winit, cpal, `app-desktop`) : rien de plus à télécharger ni à compiler | Bindings |

### CLI (`crates/cli`)

| Crate | Version | Pourquoi |
|---|---|---|
| `onde-audio`, `crossbeam-channel` | — / 0.5.17 | Moteur + boucle d'événements |
| `windows-sys` | 0.61.2 | Auto-mesure du mode `bench` (`GetProcessTimes`, `GetProcessMemoryInfo`) |

### Spikes UI (phase 0) : supprimés

Les prototypes `spikes/*` (egui, iced, Slint logiciel / FemtoVG) ont servi au choix de la phase 0 puis ont été retirés du dépôt (historique git, commit `e07e5ef`). Leurs dépendances (eframe, iced, femtovg...) ne font plus partie du projet.

### Outils (`tools/*`)

| Crate | Version | Utilisée par | Pourquoi | Pur Rust ? | Features |
|---|---|---|---|---|---|
| `windows-sys` | 0.61.2 | bench | Working set privé (`PROCESS_MEMORY_COUNTERS_EX2`), temps CPU | Bindings | `Win32_Foundation`, `Win32_System_ProcessStatus`, `Win32_System_Threading` |
| `lofty` | 0.25.5 | gen-test-library | Écriture des tags + pochettes (tous formats) | Oui | défaut (`id3v2_compression_support`) |
| `hound` | 3.5.1 | gen-test-library | Écriture WAV | Oui, 0 dépendance | — |
| `flacenc` | 0.5.1 | gen-test-library | Encodage FLAC | Oui | aucune (`default-features = false`) |
| `jpeg-encoder` | 0.7.1 | gen-test-library | Pochettes JPEG générées | Oui | `std` |
| `png` | 0.18.1 | make-icon | Logo d'onde (PNG, `.ico`, `.res` écrits à la main) | Oui | aucune |

**Icône de l'exe** : `tools/make-icon` écrit directement `assets/onde.res` (format binaire des ressources Win32) ; `build.rs` le passe à l'éditeur de liens MSVC. Pas de `rc.exe`, pas de crate `winres`/`embed-resource`.

**ffmpeg 9.1** (winget `Gyan.FFmpeg`) : **outil de dev uniquement**. Il est appelé par `gen-test-library sources` pour fabriquer des clips MP3/OGG/AAC/ALAC/AIFF/Opus. Il n'est jamais lié à l'application.

## 2. Pistes pour les phases suivantes (vérifiées, pas encore ajoutées)

| Rôle | Crate | Version | État au 2026-11-21 | Décision provisoire |
|---|---|---|---|---|
| Décodage | `symphonia` | 0.6.1 | Actif. 0.6 = grosse refonte d'API (≠ tutos 0.5) | ✅ Features : `mp3 flac aac alac isomp4 vorbis ogg wav aiff pcm opt-simd` |
| Opus | `symphonia-opus` | 0.1.3 | Pur Rust mais **9 jours d’existence, 1 auteur** | ✅ **Validé par l’utilisateur** : feature cargo, `Tier::Fallback`, tests contre une référence ffmpeg |
| Sortie audio | `cpal` | 0.18.2 | Actif. 0.18 : les flux ne démarrent plus tout seuls (`play()`) | ✅ Sous Linux, lie `libasound` (C système, inévitable pour l'audio) |
| Rééchantillonnage | `rubato` | 5.1.0 | Actif, **4 versions majeures en 2026** | ✅ Épingler avec `audioadapter` |
| Ring buffer | `rtrb` | 0.4.1 | Actif, 0 dépendance. ≥ 0.4.1 obligatoire (double free corrigé) | ✅ |
| Tags (lecture) | `lofty` | 0.25.5 | Très actif | ✅ |
| Persistance | `redb` | 5.0.0 | Actif, mais 3 majeures en 15 mois (format disque changé) | ❌ Mesuré en phase 2 : 20× plus lent au chargement que le snapshot rkyv |
| Sérialisation | `rkyv` | 0.8.18 | Actif, accès zéro-copie | ✅ candidat snapshot |
| Sérialisation | `bincode` | 3.0.0 | **MORT** : la 3.0.0 est un `compile_error!`, RUSTSEC-2025-0141 | ❌ Ne pas utiliser |
| Recherche fuzzy | `nucleo-matcher` | 0.3.1 | Pas de version depuis 2024, mais « terminé » selon ses auteurs | ✅ (repli : `frizbee`) |
| Parcours dossiers | `jwalk` | 0.9.0 | **ARCHIVÉ** (2026-08) | ❌ |
| Parcours dossiers | `walkdir` | 2.5.1 | Maintenu (version du jour) | ✅ + parallélisme maison par sous-dossier |
| Surveillance | `notify` | 9.0.0 | Sortie **aujourd'hui** ; 8.2.2 encore maintenue | ⏳ Phase 5 |
| Dialogues | `rfd` | 0.18.0 | Actif. Linux : xdg-portal (pas de GTK à la compilation) | ✅ |
| JPEG | `zune-jpeg` | 0.5.15 | Actif | ✅ |
| PNG | `png` | 0.18.1 | Actif | ✅ |
| Redimensionnement | `fast_image_resize` | 6.2.0 | Actif. Ne pas activer la feature `image` | ✅ |
| Touches média / SMTC | `souvlaki` | 0.9.3 | Relancé en 10/2026. Exige un HWND ; pochette seulement via fichier | ✅ Phase 5 |
| Dossiers de données | `directories` | 6.0.0 | Repo GitHub archivé (migré sur Codeberg), stable | ✅ (repli : `etcetera`) |
| Canaux | `crossbeam-channel` | 0.5.17 | Actif. 0.5.12–0.5.14 retirées (bug) | ✅ |
| Erreurs | `thiserror` / `anyhow` | 2.0.21 / 1.0.104 | Actifs | ✅ |
| Logs | `tracing` / `tracing-subscriber` | 0.1.44 / 0.3.23 | Actifs (0.1.42 / 0.3.21 retirées) | ✅ |
