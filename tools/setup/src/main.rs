//! Installeur Windows d'onde : un seul `.exe` qui contient l'appli et l'installe pour
//! l'utilisateur courant, sans droits d'administrateur.
//!
//! Ce qu'il fait :
//! - copie l'appli dans `%LOCALAPPDATA%\Programs\Onde\onde.exe` (une mise à jour remplace
//!   l'ancienne, même si elle est ouverte : l'ancienne est renommée puis supprimée) ;
//! - crée le raccourci « Onde » du menu Démarrer (le lanceur du bureau Astra le trouve aussi) ;
//! - inscrit onde dans Paramètres → Applications installées (clé `HKCU\...\Uninstall\Onde`),
//!   avec un désinstalleur (`desinstaller.ps1`) qui retire l'appli, le raccourci et la clé, et
//!   **garde les données** (`%APPDATA%\onde` : bibliothèque, playlists, favoris, écoutes) ;
//! - propose de lancer onde.
//!
//! Rien ne passe par Internet. Aucune dépendance : le raccourci est créé par l'objet COM
//! `WScript.Shell` (via PowerShell, présent sur tout Windows), la clé par `reg.exe`.
//!
//! Essais sans toucher à l'installation réelle : `ONDE_SETUP_DIR` (dossier d'installation),
//! `ONDE_SETUP_MENU` (dossier du raccourci), `ONDE_SETUP_KEY` (nom de la clé de désinstallation),
//! `ONDE_SETUP_NO_PROMPT=1` (ne pose pas de question, ne lance pas onde).

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

/// L'appli, embarquée à la compilation (voir `build.rs`).
#[cfg(has_payload)]
static PAYLOAD: &[u8] = include_bytes!(env!("ONDE_SETUP_PAYLOAD_PATH"));
#[cfg(not(has_payload))]
static PAYLOAD: &[u8] = &[];

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn main() {
    println!("Installation d'Onde {VERSION} (lecteur de musique hors ligne)");
    println!();
    let prompt = std::env::var_os("ONDE_SETUP_NO_PROMPT").is_none();
    let code = match install() {
        Ok(exe) => {
            println!();
            println!("Onde est installé : {}", exe.display());
            println!("Tu le trouves dans le menu Démarrer (« Onde »).");
            if prompt && ask("Lancer Onde maintenant ? [O/n] ") {
                let _ = Command::new(&exe).spawn();
            }
            0
        }
        Err(e) => {
            println!();
            println!("Échec de l'installation : {e}");
            if prompt {
                ask("Appuie sur Entrée pour fermer.");
            }
            1
        }
    };
    std::process::exit(code);
}

/// Pose une question ; vrai sauf si la réponse commence par « n ».
fn ask(question: &str) -> bool {
    print!("{question}");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    let _ = std::io::stdin().lock().read_line(&mut line);
    !line.trim().to_lowercase().starts_with('n')
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn install() -> Result<PathBuf, String> {
    if PAYLOAD.is_empty() {
        return Err("cet installeur a été compilé sans l'appli (compiler `onde` d'abord).".into());
    }
    let dir = match env_path("ONDE_SETUP_DIR") {
        Some(d) => d,
        None => env_path("LOCALAPPDATA")
            .ok_or("dossier %LOCALAPPDATA% introuvable")?
            .join("Programs")
            .join("Onde"),
    };
    let menu = match env_path("ONDE_SETUP_MENU") {
        Some(d) => d,
        None => env_path("APPDATA")
            .ok_or("dossier %APPDATA% introuvable")?
            .join(r"Microsoft\Windows\Start Menu\Programs"),
    };
    let key_name = std::env::var("ONDE_SETUP_KEY").unwrap_or_else(|_| "Onde".into());
    let key = format!(r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\{key_name}");

    step("Copie de l'appli", || copy_app(&dir))?;
    let exe = dir.join("onde.exe");
    let link = menu.join("Onde.lnk");
    step("Raccourci du menu Démarrer", || {
        shortcut(&link, &exe, &dir)
    })?;
    let uninstaller = dir.join("desinstaller.ps1");
    step("Désinstalleur", || {
        // BOM UTF-8 : sinon Windows PowerShell 5 lit le script en ANSI et abîme les accents.
        std::fs::write(
            &uninstaller,
            format!("\u{feff}{}", uninstall_script(&dir, &exe, &link, &key_name)),
        )
        .map_err(|e| format!("écriture de {} : {e}", uninstaller.display()))
    })?;
    step("Inscription dans les applications installées", || {
        register(&key, &dir, &exe, &uninstaller)
    })?;
    Ok(exe)
}

fn step(label: &str, f: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    print!("  {label}… ");
    let _ = std::io::stdout().flush();
    let r = f();
    println!("{}", if r.is_ok() { "ok" } else { "échec" });
    r
}

/// Écrit `onde.exe`. Une version ouverte ne peut pas être écrasée, mais elle peut être renommée :
/// on la pousse de côté (`onde.exe.old`), puis on essaie de la supprimer (si elle tourne encore,
/// elle le sera à la prochaine mise à jour).
fn copy_app(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("création de {} : {e}", dir.display()))?;
    let exe = dir.join("onde.exe");
    let old = dir.join("onde.exe.old");
    let _ = std::fs::remove_file(&old);
    if exe.exists() {
        std::fs::rename(&exe, &old)
            .map_err(|e| format!("remplacement de l'ancienne version : {e}"))?;
    }
    std::fs::write(&exe, PAYLOAD).map_err(|e| format!("écriture de {} : {e}", exe.display()))?;
    let _ = std::fs::remove_file(&old);
    Ok(())
}

/// Chaîne entre apostrophes pour PowerShell (une apostrophe se double).
fn ps_quote(p: &Path) -> String {
    format!("'{}'", p.display().to_string().replace('\'', "''"))
}

fn powershell(script: &str) -> Result<(), String> {
    let out = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            script,
        ])
        .output()
        .map_err(|e| format!("PowerShell introuvable : {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

fn shortcut(link: &Path, exe: &Path, dir: &Path) -> Result<(), String> {
    if let Some(parent) = link.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("création de {} : {e}", parent.display()))?;
    }
    powershell(&format!(
        "$ErrorActionPreference='Stop'; $s=(New-Object -ComObject WScript.Shell).CreateShortcut({link}); \
         $s.TargetPath={exe}; $s.WorkingDirectory={dir}; $s.IconLocation={exe}+',0'; \
         $s.Description='Lecteur de musique hors ligne'; $s.Save()",
        link = ps_quote(link),
        exe = ps_quote(exe),
        dir = ps_quote(dir),
    ))
}

