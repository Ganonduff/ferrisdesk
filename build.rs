//! Intègre l'icône et les informations de version (assets/ferrisdesk.rc) à l'exécutable.
fn main() {
    println!("cargo:rerun-if-changed=assets/ferrisdesk.rc");
    println!("cargo:rerun-if-changed=assets/ferrisdesk.ico");
    embed_resource::compile("assets/ferrisdesk.rc", embed_resource::NONE)
        .manifest_optional()
        .unwrap();
}
