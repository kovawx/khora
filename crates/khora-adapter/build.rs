use std::process::Command;

fn main() {
    let target = std::env::var("TARGET").unwrap_or_else(|_| "unknown".to_string());
    let pkg_ver = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.1.0".to_string());

    let git_sha = Command::new("git")
        .args(["rev-parse", "--short=7", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "dev".to_string());

    let adapter_ver = std::env::var("KHORA_ADAPTER_VERSION_OVERRIDE")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("{pkg_ver}+{git_sha}"));

    println!("cargo:rustc-env=KHORA_ADAPTER_TARGET={target}");
    println!("cargo:rustc-env=KHORA_GIT_COMMIT={git_sha}");
    println!("cargo:rustc-env=KHORA_ADAPTER_VERSION={adapter_ver}");
    println!("cargo:rerun-if-env-changed=KHORA_ADAPTER_VERSION_OVERRIDE");
    println!("cargo:rerun-if-changed=../../.git/HEAD");
    println!("cargo:rerun-if-changed=../../.git/refs/heads");
}
