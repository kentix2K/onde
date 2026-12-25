# PERF.md — historique des mesures

Mesures en **build release**, Windows 11 (build 26300), PC de référence : i5-12600KF, 32 Go, RX 6950 XT, écran 1920×1080 @ **400 Hz**. Outillage : `tools/bench` (`onde-bench`). Budgets : `CLAUDE.md` / `PROMPT.md` §3.

## Méthode (phase 0)

- **Démarrage** : temps entre `spawn()` et la ligne `READY` que l'appli écrit sur stdout après sa première frame. Médiane de 5 lancements (3 au second tour). Le cache disque est **chaud** : un vrai démarrage à froid demande un redémarrage du PC, à refaire en phase 5.
- **RAM** : `PROCESS_MEMORY_COUNTERS_EX2.PrivateWorkingSetSize`, c'est-à-dire la colonne « Mémoire » du Gestionnaire des tâches. Validée une fois contre le compteur WMI `WorkingSetPrivate` : 8,92 Mo des deux côtés. Mesurée 2 s après `READY`, puis 2 s après la fin du défilement.
- **CPU au repos** : `GetProcessTimes` sur 10 s (20 s au second tour), en % d'un cœur. ⚠️ La granularité est de 15,6 ms, donc la résolution vaut 0,16 % sur 10 s et 0,31 % sur 5 s. « 0,000 % » signifie qu'aucun tick n'a été consommé sur la fenêtre de mesure.
- **Défilement** : piloté par l'appli elle-même, à 24 000 px/s en aller-retour pendant 5 s (environ 860 lignes/s). Chaque frame déplace donc toute la liste.
  - **Intervalle** : temps entre deux frames ; c'est la seule métrique comparable entre toolkits.
  - **Frames perdues** : intervalle supérieur à 1,5 période, soit plus de 3,75 ms à 400 Hz et plus de 10,4 ms à 144 Hz.
  - **Travail par frame** : sa définition dépend du toolkit, donc **pas comparable directement**.
    - Slint logiciel : rendu + présentation GDI (`GdiFlush` compris), sur le CPU.
    - Slint FemtoVG : rendu + swap, **attente de la vsync comprise** (environ 2,45 ms).
    - egui : `cpu_usage` d'eframe, CPU seulement, sans GPU ni vsync.
    - iced : non exposé.
- **Données** : bibliothèque synthétique identique pour tous les spikes (`spike-common`). Lignes de 28 px, 4 colonnes, barre du bas.

## Phase 0 — comparatif des spikes UI

> Les spikes et leurs résultats bruts (`bench-results/phase0*.jsonl`) ont été supprimés du dépôt après le choix de Slint ; ils restent dans l'historique git (commit `e07e5ef`). Les chiffres ci-dessous sont la trace de ce choix.

Fenêtre 1280×800 sauf mention. Tour 1 = `phase0.jsonl` ; tour 2 = `phase0-round2.jsonl`. La métrique « frames perdues » n'existait qu'à partir du tour 2 (« — » au tour 1).

