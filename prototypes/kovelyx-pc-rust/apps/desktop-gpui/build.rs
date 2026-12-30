//! Bundle only native interface keys from the shared desktop dictionaries. Never translate
//! user/provider titles by matching their text; widgets choose explicit resource identifiers.
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    path::PathBuf,
};
/// The icon of the program and of its windows, and what Windows shows about the file.
fn windows_resources() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let icon = "assets/icons/icon.ico";
    println!("cargo:rerun-if-changed={icon}");
    let mut resources = winresource::WindowsResource::new();
    // GPUI looks for number 1.
    resources
        .set_icon_with_id(icon, "1")
        .set("ProductName", "Kovelyx-Essai")
        .set("FileDescription", "Kovelyx-Essai");
    resources.compile().expect("embed the Nuvio application icon");
}

/// The program brings the C++ runtime along when it is built for others. Windows has the rest of what it
/// needs, but `vcruntime140.dll` only comes with other programs.
fn windows_runtime() {
    let is = |name: &str, value: &str| env::var(name).as_deref() == Ok(value);
    if is("CARGO_CFG_TARGET_ENV", "msvc") && is("PROFILE", "release") {
        static_vcruntime::metabuild();
    }
}

/// The view under the window that libmpv draws the player's picture into.
fn macos_video() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let source = "native/macos/video_layer.m";
    println!("cargo:rerun-if-changed={source}");
    cc::Build::new()
        .file(source)
        .flag("-fobjc-arc")
        .flag("-Wno-deprecated-declarations")
        .compile("nuvio_video_layer");
    // The bundled libmpv and its companions lie beside the program.
    println!("cargo:rustc-link-arg-bins=-Wl,-rpath,@executable_path");
    for framework in ["Cocoa", "IOKit", "OpenGL", "QuartzCore"] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}

fn main() {
    windows_resources();
    windows_runtime();
    macos_video();
    // Build scripts can be reused by Cargo across worktrees. Read resources from the
    // crate being built at execution time, not the crate which compiled this helper.
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("Cargo manifest directory"));
    let root = manifest.join("../../assets/i18n");
    let keys_path = manifest.join("locales.keys");
    let source_keys = fs::read_to_string(&keys_path).expect("native translation keys");
    let keys = source_keys
        .lines()
        .filter(|s| !s.is_empty())
        .collect::<BTreeSet<_>>();
    println!("cargo:rerun-if-changed={}", keys_path.display());
    println!("cargo:rerun-if-changed={}", root.display());
    let mut rows = BTreeMap::new();
    for dir in fs::read_dir(root).expect("desktop language dictionaries") {
        let path = dir.unwrap().path();
        if path.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        let code = path.file_stem().unwrap().to_str().unwrap();
        let data: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        for key in &keys {
            // `key.one` and `key.other` are the two forms of a text that depends on a number.
            let entry = match key.split_once('.') {
                Some((key, form)) => data.get(key).and_then(|forms| forms.get(form)),
                None => data.get(key),
            };
            if let Some(value) = entry.and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                rows.insert((code.to_string(), key.to_string()), value.to_string());
            } else if code == "en" {
                panic!("unknown English native translation key {key}");
            }
        }
    }
    let mut generated = String::from("static MESSAGES:&[(&str,&str,&str)]=&[\n");
    for ((code, key), value) in rows {
        generated.push_str(&format!("({code:?},{key:?},{value:?}),\n"));
    }
    generated.push_str("];\n");
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("locale.rs"),
        generated,
    )
    .unwrap();
}
