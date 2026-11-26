use std::env;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=src/ffi.rs");

    let target = env::var("TARGET").unwrap_or_default();
    if target.contains("wasm32") {
        return;
    }

    let crate_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let cs_out = crate_dir.join("../../sdk/client/csharp/NativeMethods.g.cs");
    if let Some(parent) = cs_out.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = csbindgen::Builder::default()
        .input_extern_file(crate_dir.join("src/ffi.rs"))
        .csharp_dll_name("cyg_client")
        .csharp_namespace("Cyg.Native")
        .csharp_class_name("NativeMethods")
        .generate_csharp_file(cs_out);
}
