# Capture la fenêtre d'onde (et elle seule) dans un PNG, même cachée derrière d'autres fenêtres.
#   powershell -File tools\ui-test\shot.ps1 sortie.png [-Proc onde-mobile]
# IMPORTANT : on capture avec PrintWindow, la fenêtre elle-même. Ne jamais utiliser
# CopyFromScreen, qui capturerait les fenêtres privées de l'utilisateur.
param([string]$out, [string]$Proc = "onde")
Add-Type -Path "$PSScriptRoot\findwin.cs"
Add-Type -AssemblyName System.Drawing
$h = [FW]::Find($Proc)
if ($h -eq [IntPtr]::Zero) { "fenêtre introuvable ou réduite (processus $Proc)"; exit 1 }
$r = New-Object FW+RECT; [FW]::GetClientRect($h, [ref]$r) | Out-Null
if (($r.R - $r.L) -le 0) { "fenêtre réduite : la restaurer (ShowWindow 4) avant de capturer"; exit 1 }
$bmp = New-Object System.Drawing.Bitmap ($r.R - $r.L), ($r.B - $r.T)
$g = [System.Drawing.Graphics]::FromImage($bmp)
$hdc = $g.GetHdc()
# 1 = PW_CLIENTONLY, 2 = PW_RENDERFULLCONTENT
$ok = [FW]::PrintWindow($h, $hdc, 3)
$g.ReleaseHdc($hdc)
$bmp.Save($out)
"capture ok=$ok $($bmp.Width)x$($bmp.Height)"