| Config | Lignes | Fenêtre | Binaire | Démarrage médian (min–max) | RAM repos | RAM après défilement | CPU repos | Travail/frame p50 / p99 / max | Intervalle p99 | Frames perdues 400 Hz | Frames perdues 144 Hz |
|---|---|---|---|---|---|---|---|---|---|---|---|
| slint-software | 10k | 1280x800 | 9.1 Mo | 88 ms (84–90) | 8.9 Mo | 9.2 Mo | 2.031 % ¹ | 1.33 / 2.17 / 2.67 ms | 2.76 ms | — | — |
| slint-software-small | 10k | 1280x800 | 7.8 Mo | 83 ms (79–435) | 8.9 Mo | 9.3 Mo | 0.000 % | 1.68 / 3.68 / 6.66 ms | 3.77 ms | — | — |
| slint-femtovg | 10k | 1280x800 | 8.9 Mo | 307 ms (279–992) | 121.6 Mo | 128.1 Mo | 0.000 % | 2.45 / 2.71 / 4.47 ms (vsync) | 2.84 ms | — | — |
| egui-glow | 10k | 1280x800 | 4.5 Mo | 172 ms (168–418) | 94.7 Mo | 98.0 Mo | 0.000 % | 0.23 / 0.40 / 4.70 ms (CPU) | 2.80 ms | — | — |
| egui-glow-small | 10k | 1280x800 | 4.0 Mo | 179 ms (171–366) | 94.3 Mo | 97.6 Mo | 0.000 % | 0.24 / 0.50 / 9.06 ms (CPU) | 2.82 ms | — | — |
| iced-wgpu | 10k | 1280x800 | 7.1 Mo | 414 ms (410–896) | 126.1 Mo | 122.6 Mo | 0.000 % | non mesurable | 3.10 ms | — | — |
| iced-tiny-skia | 10k | 1280x800 | 7.1 Mo | 91 ms (87–95) | 11.0 Mo | 11.2 Mo | 0.000 % | non mesurable | **24.95 ms (≈ 76 fps)** | — | — |
| slint-software | 100k | 1280x800 | 9.1 Mo | 106 ms (105–127) | 23.8 Mo ² | 24.1 Mo | 0.000 % | 1.36 / 2.74 / 4.97 ms | 3.82 ms ³ | — | — |
| slint-software-small | 100k | 1280x800 | 7.8 Mo | 102 ms (101–107) | 23.8 Mo | 24.1 Mo | 0.000 % | 1.61 / 2.92 / 5.37 ms | 3.09 ms | — | — |
| slint-femtovg | 100k | 1280x800 | 8.9 Mo | 331 ms (298–332) | 104.8 Mo | 142.7 Mo | 0.000 % | 2.44 / 2.65 / 4.08 ms (vsync) | 2.73 ms | — | — |
| egui-glow | 100k | 1280x800 | 4.5 Mo | 192 ms (190–193) | 91.2 Mo | 106.1 Mo | 0.000 % | 0.21 / 0.38 / 4.70 ms (CPU) | 2.68 ms | — | — |
| egui-glow-small | 100k | 1280x800 | 4.0 Mo | 194 ms (191–194) | 91.1 Mo | 106.4 Mo | 0.000 % | 0.25 / 0.40 / 8.76 ms (CPU) | 2.71 ms | — | — |
| iced-wgpu | 100k | 1280x800 | 7.1 Mo | 418 ms (416–426) | 124.9 Mo | 130.8 Mo | 0.000 % | non mesurable | 3.03 ms | — | — |
| iced-tiny-skia | 100k | 1280x800 | 7.1 Mo | 109 ms (107–112) | 19.1 Mo | 19.2 Mo | 0.000 % | non mesurable | **26.34 ms** | — | — |
| slint-software-idle1 | 10k | 1280x800 | 9.1 Mo | 471 ms ¹ | 8.9 Mo | 9.2 Mo | 9.140 % ¹ | 1.28 / 2.11 / 2.72 ms | 2.78 ms | 0 / 1262 | 0 / 1262 |
| slint-software-idle2 | 10k | 1280x800 | 9.1 Mo | 85 ms | 9.0 Mo | 9.2 Mo | 0.000 % | 1.34 / 2.63 / 12.10 ms | 2.92 ms | 5 / 1206 | 1 / 1206 |
| slint-software-idle3 | 10k | 1280x800 | 9.1 Mo | 93 ms | 8.9 Mo | 9.2 Mo | 0.000 % | 1.24 / 1.94 / 4.01 ms | 2.76 ms | 1 / 1215 | 0 / 1215 |
| slint-software-1920 | 10k | **1920x1040** | 9.1 Mo | 101 ms (95–102) | 12.9 Mo | 13.3 Mo | 0.000 % | 1.79 / **4.12** / 7.04 ms | 4.27 ms | **132 / 1799** | 0 / 1799 |
| slint-femtovg-1920 | 10k | 1920x1040 | 8.9 Mo | 339 ms (327–681) | 89.9 Mo | 128.2 Mo | 0.000 % | 2.46 / 2.79 / 6.25 ms (vsync) | 2.86 ms | 5 / 1997 | 0 / 1997 |
| egui-glow-1920 | 10k | 1920x1040 | 4.5 Mo | 195 ms (189–522) | 84.1 Mo | 98.4 Mo | 0.000 % | 0.23 / 0.56 / 4.81 ms (CPU) | 2.80 ms | 3 / 1997 | 0 / 1997 |
| slint-software-1920 | 100k | **1920x1040** | 9.1 Mo | 112 ms (110–135) | 27.8 Mo | 28.0 Mo | 0.000 % | 1.80 / **3.96** / 6.17 ms | 4.06 ms | **70 / 1864** | 0 / 1864 |
| slint-femtovg-1920 | 100k | 1920x1040 | 8.9 Mo | 340 ms (326–344) | 104.7 Mo | 143.4 Mo | 0.000 % | 2.45 / 3.01 / 8.15 ms (vsync) | 3.14 ms | 9 / 1987 | 0 / 1987 |
| egui-glow-1920 | 100k | 1920x1040 | 4.5 Mo | 199 ms (191–199) | 92.3 Mo | 106.4 Mo | 0.000 % | 0.24 / 0.41 / 4.74 ms (CPU) | 2.74 ms | 2 / 2000 | 0 / 2000 |
| slint-software-rep1 | 100k | 1280x800 | 9.1 Mo | 113 ms (111–130) | 23.8 Mo | 24.1 Mo | 0.000 % | 1.39 / 3.12 / 7.16 ms | 3.22 ms | 10 / 1987 | 0 / 1987 |
| slint-software-rep2 | 100k | 1280x800 | 9.1 Mo | 109 ms (107–115) | 23.9 Mo | 24.1 Mo | 0.000 % | 1.29 / 1.98 / 2.40 ms | 2.77 ms | 0 / 2039 | 0 / 2039 |

¹ **Premier lancement d'un exe fraîchement compilé** : Windows (vraisemblablement Defender) le scanne, d'où un démarrage lent et du CPU attribué au processus. Reproduit volontairement avec une copie neuve de l'exe : 887 ms et 0,6 % au 1ᵉʳ lancement, puis 87 ms et 0,000 % au 2ᵉ. Ce n'est pas un comportement de l'appli.
² La RAM à 100k est gonflée par le **spike lui-même** : les chaînes y sont stockées deux fois (`String` + `SharedString`), soit environ 10-15 Mo pour 100k titres. L'index réel de la phase 2 les internera une seule fois.
³ Un blocage isolé de 506 ms au tour 1, non reproduit dans les deux répétitions (rep1 : 7,7 ms max ; rep2 : 2,9 ms max). Cause probablement extérieure (activité système) ; à surveiller.

