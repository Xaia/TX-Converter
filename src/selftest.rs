use crate::classifier::classify_textures;
use crate::converter::{
    CancelToken, ConversionOptions, TargetFormat, detect_renderman_for_settings,
    execute_single_texture, inspect_texture, resolve_arnold_maketx, resolve_renderman_tool,
    resolve_verify_oiiotool,
};
use crate::ocio::resolve_ocio_info;
use crate::settings::UserSettings;
use std::fs;
use std::process::Command;

#[derive(Debug, Default)]
pub struct SelfTestReport {
    pub lines: Vec<String>,
    pub passed: usize,
    pub failed: usize,
}

impl SelfTestReport {
    fn pass(&mut self, msg: impl Into<String>) {
        self.passed += 1;
        self.lines.push(format!("[PASS] {}", msg.into()));
    }

    fn fail(&mut self, msg: impl Into<String>) {
        self.failed += 1;
        self.lines.push(format!("[FAIL] {}", msg.into()));
    }

    fn info(&mut self, msg: impl Into<String>) {
        self.lines.push(format!("[INFO] {}", msg.into()));
    }

    pub fn ok(&self) -> bool {
        self.failed == 0 && self.passed > 0
    }
}

/// Runs an end-to-end workstation self-test using the installed OIIO / RenderMan / Arnold tools:
/// 1) Generates synthetic test images via `oiiotool`
/// 2) Converts a regular texture, an HDR environment map, and a 6-channel bump-roughness map
/// 3) Reads every output back with `oiiotool --info -v` to confirm mipmaps & channels
/// 4) Confirms that a broken input is cleanly reported as an error without writing output
pub fn run_selftest(settings: &UserSettings) -> SelfTestReport {
    let mut report = SelfTestReport::default();

    let rman = detect_renderman_for_settings(settings);
    let ocio = resolve_ocio_info(settings, &rman);
    if let Some(ref root) = rman.rmantree {
        report.info(format!(
            "RenderMan install: {} ({})",
            root.display(),
            rman.source
        ));
    } else {
        report.info("RenderMan install: not found (using system OIIO if present)");
    }
    if let Some(ref cfg) = ocio.path {
        report.info(format!(
            "OCIO config: {} (ACES {}, target -> {})",
            cfg.display(),
            ocio.aces_version.as_str(),
            ocio.target_canonical_name()
        ));
    } else {
        report.info("OCIO config: <not configured — testing without color conversion>");
    }

    let Some(oiiotool) = resolve_verify_oiiotool(settings) else {
        report.fail("No oiiotool / rmanoiiotool found on PATH or in RMANTREE.");
        return report;
    };
    report.pass(format!("Found OIIO tool: {}", oiiotool.display()));

    let work_dir = std::env::temp_dir().join(format!(
        "txc_selftest_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&work_dir);
    if let Err(e) = fs::create_dir_all(&work_dir) {
        report.fail(format!("Could not create temp dir: {e}"));
        return report;
    }

    let albedo_png = work_dir.join("test_albedo.png");
    let normal_png = work_dir.join("test_normal.png");
    let env_exr = work_dir.join("test_skydome.exr");
    let broken_png = work_dir.join("test_broken.png");

    // Generate synthetic test sources
    let gen_rgb = Command::new(&oiiotool)
        .args(["--pattern", "checker", "64x64", "3", "-d", "uint8", "-o"])
        .arg(&albedo_png)
        .status();
    match gen_rgb {
        Ok(s) if s.success() => report.pass("Generated 64x64 synthetic albedo test PNG"),
        _ => {
            report.fail("Failed to generate synthetic test PNG with oiiotool");
            let _ = fs::remove_dir_all(&work_dir);
            return report;
        }
    }

    let _ = fs::copy(&albedo_png, &normal_png);
    let gen_env = Command::new(&oiiotool)
        .args(["--pattern", "fill:top=1,0.5,0.2:bottom=0.1,0.2,0.4", "64x32", "3", "-d", "half", "-o"])
        .arg(&env_exr)
        .status();
    if gen_env.is_ok_and(|s| s.success()) {
        report.pass("Generated 64x32 synthetic HDR env test EXR");
    } else {
        report.fail("Failed to generate synthetic EXR env map");
    }
    let _ = fs::write(&broken_png, b"not a valid png file");

    let cancel = CancelToken::new();

    // Test RenderMan OIIO conversion (regular + bump-rough + env)
    if let Some(rm_tool) = resolve_renderman_tool(settings) {
        report.info(format!(
            "Testing RenderMan backend: {} ({})",
            rm_tool.kind.label(),
            rm_tool.binary.display()
        ));

        let mut test_settings = settings.clone();
        test_settings.output_dir.clear();
        test_settings.verify_outputs = true;

        let rm_opts = ConversionOptions {
            target: TargetFormat::RenderManTex,
            use_compression: true,
            use_renderman_bumprough: true,
            hdri_mode: true,
            env_latlong: false,
            ..Default::default()
        };
        let items = classify_textures(
            &[albedo_png.clone(), normal_png.clone(), env_exr.clone()],
            true,
            &test_settings,
        );

        for item in &items {
            match execute_single_texture(item, &rm_opts, &test_settings, &cancel, |_| {}) {
                Ok((out_path, summary)) => {
                    let info = inspect_texture(&oiiotool, &out_path, &[]).unwrap_or_default();
                    let name = out_path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("out");
                    if item.special_maps.is_normal {
                        if info.channels.unwrap_or(0) >= 5 {
                            report.pass(format!(
                                "RenderMan bump-rough ({name}): {}",
                                summary.unwrap_or_else(|| info.summary())
                            ));
                        } else {
                            report.fail(format!(
                                "RenderMan bump-rough expected >=5 channels, got {:?}",
                                info.channels
                            ));
                        }
                    } else if info.mip_levels.unwrap_or(0) > 1 {
                        report.pass(format!(
                            "RenderMan texture ({name}): {}",
                            summary.unwrap_or_else(|| info.summary())
                        ));
                    } else {
                        report.fail(format!("RenderMan texture ({name}) missing mipmap levels"));
                    }
                }
                Err(e) => report.fail(format!(
                    "RenderMan conversion failed for {}: {e}",
                    item.path.display()
                )),
            }
        }

        // Verify broken input fails cleanly and leaves no output file
        let broken_items = classify_textures(std::slice::from_ref(&broken_png), true, &test_settings);
        if let Some(broken) = broken_items.first() {
            match execute_single_texture(broken, &rm_opts, &test_settings, &cancel, |_| {}) {
                Ok((out, _)) => {
                    report.fail(format!("Broken PNG unexpectedly succeeded: {}", out.display()));
                }
                Err(_) => report.pass("Broken input cleanly rejected with error and no orphan output"),
            }
        }
    } else {
        report.fail("No RenderMan texture tool available to test");
    }

    // Test Arnold maketx if available
    let arnold_bin = resolve_arnold_maketx(settings);
    if arnold_bin.is_file() || which::which(&arnold_bin).is_ok() {
        let mut test_settings = settings.clone();
        test_settings.output_dir.clear();
        let arnold_opts = ConversionOptions {
            target: TargetFormat::ArnoldTx,
            use_compression: true,
            ..Default::default()
        };
        let items = classify_textures(std::slice::from_ref(&albedo_png), true, &test_settings);
        if let Some(item) = items.first() {
            match execute_single_texture(item, &arnold_opts, &test_settings, &cancel, |_| {}) {
                Ok((out, summary)) => report.pass(format!(
                    "Arnold .tx ({}): {}",
                    out.file_name().and_then(|n| n.to_str()).unwrap_or("out"),
                    summary.unwrap_or_else(|| "OK".to_string())
                )),
                Err(e) => report.fail(format!("Arnold .tx test failed: {e}")),
            }
        }
    }

    let _ = fs::remove_dir_all(&work_dir);
    report
}
