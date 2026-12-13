// Build scripts run on the host, including when the wasm Clippy config is active.
#![allow(clippy::disallowed_methods)]

use std::{fs, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    // Watch the directory as well as its files to detect added and removed schemas.
    println!("cargo:rerun-if-changed=proto");
    let mut protos = fs::read_dir("proto/rerun/v1alpha1")?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<Vec<_>, _>>()?;
    protos.retain(|path| path.extension().is_some_and(|ext| ext == "proto"));
    protos.sort();

    let output = PathBuf::from(std::env::var_os("OUT_DIR").ok_or("OUT_DIR is not set")?)
        .join("rerun.v1alpha1.fds.bin");
    // `protox` resolves the well-known `google/protobuf` imports itself.
    let bytes = protox::Compiler::new(["proto"])?
        .include_imports(true)
        .include_source_info(true)
        .open_files(protos)?
        .encode_file_descriptor_set();

    // Preserve the mtime when an input was touched without changing the descriptor.
    if !output.exists() || fs::read(&output)? != bytes {
        fs::write(output, bytes)?;
    }
    Ok(())
}
