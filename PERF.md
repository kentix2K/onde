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
