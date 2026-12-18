use std::env;
use std::path::Path;

fn main() {
    let csrc = Path::new("csrc");
    let sources = [
        "csrc/highway_webp_decoder.cpp",
        "csrc/highway_webp_encoder.cpp",
        "csrc/hwy/targets.cc",
        "csrc/hwy/abort.cc",
    ];

    for file in sources {
        println!("cargo:rerun-if-changed={file}");
    }
    println!("cargo:rerun-if-changed=csrc/highway_dispatch.h");
    println!("cargo:rerun-if-changed=csrc/hwy");

    let profile = env::var("PROFILE").unwrap_or_default();
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();

    let mut build = cc::Build::new();
    build
        .cpp(true)
        .std("c++20")
        .include(csrc)
        .files(sources)
        // Highway requires optimization so `hwy::ChosenTarget::GetIndex()` is inlined
        // across translation units with differing `HWY_DISABLED_TARGETS`.
        .opt_level(if profile == "release" { 3 } else { 2 })
        .warnings(false);

    if target_env == "msvc" {
        build.define("__OPTIMIZE__", None);
    }

    build.compile("img_highway_webp");
}
