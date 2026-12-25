# CLAUDE.md — projet `onde`

Lecteur de musique **hors ligne**, **en Rust**, ultra fluide et ultra léger, sur PC (Windows) et iPhone.

**À lire en début de session :**
1. `RESUME.md` — passation complète : architecture, formats de données, synchro PC ↔ iPhone, commandes,
   problèmes déjà rencontrés et leurs solutions, limites, suite proposée.
2. `PROMPT.md` — cahier des charges d'origine (phases, budgets, format des rapports).
3. Au besoin : `PERF.md` (toutes les mesures), `DEPENDENCIES.md` (chaque crate, version, pourquoi).

## Règles de travail

- L'utilisateur débute en Rust (à l'aise en C) : expliquer chaque choix important en 2-3 phrases **en français**.
- Identifiants du code en anglais ; commentaires, docs, rapports, interface et échanges en **français**.
- Travail **par phases** (PROMPT.md §6). Fin de phase = build release + mesures + rapport (format §8) + commit git, puis **attendre le « go »**.
- **Ne jamais se fier à la mémoire pour les API des crates** : vérifier version et doc (`cargo info`, docs.rs, sources dans `~/.cargo/registry`) avant d'ajouter une dépendance. Versions épinglées (`=x.y.z`), justifiées dans `DEPENDENCIES.md`.
- Ne jamais déclarer une tâche terminée sans l'avoir compilée, lancée et testée. Dire explicitement ce qui n'a pas pu être testé (vrai iPhone, son réel, Linux...).
- Exigence impossible ou trop chère → le dire chiffres à l'appui et proposer une alternative.
- Après une modification de l'appli PC : la recompiler (`cargo build --release -p onde`) ; si l'utilisateur l'a ouverte, renommer `target\release\onde.exe` puis recompiler, et lui dire de relancer. Après une modification de l'appli iPhone : relancer la CI et lui donner le nouvel IPA.
- Commits : `git -c user.name="Quentin" -c user.email=<email de l'utilisateur> commit`, message en français ; pousser sur `origin` (dépôt **privé** `kentix2K/onde`).

## Contraintes non négociables

1. Rust : pas de WebView (Tauri, Electron...), pas de HTML/CSS/JS, pas de GC. Bindings système OK (`windows-sys`, `cpal`, `objc2-*`).
2. **Dépendance C/C++ = demander avant.** Seule exception accordée : **Skia pour iOS** (rendu Slint Metal).
3. Zéro télémétrie, **jamais Internet**. Exception accordée : la **synchro PC ↔ iPhone sur le réseau local ou par câble USB**.
4. Windows 11 x64 d'abord ; doit aussi compiler sous Linux (Fedora, testé par l'utilisateur à la fin). iPhone : iOS 17+.
5. Logique (bibliothèque, lecture, playlists, recherche, synchro) dans des crates **sans dépendance UI ni OS**.
6. Fichiers de l'utilisateur sacrés : jamais déplacés, supprimés ni réécrits (dossier eSound : **lecture seule**). Seuls les fichiers copiés par onde sur le téléphone peuvent être supprimés.
7. Interdits : `tokio` / tout runtime async, crates tirant une WebView, gros frameworks tout-en-un.

## Budgets de performance (PC, build release, bibliothèque 10k)

| Métrique | Cible | Plafond |
|---|---|---|
| RAM repos, fenêtre ouverte (working set privé) | ≤ 25 Mo | ≤ 40 Mo |
| RAM en lecture | ≤ 35 Mo | ≤ 50 Mo |
| RAM fenêtre réduite + lecture | ≤ 15 Mo | ≤ 25 Mo |
| Démarrage à froid → fenêtre interactive | ≤ 150 ms | ≤ 300 ms |
| Défilement 10k / 100k | 0 frame perdue à 400 Hz | 0 saccade à 144 Hz |
| CPU repos | 0 % | < 0,1 % |
| CPU lecture, fenêtre réduite | < 0,5 % d'un cœur | < 1 % |
| Recherche floue 10k par frappe | < 5 ms | < 16 ms |
| Scan initial / rescan 10k inchangés | ≥ 1000 fichiers/s / < 500 ms | ≥ 500/s / < 1 s |
| Seek | < 30 ms | < 50 ms |
| Binaire release | ≤ 10 Mo | ≤ 20 Mo |
| Audio | zéro craquement, gapless si possible | — |

iPhone : objectif batterie, **coût propre de l'app quasi nul en lecture** (lecture par le système,
aucun timer en arrière-plan). Mesures **outillées** (`tools/`), jamais « à l'œil » ; historique dans `PERF.md`.

## Règles de code

