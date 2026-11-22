# Mesure RAM (working set privé) et CPU de l'appli de bureau : au repos, en lecture fenêtre
# visible, puis fenêtre réduite (budgets : PROMPT.md §3).
#   powershell -File tools\ui-test\measure-play.ps1 [-DataDir target\bench-data]
# La lecture démarre par la touche Espace (liste affichée depuis le début) : régler le volume
# bas dans les données utilisées (settings.txt, `volume=4`).
param([string]$DataDir = "target\bench-data", [string]$Exe = "target\release\onde.exe")
$env:ONDE_DATA_DIR = (Resolve-Path $DataDir).Path
Add-Type -Path "$PSScriptRoot\findwin.cs"
function PrivWS($id) { [math]::Round((Get-CimInstance Win32_PerfRawData_PerfProc_Process -Filter "IDProcess=$id").WorkingSetPrivate / 1MB, 2) }
function Cpu($p, $secs) { $p.Refresh(); $c0 = $p.TotalProcessorTime; Start-Sleep -Seconds $secs; $p.Refresh(); [math]::Round(($p.TotalProcessorTime - $c0).TotalSeconds / $secs * 100, 3) }
$p = Start-Process -FilePath (Resolve-Path $Exe).Path -PassThru
Start-Sleep -Seconds 4
"repos (fenêtre visible)      : WS privé $(PrivWS $p.Id) Mo"
& "$PSScriptRoot\input.ps1" click 600 30 | Out-Null
Start-Sleep -Milliseconds 300
& "$PSScriptRoot\input.ps1" key 32 | Out-Null
Start-Sleep -Seconds 5
$cpu = Cpu $p 30
"lecture, fenêtre visible     : WS privé $(PrivWS $p.Id) Mo, CPU $cpu % (30 s)"
$h = [FW]::Find($p.ProcessName)
[FW]::PostMessage($h, 0x0112, [IntPtr]0xF020, [IntPtr]0) | Out-Null   # réduire
Start-Sleep -Seconds 12
$cpu = Cpu $p 30
"lecture, fenêtre réduite     : WS privé $(PrivWS $p.Id) Mo, CPU $cpu % (30 s)"
Stop-Process -Id $p.Id -Force
