// Embarque l'appli (`target/release/onde.exe`, ou le fichier désigné par `ONDE_SETUP_PAYLOAD`)
// dans l'installeur, et lui donne l'icône d'onde.
//
// Si l'appli n'est pas encore compilée (dépôt fraîchement cloné, `cargo clippy --workspace`),
// l'installeur se compile quand même, sans contenu : il le dit à l'utilisateur et s'arrête.
// Ordre de fabrication : `cargo build --release -p onde`, puis `cargo build --release -p onde-setup`.
use std::path::PathBuf;

fn main() {
    println!("cargo::rustc-check-cfg=cfg(has_payload)");
    println!("cargo:rerun-if-env-changed=ONDE_SETUP_PAYLOAD");
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let payload = std::env::var_os("ONDE_SETUP_PAYLOAD")
        .map(PathBuf::from)
        .unwrap_or_else(|| manifest.join("../../target/release/onde.exe"));
    println!("cargo:rerun-if-changed={}", payload.display());
    if payload.is_file() {
        println!("cargo:rustc-cfg=has_payload");
        println!(
            "cargo:rustc-env=ONDE_SETUP_PAYLOAD_PATH={}",
            payload.display()
        );
    } else {
        println!(
            "cargo:warning=installeur sans contenu : {} introuvable (compiler d'abord `onde`)",
            payload.display()
        );
    }

    // Icône de l'installeur : la même ressource que l'appli (MSVC accepte un `.res` directement).
    let target = std::env::var("TARGET").unwrap_or_default();
    if target.contains("windows") && target.contains("msvc") {
        let res = manifest.join("../../crates/app-desktop/assets/onde.res");
        println!("cargo:rerun-if-changed={}", res.display());
        println!("cargo:rustc-link-arg-bins={}", res.display());
    }
}
