// Compile l'interface `.slint` en code Rust au moment du build.
fn main() {
    let config = slint_build::CompilerConfiguration::new()
        .with_style("fluent".into())
        .with_edition((1, 19));
    if let Err(e) = slint_build::compile_with_config("ui/mobile.slint", config) {
        // Un build script n'a pas d'autre moyen de signaler l'erreur que de paniquer.
        panic!("compilation Slint impossible : {e}");
    }
}