### Lecture des résultats

| Critère (budget) | Slint logiciel | Slint FemtoVG | egui glow | iced wgpu | iced tiny-skia |
|---|---|---|---|---|---|
| RAM repos 10k (≤ 25, plafond 40 Mo) | ✅ 8,9 – 12,9 | ❌ 90 – 122 | ❌ 84 – 95 | ❌ 126 | ✅ 11 |
| Démarrage (≤ 150, plafond 300 ms) | ✅ 85 – 112 | ❌ 307 – 340 | ⚠️ 172 – 199 | ❌ 414 | ✅ 91 – 109 |
| CPU repos (0 %) | ✅ 0,000 % ¹ | ✅ | ✅ | ✅ | ✅ |
| 400 Hz, 0 frame perdue, 1280×800 | ⚠️ 0 – 10 / 2 000 | ✅ ~0 | ✅ ~0 | ✅ ~0 | ❌ 76 fps |
| 400 Hz, 0 frame perdue, 1920×1040 | ❌ 70 – 132 / 1 850 (4 – 7 %) | ✅ 5 – 9 | ✅ 2 – 3 | non mesuré | ❌ |
| 144 Hz, 0 saccade (plafond) | ✅ 0 | ✅ | ✅ | ✅ | ❌ |
| Binaire (≤ 10 Mo) | ✅ 9,1 | ✅ 8,9 | ✅ 4,5 | ✅ 7,1 | ✅ 7,1 |

**`release` contre `release-small`** : `opt-level = "s"` gagne 1,3 Mo sur Slint (9,1 → 7,8 Mo) et 0,5 Mo sur egui, sans changement de RAM. En revanche, le travail par frame de Slint logiciel se dégrade de 20 à 70 % (p99 à 10k : 2,17 → 3,68 ms). On garde `release` (`opt-level = 3`).

**Constat principal** : tous les renderers GPU coûtent entre **84 et 143 Mo** de working set privé sur ce PC (pilote AMD OpenGL/DX et atlas de glyphes), soit 2 à 3,5 fois le plafond de 40 Mo. Seuls les renderers logiciels tiennent le budget RAM. Parmi eux, seul Slint tient la cadence ; tiny-skia plafonne à 76 fps.

## Phase 1 — moteur audio (CLI)

Mesures en build release, faites avec `onde-cli bench`, qui mesure son propre processus par `GetProcessTimes` et `PrivateWorkingSetSize`. Fenêtres de 60 s, soit une résolution CPU de 0,026 %. Scripts : `tools/run-bench-phase1*.sh`.
Périphériques : « Haut-parleurs Realtek » (mix WASAPI à **192 kHz**, blocs de 1 920 trames) et casque USB HyperX (48 kHz, blocs de 480 trames). Les sources à 44,1 kHz sont donc **toujours rééchantillonnées**, vers 48 ou 192 kHz.

### Tour final (après correction de la fuite mémoire, Realtek 192 kHz)

