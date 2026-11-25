use std::env;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=src/ffi.rs");
    println!("cargo:rerun-if-changed=cbindgen.toml");

    let target = env::var("TARGET").unwrap_or_default();
    if target.contains("wasm32") {
        return;
    }

    let crate_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());

    if let Ok(bindings) = cbindgen::generate(&crate_dir) {
        bindings.write_to_file(crate_dir.join("include/cyg_client.h"));
    }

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
