use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    // Watches the directory, so adding or removing a file also regenerates.
    println!("cargo:rerun-if-changed=src/ffi");

    let target = env::var("TARGET").unwrap_or_default();
    if target.contains("wasm32") {
        return;
    }

    let crate_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let cs_out = crate_dir.join("../../sdk/client/csharp/NativeMethods.g.cs");
    if let Some(parent) = cs_out.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    // Every FFI source, in a fixed order so the output is reproducible.
    let mut sources: Vec<PathBuf> = fs::read_dir(crate_dir.join("src/ffi"))
        .expect("src/ffi is readable")
        .map(|entry| entry.expect("src/ffi entry is readable").path())
        .filter(|path| path.extension().is_some_and(|e| e == "rs"))
        .collect();
    sources.sort();
    let builder = sources
        .into_iter()
        .fold(csbindgen::Builder::default(), |builder, source| {
            builder.input_extern_file(source)
        });
    let _ = builder
        .csharp_dll_name("cyg_client")
        .csharp_namespace("Cyg.Native")
        .csharp_class_name("NativeMethods")
        .generate_csharp_file(cs_out);
}
