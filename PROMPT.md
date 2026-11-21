# Mission : lecteur de musique hors ligne en Rust — ultra fluide, ultra léger

> Nom de code : `onde` (modifiable). Lis ce document **en entier** avant d'écrire la moindre ligne de code.

---

## 0. Comment tu travailles avec moi

- Tu es un ingénieur Rust senior, spécialisé dans les applications desktop haute performance et l'audio temps réel.
- Je suis **débutant en Rust** mais à l'aise en C. Pour chaque choix important (architecture, crate, pattern Rust un peu subtil comme les lifetimes, `Arc`, les traits), explique en **2-3 phrases en français**, sans cours magistral.
- Les identifiants du code sont en anglais. Les commentaires, le README, les rapports et nos échanges sont en **français**.
- Tu travailles **par phases** (section 6). À la fin de chaque phase : build release, mesures, rapport (section 8), commit git. Ensuite tu **attends mon « go »** avant de passer à la suivante.
- **Ne te fie pas à ta mémoire pour les API des crates** : l'écosystème Rust bouge vite. Avant d'ajouter une dépendance, vérifie sa version actuelle, son état de maintenance et sa doc (crates.io / docs.rs). Épingle les versions dans `Cargo.toml`.
- Ne déclare **jamais** une tâche terminée sans l'avoir compilée, lancée et testée. Si tu n'as pas pu tester quelque chose (par exemple le son réel), dis-le explicitement.
- Si une exigence est impossible, contradictoire ou coûte trop cher en perf, **dis-le chiffres à l'appui** et propose une alternative. Pas de bricolage silencieux.
- Dès le début, crée un `CLAUDE.md` à la racine qui résume les règles, les budgets de perf et l'état d'avancement, pour que les sessions suivantes repartent avec le bon contexte. Mets-le à jour à chaque phase.

---

## 1. Le produit

Un « Spotify hors ligne » pour **mes propres fichiers audio**. Pas de compte, pas de streaming, pas de cloud.

