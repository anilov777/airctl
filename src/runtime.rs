use anyhow::{Context, Result, ensure};
use std::path::{Path, PathBuf};

pub fn models() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("AIRCTL_MODELS") {
        return std::fs::canonicalize(path).context("Check AIRCTL_MODELS");
    }
    let exe = std::env::current_exe()?;
    let folder = exe.parent().context("Missing app folder")?;
    let adjacent = folder.join("models");
    if adjacent.is_dir() {
        return Ok(adjacent);
    }
    Ok(Path::new(env!("CARGO_MANIFEST_DIR")).join("models"))
}

pub fn init(dir: &Path, cpu: bool) -> Result<()> {
    #[cfg(windows)]
    let path = {
        let mut variants = Vec::new();
        if !cpu && cfg!(feature = "cuda") {
            variants.push("cuda");
        }
        if !cpu && cfg!(feature = "directml") {
            variants.push("directml");
        }
        variants.extend(["cpu", "directml", "cuda"]);
        variants
            .into_iter()
            .map(|folder| dir.join(folder).join("onnxruntime.dll"))
            .find(|p| p.is_file())
            .context("Run scripts/download_models.ps1 first")?
    };
    #[cfg(target_os = "macos")]
    let path = {
        let _ = cpu;
        dir.join("libonnxruntime.dylib")
    };
    let configured = ort::init_from(&path)
        .with_context(|| format!("Cannot load {}", path.display()))?
        .with_telemetry(false)
        .commit();
    ensure!(
        configured,
        "Could not apply the offline settings to ONNX Runtime"
    );
    ort::environment::Environment::current()
        .context("Cannot start ONNX Runtime with telemetry off")?;
    Ok(())
}
