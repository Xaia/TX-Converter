use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=icon.ico");
    println!("cargo:rerun-if-changed=build.rs");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = match env::var("CARGO_MANIFEST_DIR") {
        Ok(d) => PathBuf::from(d),
        Err(_) => return,
    };
    let out_dir = match env::var("OUT_DIR") {
        Ok(d) => PathBuf::from(d),
        Err(_) => return,
    };

    let ico_path = manifest_dir.join("icon.ico");
    if !ico_path.exists() {
        return;
    }

    let rc_path = out_dir.join("tx_converter.rc");
    let res_path = out_dir.join("tx_converter.res");
    let ico_escaped = ico_path.to_string_lossy().replace('\\', "\\\\");
    let rc_content = format!("1 ICON \"{ico_escaped}\"\n");
    if fs::write(&rc_path, rc_content).is_err() {
        return;
    }

    // Prefer MSVC rc.exe on Windows MSVC toolchains, then windres on GNU toolchains.
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let compiled = if target_env == "msvc" {
        Command::new("rc.exe")
            .arg("/nologo")
            .arg(format!("/fo{}", res_path.display()))
            .arg(&rc_path)
            .status()
            .is_ok_and(|s| s.success())
    } else {
        ["x86_64-w64-mingw32-windres", "windres"]
            .iter()
            .any(|tool| {
                Command::new(tool)
                    .args([
                        "-i",
                        &rc_path.to_string_lossy(),
                        "-O",
                        "coff",
                        "-o",
                        &res_path.to_string_lossy(),
                    ])
                    .status()
                    .is_ok_and(|s| s.success())
            })
    };

    if compiled && res_path.exists() {
        println!("cargo:rustc-link-arg-bin=tx-converter={}", res_path.display());
    }
}