- Rust stable, édition 2024. `cargo fmt` + `cargo clippy --all-targets -- -D warnings` propres à chaque commit : lancer `check.ps1`. Code iPhone : aussi `cargo clippy --release --target aarch64-apple-ios -p onde-mobile -- -D warnings`.
- Pas de `unwrap()`/`expect()` en production. Un fichier corrompu est ignoré et signalé, jamais de plantage.
- `unsafe` seulement pour les appels système (Win32, API d'Apple), chacun avec `// SAFETY:`.
- Callback audio : aucune allocation, aucun verrou, aucun appel système, aucun log.
- Thread UI : jamais d'I/O, de décodage, de recherche ni de réseau. Redessin seulement quand quelque chose change.
- Aucune boucle de polling (`loop { sleep(..) }` interdit) : canaux bloquants, callbacks, timers à un coup. Les deux exceptions existantes sont documentées dans `RESUME.md` §3.2.
- Morceaux identifiés par leur **chemin**, jamais par `TrackId` (change à chaque rescan).
- `default-features = false` partout où c'est possible.

## Environnement (PC de l'utilisateur)

- i5-12600KF, 32 Go, écran 1920×1080 @ 400 Hz, **clavier AZERTY**, **Ethernet seulement** sur le réseau de l'école des Mines de Saint-Étienne (10.163.x.x/16, portail captif).
- rustc 1.100 (MSVC), VS Build Tools 2022, cibles `aarch64-apple-ios(-sim)`, ffmpeg (outil de dev), `gh` connecté (`kentix2K`), Python. Dans Git Bash : `export PATH="$USERPROFILE/.cargo/bin:$PATH"`.
- iTunes / « Apple Mobile Device Service » installé et démarré (synchro USB, Sideloadly). iPhone 15 Pro, pas de Mac, pas de WSL.
- Musique : eSound (`%APPDATA%\eSound Music`, lecture seule). Données onde : `%APPDATA%\onde`.

## Tests d'interface sans l'utilisateur

`tools/ui-test/` (`shot.ps1`, `input.ps1`, `findwin.cs`, `measure-play.ps1`). **Ne jamais capturer
l'écran** (`CopyFromScreen` capturerait ses fenêtres privées) : seulement la fenêtre d'onde par
`PrintWindow`. Données isolées (`ONDE_DATA_DIR`, `ONDE_MOBILE_DATA`) et, s'il a onde ouvert, une copie
de l'exe sous un autre nom. Les fenêtres s'ouvrent devant lui : faire vite et les fermer.

## État d'avancement (2026-12-10)

- Phases 0 à 4 (PROMPT.md) **terminées** : moteur audio, bibliothèque, interface PC, playlists / favoris / écoutes / multi-sélection / M3U8.
- Ajouts demandés par l'utilisateur : logo et thème rose, égaliseur 10 bandes, import eSound (noms, pochettes, playlists, doublons masqués), **appli iPhone** (Slint + Skia, AVQueuePlayer, CI GitHub Actions, Sideloadly), **synchro PC ↔ iPhone par câble USB** (mode utilisé) et par Wi-Fi, **paroles synchronisées** (fichiers `.lrc` récupérés sur LRCLIB par l'outil de dev `tools/fetch-lyrics.py` ; l'appli reste hors ligne — RESUME.md §9 ter).
- Décembre : corrections de lecture (fins de morceau, reprise, journal de diagnostic — RESUME.md §9 octies), geste « lire ensuite » et File d'attente, **refonte « Glace » de l'appli iPhone** (v0.2.0, RESUME.md §9 quinquies à septies ; maquettes dans `docs/design/`, à reproduire à l'identique, fonctions absentes retirées).
- 21 décembre : **appli PC aux couleurs de l'iPhone** (Minuit en mode sombre, Glace en mode clair), qui suit le mode et l'accent de Windows (RESUME.md §9 nonies).
- 22 décembre : **garde-fous de synchro** (un PC vide n'efface plus l'iPhone) et **récupération iPhone → PC** par câble (RESUME.md §9 decies).
- 25 décembre : **refonte « Obsidienne » de l'appli iPhone** (0.3.0, maquette `docs/design/obsidienne-5-ecrans.png`, paroles sous le lecteur, forme d'onde) et données retrouvées après une mise à jour (RESUME.md §9 undecies). Remplace Glace / Minuit sur iPhone ; PC inchangé.
- **En attente** : retours de l'utilisateur sur le vrai iPhone (rien n'y est encore confirmé). Ensuite : phase 5 (touches média, restauration d'état, raccourcis, surveillance des dossiers, ReplayGain, optimisation : binaire 15,6 Mo pour une cible de 10), phase 6 (distribution), Linux.
