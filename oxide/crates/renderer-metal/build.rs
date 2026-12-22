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

    // Shaders shared with the other backends are written once, in WGSL.
    let globe_relief = out_dir.join("globe_relief.metal");
    fs::write(&globe_relief, metal_from_wgsl(&oxide_renderer_api::globe_relief::wgsl_source())?)?;

    let mut paths = vec![globe_relief];
    for entry in fs::read_dir(shader_dir)? {
        paths.push(entry?.path());
    }
    let mut air_files: Vec<PathBuf> = Vec::new();
    for path in paths {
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

/// Translates a WGSL module whose resources are all in group 0. Each buffer,
/// texture and sampler keeps its WGSL binding number as its Metal index.
fn metal_from_wgsl(source: &str) -> anyhow::Result<String> {
    use naga::back::msl;
    let module = naga::front::wgsl::parse_str(source)
        .map_err(|error| anyhow::anyhow!("{}", error.emit_to_string(source)))?;
    let info = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::empty(),
    )
    .validate(&module)
    .map_err(|error| anyhow::anyhow!("{}", error.emit_to_string(source)))?;
    let mut resources = msl::EntryPointResources {
        // Naga declares this for storage buffers. Nothing here reads a buffer's
        // length, so the compiler drops it and renderers bind nothing to it.
        sizes_buffer: Some(30),
        ..msl::EntryPointResources::default()
    };
    for (_, variable) in module.global_variables.iter() {
        let Some(binding) = &variable.binding else { continue };
        let slot = u8::try_from(binding.binding)?;
        let mut target = msl::BindTarget::default();
        match module.types[variable.ty].inner {
            naga::TypeInner::Image { .. } => target.texture = Some(slot),
            naga::TypeInner::Sampler { .. } => target.sampler = Some(msl::BindSamplerTarget::Resource(slot)),
            _ => target.buffer = Some(slot),
        }
        resources.resources.insert(binding.clone(), target);
    }
    let options = msl::Options {
        lang_version: (2, 4),
        per_entry_point_map: module.entry_points.iter()
            .map(|entry| (entry.name.clone(), resources.clone()))
            .collect(),
        fake_missing_bindings: false,
        zero_initialize_workgroup_memory: false,
        // Every loop in these shaders has a fixed bound.
        force_loop_bounding: false,
        ..msl::Options::default()
    };
    let (metal, translated) = msl::write_string(&module, &info, &options, &msl::PipelineOptions::default())?;
    for name in translated.entry_point_names {
        name?;
    }
    Ok(metal)
}

fn target_is_apple(target: &str) -> bool {
    target.contains("apple-ios") || target.contains("apple-darwin")
}
