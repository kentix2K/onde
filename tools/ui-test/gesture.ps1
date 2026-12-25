# Joue une suite de gestes dans la fenêtre d'onde, avec captures possibles EN COURS de geste
# (bouton maintenu), ce que input.ps1 ne permet pas. Messages postés : la souris et le clavier
# de l'utilisateur ne sont pas pris. Captures par PrintWindow seulement (jamais l'écran).
#   gesture.ps1 -Proc onde-mobile "down 60 266; move 200 270 150; shot a.png; up; wait 300; shot b.png"
# Commandes (séparées par « ; ») :
#   wait MS            attend
#   shot FICHIER       capture la fenêtre
#   click X Y          clic gauche
#   down X Y           appuie (bouton gauche maintenu)
#   move X Y [MS]      glisse jusqu'à X,Y en MS millisecondes (défaut 150), un pas toutes les ~8 ms
#   text TEXTE         tape du texte dans le champ actif
#   up                 relâche à la dernière position
param([string]$script, [string]$Proc = "onde")
Add-Type -Path "$PSScriptRoot\findwin.cs"
Add-Type -AssemblyName System.Drawing
$h = [FW]::Find($Proc)
if ($h -eq [IntPtr]::Zero) { "fenêtre introuvable ou réduite (processus $Proc)"; exit 1 }
function Post($m, $w, $l) { [FW]::PostMessage($h, $m, [IntPtr]$w, $l) | Out-Null }
function Shot($out) {
  # .NET ne suit pas le dossier courant de PowerShell : chemin rendu absolu.
  $out = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($out)
  $r = New-Object FW+RECT; [FW]::GetClientRect($h, [ref]$r) | Out-Null
  $bmp = New-Object System.Drawing.Bitmap ($r.R - $r.L), ($r.B - $r.T)
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $hdc = $g.GetHdc()
  [FW]::PrintWindow($h, $hdc, 3) | Out-Null
  $g.ReleaseHdc($hdc); $bmp.Save($out); $g.Dispose(); $bmp.Dispose()
}
$x = 0; $y = 0; $held = 0
foreach ($cmd in $script.Split(';')) {
  $p = $cmd.Trim() -split '\s+'
  switch ($p[0]) {
    "" { }
    "text" {
      foreach ($c in ($cmd.Trim().Substring(5)).ToCharArray()) {
        $vk = [int][char]::ToUpper($c)
        Post 0x0100 $vk ([IntPtr]1); Post 0x0102 ([int]$c) ([IntPtr]1); Start-Sleep -Milliseconds 20
        Post 0x0101 $vk ([IntPtr]0xC0000001); Start-Sleep -Milliseconds 40
      }
    }
    "wait" { Start-Sleep -Milliseconds ([int]$p[1]) }
    "shot" { Shot $p[1] }
    "click" {
      $x = [int]$p[1]; $y = [int]$p[2]
      Post 0x0200 0 ([FW]::L($x, $y)); Start-Sleep -Milliseconds 30
      Post 0x0201 1 ([FW]::L($x, $y)); Start-Sleep -Milliseconds 30
      Post 0x0202 0 ([FW]::L($x, $y))
    }
    "down" {
      $x = [int]$p[1]; $y = [int]$p[2]; $held = 1
      Post 0x0200 0 ([FW]::L($x, $y)); Start-Sleep -Milliseconds 20
      Post 0x0201 1 ([FW]::L($x, $y))
    }
    "move" {
      $x2 = [int]$p[1]; $y2 = [int]$p[2]; $ms = 150; if ($p.Count -gt 3) { $ms = [int]$p[3] }
      $n = [Math]::Max(1, [int]($ms / 8))
      $sw = [Diagnostics.Stopwatch]::StartNew()
      foreach ($i in 1..$n) {
        # Attente active courte : Start-Sleep ne descend pas sous ~15 ms.
        while ($sw.ElapsedMilliseconds -lt ($ms * $i / $n)) { }
        Post 0x0200 $held ([FW]::L([int]($x + ($x2 - $x) * $i / $n), [int]($y + ($y2 - $y) * $i / $n)))
      }
      $x = $x2; $y = $y2
    }
    "up" { Post 0x0202 0 ([FW]::L($x, $y)); $held = 0 }
    default { "commande inconnue : $($p[0])"; exit 1 }
  }
}
"ok"