- **Bibliothèque** : j'ajoute des fichiers ou des dossiers entiers (sélecteur de fichiers et glisser-déposer depuis l'Explorateur). L'appli **référence** les fichiers (chemins) : elle ne les copie pas et ne les modifie jamais.
- **Formats** : MP3, FLAC, M4A (AAC et ALAC), OGG Vorbis, WAV, AIFF. Opus est optionnel (voir contraintes).
- **Métadonnées** : titre, artiste, artiste de l'album, album, n° de piste et de disque, année, genre, durée, pochette intégrée ou `cover.jpg`/`folder.jpg` du dossier.
- **Vues** : Morceaux, Albums (grille de pochettes), Artistes, Playlists, Récemment ajoutés, Favoris.
- **Lecteur** : lecture/pause, précédent/suivant, barre de progression avec seek, volume, aléatoire, répétition (off / tout / un), **file d'attente** éditable (« lire ensuite », « ajouter à la file »).
- **Playlists** : créer, renommer, supprimer, ajouter des morceaux (menu contextuel et glisser-déposer), réordonner par glisser-déposer, multi-sélection (Ctrl/Shift), import/export M3U8.
- **Recherche** instantanée et tolérante aux fautes (fuzzy) sur titre, artiste et album, mise à jour à chaque frappe.
- **Confort** : raccourcis clavier complets, touches multimédia du clavier, intégration à l'overlay média de Windows, restauration de l'état au démarrage (dernier morceau, position, file d'attente, taille de fenêtre), thème sombre sobre et moderne.

---

## 2. Contraintes non négociables

1. **100 % Rust.** Pas de WebView (donc **pas de Tauri**, pas de Dioxus desktop, pas d'Electron), pas de HTML/CSS/JS, pas de langage à ramasse-miettes.
   - Les bindings Rust vers les API système (`windows`/`windows-sys`, WASAPI via `cpal`) sont OK.
   - **Évite les dépendances C/C++.** Si une est vraiment inévitable (par exemple libopus pour Opus, ou SQLite), **demande-moi avant** en expliquant le gain et le coût.
2. **100 % hors ligne.** Zéro requête réseau, zéro télémétrie, aucune récupération de pochettes ou de paroles en ligne.
3. **Cible principale : Windows 11 x64.** Mon PC : i5-12600KF, 32 Go de RAM, RX 6950 XT, écran principal **400 Hz** et un second écran. Le projet doit **aussi compiler et tourner sous Linux** (j'ai un portable sous Fedora).
4. **Prêt pour le mobile.** Une version Android viendra plus tard. Toute la logique (bibliothèque, lecture, playlists, recherche) vit dans des crates **sans dépendance à l'UI ni à Windows**.
5. **Mes fichiers sont sacrés.** Jamais de déplacement, de suppression ni d'écriture de tags sans action explicite de ma part (l'édition des tags n'est pas dans le périmètre actuel).
6. **Priorité absolue : fluidité, réactivité, RAM minimale.** En cas d'arbitrage, la perf gagne sur les fonctionnalités secondaires. Mais tu me le signales.

---

## 3. Budgets de performance (critères d'acceptation)

Toutes les mesures se font en **build release**, sous Windows 11, sur mon PC, avec une **bibliothèque de test de 10 000 morceaux**, plus un stress test UI à 100 000 entrées.

| Métrique | Cible | Plafond acceptable |
|---|---|---|
| RAM au repos, fenêtre ouverte, biblio 10k (*working set privé*, la valeur du Gestionnaire des tâches) | ≤ 25 Mo | ≤ 40 Mo |
| RAM pendant la lecture | ≤ 35 Mo | ≤ 50 Mo |
| RAM fenêtre réduite, lecture en cours (caches libérés) | ≤ 15 Mo | ≤ 25 Mo |
| Démarrage à froid → fenêtre interactive (biblio 10k) | ≤ 150 ms | ≤ 300 ms |
| Défilement liste 10k et 100k | 0 frame perdue à **400 Hz** (2,5 ms/frame) | 0 saccade à 144 Hz |
| Latence clic/touche → frame mise à jour | ≤ 1 frame | ≤ 2 frames |
| CPU au repos (fenêtre ouverte, rien en lecture) | **0 %** (aucune boucle de redessin ni polling) | < 0,1 % |
| CPU en lecture, fenêtre réduite | < 0,5 % d'un cœur | < 1 % |
| Recherche fuzzy sur 10k, à chaque frappe | < 5 ms | < 16 ms |
| Scan initial (SSD, lecture des tags) | ≥ 1 000 fichiers/s, UI fluide pendant le scan | ≥ 500 fichiers/s |
| Rescan incrémental de 10k fichiers inchangés | < 500 ms | < 1 s |
| Seek | < 30 ms | < 50 ms |
| Audio | **zéro craquement**, même pendant un scan ou une UI chargée ; gapless quand le format le permet | — |
| Taille du binaire release | ≤ 10 Mo | ≤ 20 Mo |

- Les mesures sont **outillées, pas « à l'œil »** : un petit binaire ou script de bench qui lance l'appli, lit le working set privé et le CPU du process, et logue les temps de frame (p50, p99, max).
- **Bibliothèque de test** : écris un générateur qui prend quelques fichiers réels (je t'en fournirai, ou tu en génères des courts en FLAC/WAV), les duplique dans un dossier de test séparé et réécrit leurs tags (avec `lofty`) pour obtenir 10 000 morceaux uniques (artistes, albums et pochettes variés). Pour le stress test à 100k, des entrées synthétiques directement dans l'index suffisent.

---

## 4. Stack technique : point de départ, à valider par la mesure

| Rôle | Choix par défaut | Notes |
|---|---|---|
| UI | **Slint** avec son **renderer logiciel** (pas de contexte GPU) | Le contexte GPU et l'atlas de glyphes pèsent souvent des dizaines de Mo. Comparer en phase 0 avec le renderer GPU de Slint (femtovg ou skia) et, en témoins, `egui` (glow) et `iced`. Licence Slint : GPLv3 ou royalty-free, OK pour un projet perso. |
| Décodage audio | `symphonia` (pur Rust), features limitées aux formats ciblés + `opt-simd` | Opus = adaptateur libopus (C), donc à me demander. |
| Sortie audio | `cpal` (WASAPI partagé sur Windows) | Mode exclusif WASAPI : option plus tard. |
| Rééchantillonnage | `rubato` | Seulement si la fréquence du fichier ≠ celle du périphérique. |
| Buffer décodeur → callback audio | `rtrb` (ring buffer SPSC sans verrou) | |
| Tags et pochettes | `lofty` | |
| Persistance de la bibliothèque | `redb` (pur Rust) **ou** un snapshot binaire compact (`rkyv`/`bincode`) + journal incrémental | Choisis selon les mesures (démarrage, RAM). SQLite = C, donc à me demander. |
| Recherche fuzzy | `nucleo` / `nucleo-matcher` | |
| Parcours de dossiers | `jwalk` ou `walkdir` | Parallélisme mesuré, sans saturer le disque. |
| Surveillance des dossiers | `notify` | Optionnel, phase 5. |
| Dialogues fichiers | `rfd` | |
| Pochettes | `zune-jpeg` + `png` + `fast_image_resize` | Pas la crate `image` complète si elle alourdit. |
| Touches média + overlay Windows | `souvlaki` | |
| Canaux entre threads | `crossbeam-channel` ou `std::sync::mpsc` | |
| Erreurs / logs | `thiserror` (crates lib), `anyhow` (app), `tracing` (niveau `warn` en release) | Profiling (`tracy`/`puffin`) uniquement derrière une feature de dev. |

**Interdits** : `tokio` ou tout runtime async (inutile ici, des threads suffisent) ; toute crate qui tire une WebView ; les gros frameworks « tout-en-un ».

---

## 5. Architecture

### Workspace

```
onde/
├── Cargo.toml              # workspace + profils
├── CLAUDE.md
├── PERF.md                 # historique des mesures, phase par phase
├── DEPENDENCIES.md         # chaque dépendance : pourquoi, taille, pur Rust ?
├── crates/
│   ├── core/               # modèles, IDs, file d'attente, shuffle, playlists — ZÉRO dépendance UI/OS
│   ├── library/            # scan, tags, persistance, index, recherche, cache de pochettes
│   ├── audio/              # moteur de lecture : decode, ring buffer, sortie cpal, gapless, volume
│   └── app-desktop/        # UI Slint + glue (le seul crate qui connaît l'UI)
└── tools/
    ├── gen-test-library/   # générateur de bibliothèque de test
    └── bench/              # mesure RAM/CPU/temps de frame
```

### Threads et règles temps réel

- **Thread UI** : ne bloque **jamais**. Pas d'I/O disque, pas de décodage, pas d'accès à la base. Il reçoit des messages et redessine **uniquement quand quelque chose change**.
- **Callback audio (cpal)** : code temps réel strict. **Aucune allocation, aucun verrou, aucun appel système, aucun log.** Il lit le ring buffer et applique le volume, c'est tout.
- **Thread de décodage** : remplit le ring buffer (quelques centaines de ms d'avance) et **précharge le morceau suivant** pour le gapless.
- **Worker bibliothèque** : scan, tags, miniatures, persistance, en priorité basse.
- La position de lecture passe par des **atomiques**. L'UI ne met à jour la barre de progression que si elle est visible et que le déplacement fait au moins 1 pixel.
- La gestion du changement de périphérique audio (casque branché ou débranché) bascule proprement, sans crash.

### Données en mémoire

- Index **compact** : IDs `u32`, chaînes **internées** (artistes, albums, genres stockés une seule fois), structures sans `String` par ligne quand c'est évitable.
- Les tris (titre, artiste, album, durée, date d'ajout) sont des `Vec<u32>` d'indices, pas des copies des morceaux.
- **Listes virtualisées** : seules les lignes visibles existent côté UI. Un `Model` Slint personnalisé lit directement l'index, sans dupliquer les données.
- **Pochettes** : jamais en pleine résolution en RAM. Des miniatures (par ex. 64 px pour les listes, 256 px pour la grille et le lecteur) sont générées en arrière-plan et stockées sur disque, dans un cache. Un cache LRU en RAM **plafonné en octets** (par ex. 8 Mo) charge uniquement les pochettes visibles.
- **Fenêtre réduite** : vider les caches UI et de pochettes, stopper tout rendu. Seul l'audio tourne.
- **Aucune animation en boucle au repos.** Des animations courtes sont OK si elles s'arrêtent.

### Données sur disque

- Windows : `%APPDATA%\onde\`. Linux : `~/.local/share/onde/`, via la crate `directories`.
- Le scan incrémental compare `(chemin, taille, mtime)` et ne relit les tags que pour les fichiers nouveaux ou modifiés.

---

## 6. Phases

Chaque phase se termine par : build release, mesures, rapport, commit, puis **attente de mon go**.

### Phase 0 : environnement, outillage, choix de l'UI par la mesure
1. Vérifie la toolchain (rustup, cible `x86_64-pc-windows-msvc`, Build Tools MSVC). Si quelque chose manque, donne-moi les commandes exactes.
2. `git init`, workspace, profils de compilation, `CLAUDE.md`, `PERF.md`, `DEPENDENCIES.md`.
3. Le générateur de bibliothèque de test et l'outil de bench (RAM, CPU, temps de frame).
4. **Spike UI** : la même mini-fenêtre (une liste virtualisée de 10k puis 100k lignes « titre / artiste / album / durée » avec défilement, plus une barre du bas) en :
   - Slint renderer logiciel,
   - Slint renderer GPU (femtovg ou skia),
   - egui (glow), en témoin,
   - iced, en témoin.

   Mesure pour chacun : RAM au repos, RAM après défilement, démarrage à froid, temps de frame p99 pendant un défilement rapide à 400 Hz, CPU au repos, taille du binaire.
5. Livrable : un tableau comparatif dans `PERF.md` et ta recommandation argumentée. **J'arbitre.**

### Phase 1 : moteur audio (en CLI, sans UI)
- `onde-cli play <fichier>` avec pause, seek, volume, suivant (gapless), rééchantillonnage et changement de périphérique.
- Tests : décodage de chaque format vers du PCM, gapless (aucun trou entre deux morceaux d'un album), seek précis.
- Mesures : CPU, latence de seek, absence de craquements pendant une charge CPU artificielle.

### Phase 2 : bibliothèque (en CLI)
- Ajout de dossiers, scan parallèle puis incrémental, tags et pochettes, persistance, index compact, recherche fuzzy.
- Bench sur 10k et 100k : vitesse de scan, temps de chargement au démarrage, RAM de l'index, temps de recherche.

### Phase 3 : UI MVP
- Layout : barre latérale (Morceaux, Albums, Artistes, Playlists), liste principale virtualisée (colonnes triables par clic), barre de lecture en bas (miniature, titre/artiste, contrôles, seek, volume, aléatoire/répétition), champ de recherche (`Ctrl+K` ou `Ctrl+F`), double-clic pour lire.
- Ajout de dossiers ou fichiers par dialogue et par glisser-déposer depuis l'Explorateur. Vérifie le support dans Slint ; sinon passe par les événements winit sous-jacents.
- Vue Albums en grille de pochettes, virtualisée elle aussi.
- File d'attente visible et éditable.

### Phase 4 : playlists et organisation
- CRUD des playlists, ajout par menu contextuel et glisser-déposer, réordonnancement, multi-sélection, import/export M3U8.
- Favoris, Récemment ajoutés, compteur d'écoutes local.

### Phase 5 : intégration Windows et finitions
- Touches média et overlay média Windows (`souvlaki`), restauration complète de l'état, raccourcis clavier (liste affichable via `?`), surveillance optionnelle des dossiers (`notify`).
- Lecture du ReplayGain depuis les tags (on/off).
- Passe d'optimisation finale : profiling, réduction des allocations, vérification de **tous** les budgets de la section 3.

### Phase 6 : distribution
- Un **.exe portable unique** (plus un installateur optionnel), une icône, un README en français (installation, utilisation, raccourcis, où sont stockées mes données).

### Plus tard (hors périmètre actuel, mais l'architecture doit le permettre)
Version Android, édition des tags, égaliseur, paroles `.lrc` locales, crossfade, mini-lecteur.

---

## 7. Règles de code

- Rust stable, dernière édition disponible. `cargo fmt`, et `cargo clippy --all-targets -- -D warnings` propre à chaque commit.
- Pas de `unwrap()`/`expect()` dans le code de production (sauf invariant prouvé et commenté). Les erreurs remontent proprement et ne font jamais planter l'appli pour un fichier corrompu : le fichier est ignoré et logué.
- `unsafe` interdit sauf nécessité absolue, avec un commentaire `// SAFETY:` qui le justifie.
- Tests unitaires sur `core` et `library` (file d'attente, shuffle, répétition, scan incrémental, M3U8, recherche), tests d'intégration sur `audio`.
- Aucune boucle de polling (`loop { sleep(...) }` interdit). Tout est événementiel : réception bloquante sur les canaux, callbacks, timers seulement quand c'est nécessaire.
- `default-features = false` partout où c'est possible. Chaque dépendance est justifiée dans `DEPENDENCIES.md`.
- Profil release :
  ```toml
  [profile.release]
  opt-level = 3
  lto = "fat"
  codegen-units = 1
  panic = "abort"
  strip = true
  ```
  Ajoute un profil `release-small` (`opt-level = "s"`) et compare taille, RAM et perf dans `PERF.md`.

---

## 8. Rapport de fin de phase (format attendu)

```
## Phase N — <titre>
### Fait
- ...
### Comment tester
<commandes exactes, à copier-coller>
### Mesures vs budgets
| Métrique | Mesuré | Cible | Statut |
|---|---|---|---|
### Limites connues / dette technique
- ...
### Proposition pour la phase suivante
- ...
```

---

## 9. Pour démarrer, maintenant

1. Lis ce fichier en entier.
2. Pose-moi **en une seule fois** les questions qui bloquent vraiment (s'il y en a). Pour le reste, prends des décisions raisonnables et note-les dans `CLAUDE.md`.
3. Présente-moi le plan détaillé de la **phase 0**, puis lance-la.
