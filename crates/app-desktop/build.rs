// Compile l'interface `.slint` en code Rust au moment du build, et attache l'icône à l'exe.
fn main() {
    let config = slint_build::CompilerConfiguration::new()
        .with_style("fluent".into())
        .with_edition((1, 19));
    if let Err(e) = slint_build::compile_with_config("ui/app.slint", config) {
        // Un build script n'a pas d'autre moyen de signaler l'erreur que de paniquer.
        panic!("compilation Slint impossible : {e}");
    }

    // Icône de l'exe (Explorateur, barre des tâches) : `assets/onde.res` est produit par
    // `tools/make-icon`. L'éditeur de liens MSVC accepte un `.res` directement : pas besoin
    // de `rc.exe` ni d'une dépendance supplémentaire.
    let target = std::env::var("TARGET").unwrap_or_default();
    if target.contains("windows") && target.contains("msvc") {
        let res = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/onde.res");
        println!("cargo:rerun-if-changed={}", res.display());
        println!("cargo:rustc-link-arg-bins={}", res.display());
    }
}
