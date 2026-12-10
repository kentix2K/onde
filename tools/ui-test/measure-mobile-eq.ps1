# Coût de la petite animation d'égaliseur du morceau en cours (trois barres dans la liste des
# morceaux de l'appli iPhone), mesuré dans la fenêtre de test sur PC : CPU du processus pendant
# la lecture d'un MÊME long morceau, d'abord avec sa ligne à l'écran (animation en marche),
# puis avec la liste remontée sur d'autres morceaux (ligne absente : pas d'animation). La
# différence est le coût de l'animation.
#   powershell -File tools\ui-test\measure-mobile-eq.ps1 [-Music test-library] [-Exe target\release\onde-mobile.exe] [-Filter "amber horizon velvet ville"] [-Secs 60]
# -Filter : texte tapé dans « Rechercher dans votre bibliothèque… » pour isoler un morceau d'au
#           moins 2 × Secs + 30 secondes (bibliothèque de test : « amber horizon velvet ville », 3 min 13).
#           Lettres sans accent seulement (frappe simulée, clavier AZERTY).
# -Name   : nom de la copie de l'exe (donc du processus visé par les clics).
# Données isolées dans target\measure-mobile (voir measure-mobile.ps1, à lancer une fois avant
# pour construire l'index). Son coupé (ONDE_MOBILE_MUTE).
param([string]$Music = "test-library", [string]$Exe = "target\release\onde-mobile.exe", [string]$Filter = "amber horizon velvet ville", [int]$Secs = 60, [string]$Name = "onde-mobile-mesure")
$root = (Resolve-Path "$PSScriptRoot\..\..").Path
$data = "$root\target\measure-mobile"
New-Item -ItemType Directory -Force $data | Out-Null
# Vue Titres, tri par titre, quel que soit le dernier lancement.
Remove-Item "$data\library-view.txt" -ErrorAction SilentlyContinue
$copy = "$root\target\release\$Name.exe"
Copy-Item (Resolve-Path $Exe).Path $copy -Force
$env:ONDE_MOBILE_DATA = $data
$env:ONDE_MOBILE_MUTE = "1"
$env:ONDE_MOBILE_MUSIC = (Resolve-Path $Music).Path
Remove-Item Env:ONDE_MOBILE_TOUCH -ErrorAction SilentlyContinue
Remove-Item Env:ONDE_MOBILE_SAFE -ErrorAction SilentlyContinue
Add-Type -Path "$PSScriptRoot\findwin.cs"
function Cpu($p, $secs) { $p.Refresh(); $c0 = $p.TotalProcessorTime; Start-Sleep -Seconds $secs; $p.Refresh(); [math]::Round(($p.TotalProcessorTime - $c0).TotalSeconds / $secs * 100, 3) }
$in = "$PSScriptRoot\input.ps1"
function Click($x, $y) { & $in click $x $y -Proc $Name | Out-Null }

$p = Start-Process -FilePath $copy -PassThru
Start-Sleep -Seconds 6
Click 125 825                      # onglet Bibliothèque
Start-Sleep -Seconds 2
Click 150 181                      # champ « Rechercher dans votre bibliothèque… »
Start-Sleep -Milliseconds 400
& $in type $Filter -Proc $Name | Out-Null
Start-Sleep -Seconds 2
Click 150 252                      # premier morceau trouvé : lecture
Start-Sleep -Seconds 4
"lecture, ligne du morceau à l'écran (égaliseur animé) : CPU $(Cpu $p $Secs) % ($Secs s)"
Click 299 181                      # croix du champ : toute la bibliothèque, le morceau en cours n'est plus à l'écran
Start-Sleep -Seconds 4
"lecture, ligne du morceau hors de l'écran             : CPU $(Cpu $p $Secs) % ($Secs s)"
Stop-Process -Id $p.Id -Force
Remove-Item $copy -ErrorAction SilentlyContinue