fn reg_add(key: &str, name: &str, kind: &str, value: &str) -> Result<(), String> {
    let out = Command::new("reg.exe")
        .args(["add", key, "/v", name, "/t", kind, "/d", value, "/f"])
        .output()
        .map_err(|e| format!("reg.exe introuvable : {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!("clé {key}, valeur {name}"))
    }
}

fn register(key: &str, dir: &Path, exe: &Path, uninstaller: &Path) -> Result<(), String> {
    let uninstall = format!(
        "powershell.exe -NoProfile -ExecutionPolicy Bypass -File \"{}\"",
        uninstaller.display()
    );
    let size_kb = (PAYLOAD.len() / 1024).to_string();
    reg_add(key, "DisplayName", "REG_SZ", "Onde")?;
    reg_add(key, "DisplayVersion", "REG_SZ", VERSION)?;
    reg_add(key, "Publisher", "REG_SZ", "Quentin")?;
    reg_add(key, "Comments", "REG_SZ", "Lecteur de musique hors ligne")?;
    reg_add(key, "DisplayIcon", "REG_SZ", &exe.display().to_string())?;
    reg_add(key, "InstallLocation", "REG_SZ", &dir.display().to_string())?;
    reg_add(key, "UninstallString", "REG_SZ", &uninstall)?;
    reg_add(key, "EstimatedSize", "REG_DWORD", &size_kb)?;
    reg_add(key, "NoModify", "REG_DWORD", "1")?;
    reg_add(key, "NoRepair", "REG_DWORD", "1")
}

/// Script de désinstallation, écrit à côté de l'appli. Il ne touche pas aux données d'onde.
fn uninstall_script(dir: &Path, exe: &Path, link: &Path, key_name: &str) -> String {
    let key = format!(r"HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{key_name}");
    format!(
        "# Désinstalle Onde (installé pour cet utilisateur).\r\n\
         # Les données (%APPDATA%\\onde : bibliothèque, playlists, favoris, écoutes) sont gardées.\r\n\
         $ErrorActionPreference = 'SilentlyContinue'\r\n\
         Get-Process onde | Where-Object {{ $_.Path -eq {exe} }} | Stop-Process -Force\r\n\
         Start-Sleep -Milliseconds 400\r\n\
         Remove-Item -LiteralPath {link} -Force\r\n\
         Remove-Item -LiteralPath '{key}' -Recurse -Force\r\n\
         Set-Location $env:TEMP\r\n\
         Remove-Item -LiteralPath {dir} -Recurse -Force\r\n\
         Write-Host 'Onde est désinstallé. Tes données sont gardées dans %APPDATA%\\onde.'\r\n",
        exe = ps_quote(exe),
        link = ps_quote(link),
        key = key.replace('\'', "''"),
        dir = ps_quote(dir),
    )
}
