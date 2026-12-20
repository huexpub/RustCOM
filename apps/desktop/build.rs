use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=rustcom.rc");
    println!("cargo:rerun-if-changed=assets/rustcom.ico");
    println!("cargo:rerun-if-env-changed=RUSTCOM_BUILD_VERSION");

    let version = env::var("RUSTCOM_BUILD_VERSION")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
    if version.len() > 32 || !version.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        panic!("RUSTCOM_BUILD_VERSION must contain only digits and dots: {version}");
    }
    let mut parts: Vec<u16> = version
        .split('.')
        .map(|part| {
            part.parse::<u16>()
                .unwrap_or_else(|_| panic!("Invalid version component in {version}"))
        })
        .collect();
    if !matches!(parts.len(), 3 | 4) {
        panic!("Windows resource version needs 3 or 4 numeric components: {version}");
    }
    if parts.len() == 3 {
        parts.push(0);
    }

    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let template = fs::read_to_string(manifest.join("rustcom.rc")).expect("read rustcom.rc");
    let icon = manifest
        .join("assets")
        .join("rustcom.ico")
        .display()
        .to_string()
        .replace('\\', "/");
    let resource = template
        .replace(
            "__RUSTCOM_VERSION_COMMA__",
            &format!("{},{},{},{}", parts[0], parts[1], parts[2], parts[3]),
        )
        .replace("__RUSTCOM_VERSION_STRING__", &format!("{version}\\0"))
        .replace("__RUSTCOM_ICON__", &icon);
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let generated = out_dir.join("rustcom-version.rc");
    fs::write(&generated, resource).expect("write generated resource");
    embed_resource::compile(&generated, embed_resource::NONE)
        .manifest_required()
        .expect("failed to embed Windows icon and version info");
}
