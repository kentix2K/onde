# Mesure RAM (working set privé) et CPU de la fenêtre de test de l'appli iPhone sur PC (rendu
# logiciel) avec une grosse bibliothèque : repos, défilement, lecture lecteur plein écran ouvert.
# Sert à comparer avant / après une modification de l'interface (ce n'est pas l'iPhone : Skia /
# Metal y dessine, mais les modèles, images et l'arbre d'éléments sont les mêmes).
#   powershell -File tools\ui-test\measure-mobile.ps1 [-Music test-library] [-Exe target\release\onde-mobile.exe]
# Données isolées dans target\measure-mobile (le premier lancement scanne, les mesures sont faites
# au second, index déjà construit, comme au quotidien sur le téléphone).
param([string]$Music = "test-library", [string]$Exe = "target\release\onde-mobile.exe")
$root = (Resolve-Path "$PSScriptRoot\..\..").Path
$data = "$root\target\measure-mobile"
New-Item -ItemType Directory -Force $data | Out-Null
$copy = "$root\target\release\onde-mobile-mesure.exe"
Copy-Item (Resolve-Path $Exe).Path $copy -Force
$env:ONDE_MOBILE_DATA = $data
$env:ONDE_MOBILE_MUTE = "1"
$env:ONDE_MOBILE_MUSIC = (Resolve-Path $Music).Path
Add-Type -Path "$PSScriptRoot\findwin.cs"
function PrivWS($id) { [math]::Round((Get-CimInstance Win32_PerfRawData_PerfProc_Process -Filter "IDProcess=$id").WorkingSetPrivate / 1MB, 1) }
function Cpu($p, $secs) { $p.Refresh(); $c0 = $p.TotalProcessorTime; Start-Sleep -Seconds $secs; $p.Refresh(); [math]::Round(($p.TotalProcessorTime - $c0).TotalSeconds / $secs * 100, 3) }

if (-not (Test-Path "$data\library.bin")) {
  $p = Start-Process -FilePath $copy -PassThru
  Start-Sleep -Seconds 40   # premier scan
  Stop-Process -Id $p.Id -Force
  Start-Sleep -Seconds 1
}
$p = Start-Process -FilePath $copy -PassThru
Start-Sleep -Seconds 8
"repos, liste affichée          : WS privé $(PrivWS $p.Id) Mo, CPU $(Cpu $p 10) % (10 s)"
$in = "$PSScriptRoot\input.ps1"
# Défilement : 20 glissements rapides vers le haut.
foreach ($i in 1..20) { & $in drag 200 650 200 150 -ms 120 -Proc onde-mobile-mesure | Out-Null }
Start-Sleep -Seconds 2
"après défilement               : WS privé $(PrivWS $p.Id) Mo"
& $in click 150 145 -Proc onde-mobile-mesure | Out-Null   # lance le premier morceau visible
Start-Sleep -Seconds 2
& $in click 150 765 -Proc onde-mobile-mesure | Out-Null   # ouvre le lecteur plein écran
Start-Sleep -Seconds 4
"lecture, lecteur plein écran   : WS privé $(PrivWS $p.Id) Mo, CPU $(Cpu $p 10) % (10 s)"
Stop-Process -Id $p.Id -Force
Remove-Item $copy -ErrorAction SilentlyContinue