| Lecture (60 s) | CPU (% d'un cœur) | RAM (WS privé) | Coupures |
|---|---|---|---|
| AAC réel (eSound), essai 1 / 2 / 3 | 0,156 / 0,182 / 0,338 % | 3,7 Mo | 0 |
| FLAC 2 min, essai 1 / 2 | 0,338 / 0,443 % | 3,6 Mo | 0 |
| FLAC album 28 pistes de 4 s (27 jonctions gapless) | 0,339 % | 4,0 Mo | 0 |
| Opus 2 min (48 kHz → 192 kHz) | 0,417 % | 3,6 Mo | 0 |
| MP3 320k 2 min | 0,391 % | 3,7 Mo | 0 |
| **En pause** (flux suspendu) | **0,000 %** | 3,3 Mo | — |

### Seek (moteur prêt = de la commande au nouveau tampon plein)

| Fichier | Seeks | p50 | max |
|---|---|---|---|
| AAC réel | 50 | 1,04 ms | 2,29 ms |
| AAC réel (2ᵉ fichier) | 50 | 1,12 ms | 2,20 ms |
| FLAC 2 min | 50 | 1,50 ms | 2,67 ms |
| MP3 2 min | 50 | 1,87 ms | 3,02 ms |
| Opus 2 min | 50 | 2,46 ms | 3,38 ms |

Latence perçue = moteur prêt (≤ 3,4 ms) + au plus un bloc WASAPI (10 ms à 48 kHz) + la latence du périphérique. On reste nettement sous le budget de 30 ms, mais **la latence perçue n'est pas mesurée de bout en bout**.

### Coupures sous charge CPU artificielle

16 threads de calcul, autant que de cœurs logiques, tournent dans le processus pendant 60 s :

| Lecture | Coupures |
|---|---|
| AAC réel, sur le casque à 48 kHz | **0** |
| FLAC album, sur Realtek à 192 kHz | **0** |

Le premier test de charge sur l'album FLAC, au tour 1, n'est pas compté : les FLAC de test étaient alors illisibles, donc rien n'était joué.

### Coût de décodage pur (`onde-cli speed`, hors carte son)

| Format | × temps réel à la fréquence d'origine | % d'un cœur | Avec rééchantillonnage à 48 kHz |
|---|---|---|---|
| FLAC 44,1 kHz | ≈ 1 360× | 0,07 % | 0,12 % |
| MP3 320k | ≈ 1 360× | 0,07 % | 0,12 % |
| AAC | ≈ 1 950× | 0,05 % | 0,10 % |
| Vorbis | ≈ 1 360× | 0,07 % | 0,12 % |
| Opus (`symphonia-opus`) | ≈ 545× | 0,18 % | — |

La précision est limitée (quelques ticks de 15,6 ms par mesure), seul l'ordre de grandeur est fiable. Le reste du CPU en lecture (0,1 à 0,3 %) vient du flux WASAPI (100 callbacks par seconde) et des réveils du moteur (environ 8 par seconde).

### Bugs trouvés par les mesures (corrigés)

- **Fuite mémoire** : le tampon intermédiaire du pipeline gardait tout l'historique décodé, environ 23 Mo par minute. La RAM montait à 31-77 Mo après 60 s ; elle est maintenant de **3,6-4,0 Mo**. Un test de non-régression a été ajouté, et vérifié : sans le correctif, il échoue avec 5,3 millions d'échantillons.
- **Erreur d'arrondi flottant** dans la longueur rééchantillonnée : une trame de trop par morceau. Calcul passé en entiers.
- **Bibliothèque de test** : les FLAC de `flacenc` ont un STREAMINFO non conforme et symphonia les refusait (2 366 FLAC illisibles). Le générateur est corrigé ; les 10 000 morceaux sont maintenant tous lisibles (`onde-cli probe`).

### Tours précédents (pour mémoire, avant correctifs)
- Tour 1 : CPU de 0,26 à 1,04 % ; RAM de 6 à 11 Mo, gonflée par la fuite ; FLAC illisibles.
- Tour 2 : CPU de 0,31 à 0,61 % ; RAM de 26 à 77 Mo à cause de la fuite.

## Phase 2 — bibliothèque (CLI)

Mesures en build release avec `onde-cli lib scan|bench` et l'exemple `store_compare`. La bibliothèque de test fait 10 007 morceaux : 10 000 générés, plus 7 FLAC tronqués volontairement, qui restent lisibles jusqu'à leur point de coupure. L'index synthétique de 100k est construit directement en mémoire, sans fichiers.

### Scan

| Scan | Fichiers | Durée | Débit | Remarque |
|---|---|---|---|---|
| Initial, bibliothèque de test 10k | 10 021 | 183 ms | 54 770 fichiers/s | ⚠️ cache disque **chaud** (fichiers tout juste générés) |
| **Initial, vrais fichiers eSound** (13 Go, MP4) | 3 629 | 2 160 ms | **1 680 fichiers/s** | cache majoritairement **froid** ; **pendant une lecture audio : 0 coupure** |
| Incrémental, 10k inchangés | 10 021 | **56-60 ms** | — | parcours 45-49 ms, construction 8-9 ms |
| Incrémental, eSound inchangé | 3 629 | 7 ms | — | |
| Miniatures, 726 albums (64 + 256 px) | — | 1 101 ms puis 59 ms | — | 8 threads ; 2ᵉ passe : déjà en cache |

- Exactitude : **10 000/10 000 morceaux** ont exactement les tags attendus (`onde-cli lib verify` face au manifeste du générateur).
- Fichiers refusés sans crash : les 14 fichiers corrompus de la bibliothèque de test et les 76 fichiers vides d'eSound.

### Index, chargement, RAM

| Mesure | 10k | 100k |
|---|---|---|
| Fichier d'index (rkyv) | 1,46 Mo | 12,2 Mo |
| Chargement complet, tris compris | **1,1 ms** (p50 sur 20) | **9,0 ms** |
| RAM de l'index (données) | **1,46 Mo** | 12,2 Mo |
| WS privé du processus après chargement | 2,2 Mo | 13,0 Mo |
| Index de vocabulaire (fautes de frappe), construit au 1er besoin | 7 ms, 1,0 Mo | 60 ms, 8,0 Mo |

### Recherche (un seul `Searcher`, frappe par frappe sur 30 noms réels d'albums et d'artistes)

| Mesure | 10k | 100k |
|---|---|---|
| Par frappe : p50 / p99 / max | **0,61 / 3,96 / 5,08 ms** | 4,5 / 12,1 / 14,6 ms |
| Première lettre seule (la requête qui trouve le plus) : p50 / max | 2,60 / 2,95 ms | 10,1 / 11,2 ms |
| Fautes de frappe (deux lettres inversées) | **26/26 retrouvées**, p50 2,6 ms | 26/26, p50 8,8 ms |

Avant optimisation, la passe « fautes de frappe » parcourait tous les morceaux, avec un p99 de 77 ms à 10k et 2,2 s à 100k. Elle passe désormais par un index de vocabulaire. Au-delà de 16 384 candidats, la passe fuzzy est répartie sur 8 cœurs.

### Persistance : rkyv contre redb (`cargo run --release -p onde-library --example store_compare`)

| | Écriture | Fichier | Chargement prêt à l'emploi |
|---|---|---|---|
| **rkyv**, 10k | 3 ms | 1,3 Mo | **0,8 ms** |
| redb, 10k | 22 ms | 2,4 Mo | 17,3 ms (lecture + reconstruction de l'index) |
| **rkyv**, 100k | 17 ms | 12,8 Mo | **7,9 ms** |
| redb, 100k | 110 ms | 35,7 Mo | 158,8 ms |

**Choix : snapshot rkyv.** Il charge 20 fois plus vite et prend 3 fois moins de place. Le « journal incrémental » est inutile, puisque réécrire tout l'index ne coûte que 3 ms à 10k.

### Bugs trouvés et corrigés pendant la phase
- La passe « fautes de frappe » était trop lente (voir plus haut).
- Le cache de scores de la recherche occupait une case par chaîne du pool et par mot (environ 5 Mo par frappe à 100k). Il est remplacé par une table limitée aux champs partagés.
- **Albums multi-disques** : leur pochette `cover.jpg` (rangée dans le dossier de l'album, au-dessus de `CD 1/`) était ignorée, soit 33 albums sans pochette. Corrigé et testé.

## Phase 3 — interface (MVP)

Application réelle `onde.exe` (Slint 1.19, renderer logiciel) avec la bibliothèque de test de 10 007 morceaux. Données de test isolées par `ONDE_DATA_DIR=target\bench-data`, donc les vraies données ne sont pas touchées. Mesures par `onde-bench` (protocole `READY` / `FRAMES`) et par `%TEMP%\measure-play.ps1` (compteur WMI `WorkingSetPrivate` + `TotalProcessorTime`). Un rescan complet de fond est lancé à chaque démarrage, et il est inclus dans les mesures.

| Métrique | 1280×800 | 1920×1040 | Cible / plafond | Statut |
|---|---|---|---|---|
| Démarrage → première frame (médiane) | **113 ms** (102–127) | 126 ms (121–441 ¹) | ≤ 150 / 300 ms | ✅ |
| RAM au repos, 10k morceaux | **13,3 Mo** | 17,3 Mo | ≤ 25 / 40 Mo | ✅ |
| CPU au repos (20 s) | **0,000 %** | 0,000 % | 0 % | ✅ |
| Défilement : travail par frame p50 / p99 / max | 1,08 / 2,45 / 4,29 ms | 1,55 / 3,34 / 4,42 ms | — | |
| Défilement : frames perdues à 400 Hz | **3 / 2 021** | **5 / 1 950** (0,26 %) | 0 | ⚠️ quasi |
| Défilement : frames perdues à 144 Hz | 0 | 0 | 0 (plafond) | ✅ |
| RAM en lecture, fenêtre visible | 14,7–15,5 Mo | — | ≤ 35 / 50 Mo | ✅ |
| CPU en lecture, fenêtre visible | 0,52–0,73 % | — | — | |
| RAM en lecture, **fenêtre réduite** | **9,0 Mo** | — | ≤ 15 / 25 Mo | ✅ |
| CPU en lecture, fenêtre réduite (régime stable) | **0,31 %** | — | < 0,5 / 1 % | ✅ |
| Binaire `onde.exe` | 13,9 Mo | — | ≤ 10 / 20 Mo | ⚠️ au-dessus de la cible |

¹ Premier lancement après compilation (scan Defender, voir phase 0).

- La lecture se mesure sur des morceaux de 4 s, ce qui est un pire cas : un changement de morceau et de pochette toutes les 4 s.
- **Fenêtre réduite** : les caches d'images sont vidés, le timer de progression est arrêté et le rendu aussi. Le working set est ensuite délesté (`SetProcessWorkingSetSize`). Sans ce délestage, la RAM restait à 15,6 Mo, car l'allocateur garde la mémoire libérée. Avec, elle descend à **9,0 Mo**. Juste après la réduction, le CPU monte brièvement à 0,52 %, le temps que les pages utiles reviennent ; le régime stable est de 0,31 %.
- Défilement : à 1920×1040, l'appli réelle perd **5 frames sur 1 950** à 400 Hz, contre 70 à 132 pour le spike de la phase 0. Ses lignes sont plus simples (pas de fond alterné par rectangle, etc.).

## Avant la phase 4 — logo, égaliseur, import eSound (2026-11-22)

| Mesure | Résultat | Commentaire |
|---|---|---|
| Démarrage → première frame (médiane de 6) | **126,6 ms** (106–129) | ≤ 150 ms ✅ |
| RAM au repos, 10k | **12,6 Mo** | ≤ 25 Mo ✅ |
| CPU au repos | 0,000 % | ✅ |
| Défilement 1280×800 à 400 Hz | 2 frames perdues / 2 045, travail p99 2,52 ms | 0 à 144 Hz ✅ |
| Binaire `onde.exe` | 14,3 Mo (14 997 504 octets) | +0,4 Mo (icône 10 ko, égaliseur, lecteur SQLite) ; cible 10 Mo ⚠️ |
| CPU en lecture, AAC 44,1 kHz → 48 kHz, égaliseur coupé / « Rock » (10 bandes) | 0,13–0,23 % / 0,42–0,47 % | `onde-cli bench --secs 60 --eq Rock` ; surcoût ≈ 0,25 % d'un cœur, **nul quand l'égaliseur est coupé ou plat** |
| Import eSound (base SQLite 12,7 Mo, 3 629 fichiers) | **36 ms** | 3 594 morceaux identifiés, 3 592 avec pochette, 13 playlists |

- Égaliseur calculé à la fréquence du fichier (avant rééchantillonnage), en `f64`, une seule passe par canal.
- Les mesures de CPU en lecture varient de ±0,1 % d'un essai à l'autre (granularité de `GetProcessTimes` + décodage) : le surcoût de l'égaliseur est un ordre de grandeur, pas une valeur précise.

## Phase 4 — playlists, favoris, écoutes (2026-11-22)

Bibliothèque de test (10 007 morceaux, `target\bench-data`) ; défilement automatique 5 s.

| Mesure | 1280×800 | 1920×1040 | Cible | Statut |
|---|---|---|---|---|
| Démarrage → première frame (médiane de 8) | 120–129 ms (min 106) | 112 ms | ≤ 150 ms | ✅ (+≈10 ms par rapport à la phase 3) |
| RAM au repos | **12,9–14,2 Mo** | 18,6 Mo | ≤ 25 Mo | ✅ |
| CPU au repos | 0,000 % | 0,000 % | 0 % | ✅ |
| Défilement : travail p50 / p99 | 1,30 / 2,49 ms | 1,82 / 2,77 ms | — | |
| Frames perdues à 400 Hz | 1 à 4 / ~2 020 | 4 / 2 020 | 0 | ⚠️ quasi |
| Frames perdues à 144 Hz | 0 | 0 | 0 | ✅ |
| Binaire | 14,65 Mo | | ≤ 10 Mo | ⚠️ |

Vraie bibliothèque de l'utilisateur (copie de `%APPDATA%\onde` : 3 553 morceaux eSound, AAC, 13 playlists importées), `measure-real.ps1` :

| Mesure | Résultat | Cible |
|---|---|---|
| RAM au repos | 13,3 Mo | ≤ 25 Mo ✅ |
| RAM en lecture, fenêtre visible | 16,2 Mo (CPU 0,37 %) | ≤ 35 Mo ✅ |
| RAM en lecture, fenêtre réduite | **8,6 Mo** | ≤ 15 Mo ✅ |
| CPU en lecture, fenêtre réduite | 0,52 % | < 0,5 % ⚠️ (plafond 1 % ✅) |

- **Index chemin → morceau** : une première version gardait les 10 000 chemins en `String` (+2,7 Mo au repos, 15,8 Mo). Remplacée par des empreintes FNV-1a de 64 bits vérifiées à la lecture (`pathindex.rs`) : retour à 13 Mo.
- Le CPU fenêtre réduite sur les fichiers AAC (0,52 %) est un peu plus élevé que sur les MP3 de test (0,31 % en phase 3) : décodage AAC + rééchantillonnage 44,1 → 48 kHz. À revoir dans la passe d'optimisation de la phase 5.

## Contrôle complet (2026-12-05) — après synchro, vitesse, pochettes 600 px

Bibliothèque de test (10 007 morceaux, `targetench-data`), `tools/bench-app.sh`, `measure-play.ps1`, `tools/bench-audio.sh`.

**Régression trouvée et corrigée** : la liste de synchronisation iPhone (`Snapshot`) était construite à chaque démarrage, même sans téléphone. RAM au repos 21,1 Mo (1280×800) et 26,8 Mo (1920×1040, au-dessus de la cible de 25), plus un pic de CPU au lancement (préparation des pochettes 600 px). Elle n'est plus construite qu'à la demande d'un téléphone, et oubliée quand il est débranché (`sync_host.rs`).

| Mesure | Avant correction | Après correction | Cible / plafond | Statut |
|---|---|---|---|---|
| Démarrage → première frame (médiane de 8), 1280×800 / 1920×1040 | — (mesure perturbée) / 146 ms | **94 ms / 96 ms** | ≤ 150 / 300 ms | ✅ |
| RAM au repos, 1280×800 / 1920×1040 | 21,1 / 26,8 Mo | **12,9 / 16,8 Mo** | ≤ 25 / 40 Mo | ✅ |
| CPU au repos | 0,000 % (après le pic) | 0,000 % | 0 % | ✅ |
| Défilement, frames perdues à 400 Hz, 1280×800 / 1920×1040 | 8 / 72 | **2 / 3** sur 2 002 | 0 | ⚠️ quasi |
| Défilement, frames perdues à 144 Hz | 0 | 0 | 0 | ✅ |
| Défilement, travail par frame p50 / p99 (1920×1040) | 2,06 / 4,60 ms | 1,66 / 2,67 ms | — | |
| RAM en lecture, fenêtre visible | 26,1 Mo | **15,8 Mo** | ≤ 35 / 50 Mo | ✅ |
| RAM en lecture, fenêtre réduite | 9,9 Mo | **9,2 Mo** | ≤ 15 / 25 Mo | ✅ |
| CPU en lecture, fenêtre réduite (30 s) | 0,26 % | 0,47 % | < 0,5 / 1 % | ✅ (variable d'un essai à l'autre) |
| Binaire `onde.exe` | 14,94 Mo | 14,94 Mo | ≤ 10 / 20 Mo | ⚠️ au-dessus de la cible |

Moteur audio seul (`onde-cli bench`, 60 s par format) :

| Mesure | Résultat | Cible / plafond | Statut |
|---|---|---|---|
| CPU en lecture : AAC réel / FLAC long / FLAC album / MP3 / Opus | 0,36 / 0,44 / 0,29 / 0,50 / 0,31 % | < 0,5 / 1 % | ✅ |
| CPU, égaliseur « Rock » (AAC) | 0,50 % | < 0,5 / 1 % | ✅ limite |
| CPU en pause | 0,000 % | 0 % | ✅ |
| RAM du moteur | 3,3–4,1 Mo | — | |
| Seek p50 / max : FLAC, MP3, Opus | 1,4 / 3,8 ms, 1,7 / 4,6 ms, 2,1 / 3,7 ms | < 30 / 50 ms | ✅ |
| Coupures audio (tous essais, dont 60 s sous charge de 16 threads) | 0 | 0 | ✅ |

- Une série intermédiaire a montré 47 frames perdues à 400 Hz et une frame de 17 ms : l'utilisateur se servait du PC pendant la mesure. La série refaite au calme est celle du tableau.
- **iPhone** : rien n'est mesurable depuis ce PC (pas de Mac, pas d'Instruments). Le coût de la pochette de l'écran verrouillé n'est donc pas chiffré : une lecture + un décodage JPEG 600 px par changement d'album, maintenant faits à l'avance pour le morceau suivant.

## Appli iPhone, thème « Glace » (socle) — 10 décembre 2026

Fenêtre de test sur PC (rendu logiciel, 393 × 852), bibliothèque de 10 007 morceaux, son coupé :
`tools/ui-test/measure-mobile.ps1` (working set privé, CPU par `GetProcessTimes`). « Avant » = commit
`99bb6e6` recompilé à part ; « après » = thème Glace. Ce n'est pas l'iPhone (Skia / Metal y dessine),
mais les modèles, les images et l'arbre d'éléments sont les mêmes.

| Mesure | Avant | Après | Remarque |
|---|---|---|---|
| RAM au repos, liste des morceaux affichée | 9,2 – 9,7 Mo | **9,0 – 9,5 Mo** | 3 à 4 essais chacun |
| RAM après défilement réel (`-Touch`, 20 glissements) | 9,1 – 9,8 Mo | **9,4 – 9,5 Mo** | les lignes affichent maintenant leur pochette (cache des petites plafonné à 1 Mo) |
| RAM en lecture, « Lecture en cours » ouvert | 11,4 – 12,2 Mo | **11,8 – 12,6 Mo** | |
| CPU au repos | 0 % | 0 % | aucun timer, aucune animation au repos |
| CPU en lecture, « Lecture en cours » ouvert, 60 s, morceaux de 4 s | 0,65 % | **0,55 %** | bibliothèque de test : un changement de morceau toutes les 4 s |
| CPU en lecture, « Lecture en cours » ouvert, 60 s, morceau de 5 min | 0,31 % | **0,34 %** | régime établi (position rafraîchie 2 fois par seconde) |
| CPU en lecture, mini-lecteur seul, 30 s, morceau de 5 min | 0,37 % | 0,37 % | |

- Le protocole d'origine (sans `-Touch`) ne faisait pas défiler la liste : le défilement à la souris
  est coupé hors mode tactile. Le script a maintenant `-Touch` (défilement réel), `-Old` (positions
  des clics de l'ancienne interface) et `-Secs` (durée de la mesure du CPU). Sur 10 s, le CPU en
  lecture varie de 0,16 à 1,25 % d'un essai à l'autre pour un même exe (pas de 15,6 ms de
  `GetProcessTimes`, changement de morceau toutes les 4 s) : ne comparer que des mesures de 60 s.
- Une première version redessinait à chaque avancée de la lecture la zone du mini-lecteur, cachée
  sous « Lecture en cours » (sa barre de progression bougeait), ombre floue comprise : 0,42 % en
  régime établi. Le mini-lecteur est maintenant retiré tant que l'écran le recouvre, et le bouton
  du curseur de lecture n'a plus d'ombre (0,34 %).
- **Non mesurable depuis ce PC** : le coût du flou d'arrière-plan (`backdrop-blur`, Skia) de la barre
  d'onglets et du mini-lecteur sur iPhone. Il ne joue qu'aux redessins (1 à 2 par seconde en
  lecture au premier plan, aucun au repos ni en arrière-plan) et se coupe dans Réglages (« Verre
  dépoli »).

## Appli iPhone, écrans Accueil / Bibliothèque / Playlists / Recherche — 10 décembre 2026

Même protocole que le socle (fenêtre de test sur PC, rendu logiciel, 10 007 morceaux, son coupé,
`tools/ui-test/measure-mobile.ps1 -Touch -Secs 60 -ListSecs 60`). « Avant » = socle (`47c3fc8`),
« après » = ces écrans ; les deux exe mesurés le même jour, l'un après l'autre.

| Mesure | Avant (socle) | Après | Remarque |
|---|---|---|---|
| RAM au repos, liste des morceaux affichée | 9,1 – 9,5 Mo | **10,0 – 10,2 Mo** | 2 essais chacun ; voir ci-dessous |
| RAM après défilement réel (20 glissements) | 9,5 – 9,9 Mo | **11,0 – 11,5 Mo** | liste triée par titre : une pochette différente à chaque ligne (cache des petites plafonné à 1 Mo), au lieu de quelques albums du même artiste |
| RAM en lecture, liste affichée | 12,5 – 12,7 Mo | **13,7 – 14,2 Mo** | |
| RAM en lecture, « Lecture en cours » ouvert | 12,7 – 12,8 Mo | **13,6 – 13,7 Mo** | |
| CPU au repos | 0 % | 0 % | aucun timer, aucune animation au repos |
| CPU en lecture, liste affichée, 60 s, morceaux de 4 s | 0,42 – 0,44 % | **0,44 %** | l'égaliseur animé tourne tant que la ligne du morceau est à l'écran |
| CPU en lecture, « Lecture en cours » ouvert, 60 s, morceaux de 4 s | 0,39 – 0,65 % | **0,42 – 0,47 %** | égaliseur arrêté (liste recouverte) |

- **D'où vient la mémoire en plus** (+0,7 Mo au repos, +1,2 à 1,5 Mo en lecture) : l'Accueil,
  premier écran affiché, montre jusqu'à 16 pochettes dans ses deux carrousels. Elles sont
  décodées en 160 px (77 Ko chacune, au lieu de 197 Ko en 256 px) et rendues quand on quitte
  l'onglet. Relevé à part, même session : Accueil 10,4 Mo, onglet Playlists juste après
  9,5 Mo, liste des morceaux 10,0 Mo. Restent le nouveau thread de calcul (`onde-browse`), la
  dernière liste gardée pour l'onglet Bibliothèque (40 Ko pour 10 000 morceaux), l'index A–Z
  et les éléments d'interface en plus. Une première version (pochettes de 256 px, 10 par
  carrousel, jamais rendues) montait à 19 Mo après un tour des écrans. Piste si l'on veut
  reprendre 0,5 Mo sur l'Accueil : ne décoder que les cartes visibles des carrousels.
- **Égaliseur animé du morceau en cours** (`tools/ui-test/measure-mobile-eq.ps1` : même morceau
  de 3 min 13, 60 s avec sa ligne à l'écran puis 60 s avec la liste remontée ailleurs) :

  | Pas de l'animation | Ligne à l'écran | Ligne hors de l'écran | Coût |
  |---|---|---|---|
  | 250 ms (4 par seconde), 2 essais | 0,52 % / 0,70 % | 0,39 % / 0,50 % | 0,13 à 0,21 % d'un cœur |
  | **300 ms (retenu)**, 2 essais | 0,39 % / 0,50 % | 0,29 % / 0,39 % | **0,10 % d'un cœur** |

  À 4 pas par seconde le coût frôlait la limite fixée (0,2 % d'un cœur) : l'animation a été
  ralentie à un pas toutes les 300 ms. C'est un `Timer` qui change la hauteur de trois
  rectangles, sans interpolation : chaque pas redessine un carré de 26 points. Elle ne tourne
  que ligne à l'écran, lecture en cours, appli au premier plan et liste non recouverte. Les
  essais à 250 ms incluaient un ou deux changements de morceau (filtre moins précis).
- **Non mesurable depuis ce PC** : sur iPhone, Skia redessine tout l'écran à chaque pas (et
  refiltre le flou des deux barres flottantes) ; le coût réel de l'égaliseur y est donc plus
  élevé que dans la fenêtre de test, sans que l'on puisse le chiffrer ici. Il se règle en un
  seul endroit (`Motion.eq-step`, `ui/theme.slint`).
- Calculs hors du thread UI (thread `onde-browse`, bibliothèque de 10 007 morceaux) : liste
  filtrée ou triée, regroupements, index alphabétique. **Non chronométrés** : dans les essais,
  la liste était à l'écran à la capture suivante (prise 0,6 s après la frappe simulée), ce
  qui ne donne qu'une borne large.

## iPhone « Obsidienne » (0.3.0, 25 décembre 2026)

Fenêtre de test sur PC (rendu logiciel, build release **sans LTO**), copie de 130 morceaux de
l'utilisateur ; les chiffres ne se comparent donc pas directement à ceux des sections précédentes.

| Mesure | Valeur |
|---|---|
| CPU, « Lecture en cours » ouvert, en lecture (6 s) | 0,26 % d'un cœur |
| CPU, « Lecture en cours » ouvert, en pause (5 s) | 0 % |
| Mémoire privée après un tour des écrans | 17 à 22 Mo |
| Forme d'onde d'un morceau (`crates/waveform`, 130 fichiers MP4/AAC) | médiane 10 ms, p95 14 ms, max 26 ms |

Non mesuré : vrai iPhone (images par seconde, batterie).
