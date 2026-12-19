fn main() {
    println!("cargo:rerun-if-changed=rustcom.rc");
    println!("cargo:rerun-if-changed=assets/rustcom.ico");
    embed_resource::compile("rustcom.rc", embed_resource::NONE)
        .manifest_required()
        .expect("failed to embed Windows icon and version info");
}
