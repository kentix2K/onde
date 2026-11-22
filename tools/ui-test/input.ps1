# Envoie des entrées à la fenêtre d'onde par messages postés (sans prendre la souris ni le
# clavier de l'utilisateur). Coordonnées en pixels de la zone cliente.
#   input.ps1 click X Y        clic gauche (précédé d'un WM_MOUSEMOVE, sinon Slint l'ignore)
#   input.ps1 dclick X Y       double-clic
#   input.ps1 rclick X Y       clic droit (menu contextuel natif : fenêtre séparée)
#   input.ps1 ctrlclick X Y    Ctrl+clic          input.ps1 shiftclick X Y   Maj+clic
#   input.ps1 key VK           touche (code virtuel : 13 Entrée, 27 Échap, 46 Suppr, 32 Espace)
#   input.ps1 type TEXTE       lettres (attention : clavier AZERTY de l'utilisateur)
#   input.ps1 digits 123456    chiffres par le pavé numérique (indépendant de la disposition)
#   input.ps1 drag X1 Y1 X2 Y2 [ms]   glisser (bouton gauche maintenu)
# Option : -Proc onde-mobile (fenêtre de test de l'appli téléphone).
param([string]$action, [string]$a = "", [string]$b = "", [string]$c = "", [string]$d = "", [int]$ms = 800, [string]$Proc = "onde")
Add-Type -Path "$PSScriptRoot\findwin.cs"
$h = [FW]::Find($Proc)
if ($h -eq [IntPtr]::Zero) { "fenêtre introuvable ou réduite (processus $Proc)"; exit 1 }
function Post($m, $w, $l) { [FW]::PostMessage($h, $m, [IntPtr]$w, $l) | Out-Null }
function Click($x, $y, $mk) {
  Post 0x0200 $mk ([FW]::L($x, $y)); Start-Sleep -Milliseconds 30
  Post 0x0201 (1 -bor $mk) ([FW]::L($x, $y)); Start-Sleep -Milliseconds 30
  Post 0x0202 $mk ([FW]::L($x, $y))
}
function Key($vk) {
  Post 0x0100 $vk ([IntPtr]1); Start-Sleep -Milliseconds 30
  Post 0x0101 $vk ([IntPtr]0xC0000001)
}
switch ($action) {
  "click" { Click ([int]$a) ([int]$b) 0 }
  "dclick" {
    Post 0x0200 0 ([FW]::L([int]$a, [int]$b)); Start-Sleep -Milliseconds 30
    foreach ($i in 1..2) { Post 0x0201 1 ([FW]::L([int]$a, [int]$b)); Start-Sleep -Milliseconds 20; Post 0x0202 0 ([FW]::L([int]$a, [int]$b)); Start-Sleep -Milliseconds 40 }
  }
  "rclick" {
    Post 0x0200 0 ([FW]::L([int]$a, [int]$b)); Start-Sleep -Milliseconds 30
    Post 0x0204 2 ([FW]::L([int]$a, [int]$b)); Start-Sleep -Milliseconds 30
    Post 0x0205 0 ([FW]::L([int]$a, [int]$b))
  }
  "ctrlclick" { Post 0x0100 0x11 ([IntPtr]1); Start-Sleep -Milliseconds 40; Click ([int]$a) ([int]$b) 8; Start-Sleep -Milliseconds 40; Post 0x0101 0x11 ([IntPtr]0xC0000001) }
  "shiftclick" { Post 0x0100 0x10 ([IntPtr]1); Start-Sleep -Milliseconds 40; Click ([int]$a) ([int]$b) 4; Start-Sleep -Milliseconds 40; Post 0x0101 0x10 ([IntPtr]0xC0000001) }
  "key" { Key ([int]$a) }
  "type" {
    foreach ($ch in $a.ToCharArray()) {
      $vk = [int][char]::ToUpper($ch)
      Post 0x0100 $vk ([IntPtr]1); Post 0x0102 ([int]$ch) ([IntPtr]1); Start-Sleep -Milliseconds 20
      Post 0x0101 $vk ([IntPtr]0xC0000001); Start-Sleep -Milliseconds 50
    }
  }
  "digits" {
    foreach ($ch in $a.ToCharArray()) {
      $vk = 0x60 + [int][string]$ch
      Post 0x0100 $vk ([IntPtr]1); Post 0x0102 ([int]$ch) ([IntPtr]1); Start-Sleep -Milliseconds 20
      Post 0x0101 $vk ([IntPtr]0xC0000001); Start-Sleep -Milliseconds 50
    }
  }
  "drag" {
    $x1 = [int]$a; $y1 = [int]$b; $x2 = [int]$c; $y2 = [int]$d
    Post 0x0200 0 ([FW]::L($x1, $y1)); Start-Sleep -Milliseconds 30
    Post 0x0201 1 ([FW]::L($x1, $y1))
    foreach ($i in 1..20) {
      $x = [int]($x1 + ($x2 - $x1) * $i / 20); $y = [int]($y1 + ($y2 - $y1) * $i / 20)
      Start-Sleep -Milliseconds ([int]($ms / 20)); Post 0x0200 1 ([FW]::L($x, $y))
    }
    Start-Sleep -Milliseconds 100
    Post 0x0202 0 ([FW]::L($x2, $y2))
  }
  "list" { [FW]::List($Proc) }
  default { "action inconnue : $action"; exit 1 }
}
"ok $action"
