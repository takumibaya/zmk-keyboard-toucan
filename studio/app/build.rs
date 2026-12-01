fn main() {
    // The firmware's custom RPC payload (toucan.studio). See the header of proto/toucan/studio.proto for the source commit.
    let proto = "proto/toucan/studio.proto";
    println!("cargo:rerun-if-changed={proto}");
    let protoc = protoc_bin_vendored::protoc_bin_path().expect("failed to get protoc binary path");
    let mut config = prost_build::Config::new();
    config.protoc_executable(protoc);
    config.compile_protos(&[proto], &["proto/toucan"]).expect("failed to compile toucan studio proto");
}
