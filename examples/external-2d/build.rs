#[cfg(feature = "marker")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=proto/game.proto");
    let mut config = prost_build::Config::new();
    config.protoc_executable(protoc_bin_vendored::protoc_bin_path()?);
    config.compile_protos(&["proto/game.proto"], &["proto"])?;
    Ok(())
}

#[cfg(not(feature = "marker"))]
fn main() {}
