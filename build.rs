use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

/// Locate `rc.exe`: first on PATH, then in the newest Windows 10/11 SDK install.
/// A plain terminal with rustup's MSVC toolchain has no rc.exe on PATH (it only
/// ships inside Visual Studio's Developer Command Prompt), so scanning the SDK
/// keeps the icon embedded without requiring a special build shell.
fn find_rc_exe() -> Option<PathBuf> {
    if let Some(path) = env::var_os("PATH") {
        for dir in env::split_paths(&path) {
            let candidate = dir.join("rc.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    let sdk_bins = [
        PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin"),
        PathBuf::from(r"C:\Program Files\Windows Kits\10\bin"),
    ];
    let mut candidates: Vec<(Vec<u32>, PathBuf)> = Vec::new();
    for base in sdk_bins {
        let Ok(entries) = fs::read_dir(base) else {
            continue;
        };
        for entry in entries.flatten() {
            let version_dir = entry.path();
            // e.g. "10.0.26100.0" — sort numerically so the newest SDK wins.
            let version: Vec<u32> = version_dir
                .file_name()
                .map(|n| n.to_string_lossy())
                .unwrap_or_default()
                .split('.')
                .filter_map(|part| part.parse().ok())
                .collect();
            if version.is_empty() {
                continue;
            }
            for arch in ["x64", "x86", "arm64"] {
                let rc = version_dir.join(arch).join("rc.exe");
                if rc.is_file() {
                    candidates.push((version.clone(), rc));
                }
            }
        }
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0));
    candidates.into_iter().map(|(_, path)| path).next()
}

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
        match find_rc_exe() {
            Some(rc_exe) => Command::new(rc_exe)
                .arg("/nologo")
                .arg(format!("/fo{}", res_path.display()))
                .arg(&rc_path)
                .status()
                .is_ok_and(|s| s.success()),
            None => {
                println!("cargo:warning=rc.exe not found on PATH or in the Windows SDK; icon will not be embedded");
                false
            }
        }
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
        println!(
            "cargo:rustc-link-arg-bin=tx-converter={}",
            res_path.display()
        );
    } else {
        println!("cargo:warning=icon.ico was NOT embedded into the executable");
    }
}
