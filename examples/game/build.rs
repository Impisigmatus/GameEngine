fn main() -> Result<(), Box<dyn std::error::Error>> {
    let schema = "../proto/network.proto";
    println!("cargo:rerun-if-changed={schema}");
    let mut config = prost_build::Config::new();
    config.protoc_executable(protoc_bin_vendored::protoc_bin_path()?);
    config.boxed(".game.network.v1.Packet.body.world_snapshot");
    config.compile_protos(&[schema], &["../proto"])?;
    Ok(())
}
