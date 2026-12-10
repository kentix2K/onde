# Mesure RAM (working set privé) et CPU de la fenêtre de test de l'appli iPhone sur PC (rendu
# logiciel) avec une grosse bibliothèque : repos, défilement, lecture avec l'écran « Lecture en
# cours » ouvert. Sert à comparer avant / après une modification de l'interface (ce n'est pas
# l'iPhone : Skia / Metal y dessine, mais les modèles, images et l'arbre d'éléments sont les mêmes).
#   powershell -File tools\ui-test\measure-mobile.ps1 [-Music test-library] [-Exe target\release\onde-mobile.exe] [-Touch] [-Old]
# -Touch : la souris fait défiler comme un doigt (ONDE_MOBILE_TOUCH=1). Sans cette option, les
#          glissements ne font PAS défiler la liste (le défilement à la souris est coupé) : la
#          mesure « après défilement » ne vaut qu'avec -Touch.
# -Old   : positions des clics de l'ancienne interface (avant le thème Glace : la liste des
#          morceaux était l'écran d'accueil), pour mesurer un ancien exe.
# -Secs  : durée de la mesure du CPU en lecture (10 s par défaut). GetProcessTimes compte par pas
#          de 15,6 ms et la bibliothèque de test change de morceau toutes les 4 s : sur 10 s le
#          résultat varie du simple au quintuple, préférer 60 s.
# Données isolées dans target\measure-mobile (le premier lancement scanne, les mesures sont faites
# au second, index déjà construit, comme au quotidien sur le téléphone).
param([string]$Music = "test-library", [string]$Exe = "target\release\onde-mobile.exe", [switch]$Touch, [switch]$Old, [int]$Secs = 10)
$root = (Resolve-Path "$PSScriptRoot\..\..").Path
$data = "$root\target\measure-mobile"
New-Item -ItemType Directory -Force $data | Out-Null
$copy = "$root\target\release\onde-mobile-mesure.exe"
Copy-Item (Resolve-Path $Exe).Path $copy -Force
$env:ONDE_MOBILE_DATA = $data
$env:ONDE_MOBILE_MUTE = "1"
$env:ONDE_MOBILE_MUSIC = (Resolve-Path $Music).Path
if ($Touch) { $env:ONDE_MOBILE_TOUCH = "1" } else { Remove-Item Env:ONDE_MOBILE_TOUCH -ErrorAction SilentlyContinue }
Add-Type -Path "$PSScriptRoot\findwin.cs"
function PrivWS($id) { [math]::Round((Get-CimInstance Win32_PerfRawData_PerfProc_Process -Filter "IDProcess=$id").WorkingSetPrivate / 1MB, 1) }
function Cpu($p, $secs) { $p.Refresh(); $c0 = $p.TotalProcessorTime; Start-Sleep -Seconds $secs; $p.Refresh(); [math]::Round(($p.TotalProcessorTime - $c0).TotalSeconds / $secs * 100, 3) }
$in = "$PSScriptRoot\input.ps1"
function Click($x, $y) { & $in click $x $y -Proc onde-mobile-mesure | Out-Null }
# Positions (fenêtre de 393 x 852, sans marges du système) : premier morceau de la liste,
# mini-lecteur (ouvre « Lecture en cours »).
if ($Old) { $first = 150, 145; $mini = 150, 765 } else { $first = 150, 190; $mini = 150, 747 }

if (-not (Test-Path "$data\library.bin")) {
  $p = Start-Process -FilePath $copy -PassThru
  Start-Sleep -Seconds 40   # premier scan
  Stop-Process -Id $p.Id -Force
  Start-Sleep -Seconds 1
}
$p = Start-Process -FilePath $copy -PassThru
Start-Sleep -Seconds 6
if (-not $Old) { Click 125 825 }   # onglet Bibliothèque : la liste des morceaux
Start-Sleep -Seconds 3
"repos, liste affichée          : WS privé $(PrivWS $p.Id) Mo, CPU $(Cpu $p 10) % (10 s)"
# Défilement : 20 glissements rapides vers le haut.
foreach ($i in 1..20) { & $in drag 200 650 200 150 -ms 120 -Proc onde-mobile-mesure | Out-Null }
Start-Sleep -Seconds 2
"après défilement               : WS privé $(PrivWS $p.Id) Mo"
Click $first[0] $first[1]   # lance le premier morceau visible
Start-Sleep -Seconds 2
Click $mini[0] $mini[1]     # ouvre « Lecture en cours »
Start-Sleep -Seconds 4
"lecture, « Lecture en cours »  : WS privé $(PrivWS $p.Id) Mo, CPU $(Cpu $p $Secs) % ($Secs s)"
Stop-Process -Id $p.Id -Force
Remove-Item $copy -ErrorAction SilentlyContinue
