use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn ensure_placeholder(out_dir: &Path) -> anyhow::Result<()> {
    let placeholder = out_dir.join("default.metallib");
    if !placeholder.exists() {
        fs::write(&placeholder, &[] as &[u8])?;
    }
    Ok(())
}

fn have_tool(sdk: &str, tool: &str) -> bool {
    std::process::Command::new("xcrun")
        .args(["-sdk", sdk, "-f", tool])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn main() -> anyhow::Result<()> {
    // One library serves both output policies: pipelines specialize the
    // oxide_srgb_compositing function constant when the renderer is created,
    // never in a frame.
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let shader_dir = Path::new("shaders");
    println!("cargo:rerun-if-changed={}", shader_dir.display());

    if !shader_dir.exists() {
        if target_is_apple(&env::var("TARGET").unwrap_or_default()) {
            anyhow::bail!("Metal shader directory missing at {}", shader_dir.display());
        }
        ensure_placeholder(&out_dir)?;
        return Ok(());
    }

    let target = env::var("TARGET").unwrap_or_default();
    let sdk = if target.contains("apple-ios") {
        if target.contains("sim") {
            "iphonesimulator"
        } else {
            "iphoneos"
        }
    } else if target.contains("apple-darwin") {
        "macosx"
    } else {
        ensure_placeholder(&out_dir)?;
        return Ok(());
    };

    if !have_tool(sdk, "metal") || !have_tool(sdk, "metallib") {
        anyhow::bail!(
            "Metal toolchain not found for sdk {sdk}; cannot build renderer-metal default.metallib"
        );
    }

    let mut air_files: Vec<PathBuf> = Vec::new();
    for entry in fs::read_dir(shader_dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) == Some("metal") {
            let stem = path.file_stem().unwrap().to_string_lossy().to_string();
            let air = out_dir.join(format!("{stem}.air"));
            let status = std::process::Command::new("xcrun")
                .args(["-sdk", sdk, "metal", "-c"])
                .arg(&path)
                .args(["-o"])
                .arg(&air)
                .status()?;
            if !status.success() {
                anyhow::bail!("metal compile failed for {}", path.display());
            }
            air_files.push(air);
        }
    }
    if air_files.is_empty() {
        anyhow::bail!("no Metal shader sources found in {}", shader_dir.display());
    }
    let metallib = out_dir.join("default.metallib");
    let status = std::process::Command::new("xcrun")
        .args(["-sdk", sdk, "metallib"])
        .args(air_files.iter().map(|path| path.as_os_str()))
        .arg("-o")
        .arg(&metallib)
        .status()?;
    if !status.success() {
        anyhow::bail!("metallib link failed for {}", metallib.display());
    }
    println!("cargo:warning=Generated default.metallib");
    Ok(())
}

fn target_is_apple(target: &str) -> bool {
    target.contains("apple-ios") || target.contains("apple-darwin")
}
