//! Builds the tracker's programs, which run inside the kernel, and puts them into the agent.

use std::path::PathBuf;
use std::process::Command;

fn main() {
    const NAME: &str = "touchdown-agent-ebpf";
    for watched in ["src", "Cargo.toml", "Cargo.lock", ".cargo", "rust-toolchain.toml"] {
        println!("cargo::rerun-if-changed=ebpf/{watched}");
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("linux") {
        return;
    }
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let target = out.join("ebpf");
    let mut cargo = Command::new("cargo");
    cargo
        .current_dir("ebpf")
        .args(["build", "--release", "--locked", "--target-dir"])
        .arg(&target);
    // Those of this build are for another processor and another toolchain.
    for inherited in [
        "CARGO_ENCODED_RUSTFLAGS",
        "CARGO_TARGET_DIR",
        "RUSTC",
        "RUSTC_WORKSPACE_WRAPPER",
        "RUSTC_WRAPPER",
        "RUSTFLAGS",
        "RUSTUP_TOOLCHAIN",
    ] {
        cargo.env_remove(inherited);
    }
    let built = cargo.status().expect("running cargo for the tracker");
    assert!(built.success(), "the tracker did not build");
    std::fs::copy(target.join("bpfel-unknown-none/release").join(NAME), out.join(NAME))
        .expect("taking the tracker's programs");
}
