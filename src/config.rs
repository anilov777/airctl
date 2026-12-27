use crate::{commands::LocalCommandRouter, gestures::GestureConfig};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

#[derive(Serialize, Deserialize, Default, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum Model {
    #[default]
    Tiny,
    Base,
}

impl Model {
    pub fn filename(self) -> &'static str {
        match self {
            Self::Tiny => "ggml-tiny.en.bin",
            Self::Base => "ggml-base.en.bin",
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub camera: u32,
    pub finger_steering: bool,
    pub voice: bool,
    pub voice_model: Model,
    pub mouth_threshold: f32,
    pub gestures: GestureConfig,
    pub macros: BTreeMap<String, String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            camera: 0,
            finger_steering: true,
            voice: true,
            voice_model: Model::Tiny,
            mouth_threshold: 0.10,
            gestures: GestureConfig::default(),
            macros: BTreeMap::new(),
        }
    }
}

pub fn path() -> Result<PathBuf> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .context("Home folder unavailable")?;
    Ok(PathBuf::from(home).join(".config/airctl/config.toml"))
}

pub fn load(path: &Path) -> Result<(Config, LocalCommandRouter)> {
    let data = match fs::read_to_string(path) {
        Ok(data) => data,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            return Ok((Config::default(), LocalCommandRouter::default()));
        }
        Err(e) => return Err(e).context("Cannot read config.toml"),
    };
    // Parser errors include the original line, which can contain private macro text.
    let config: Config = toml::from_str(&data)
        .map_err(|_| anyhow::anyhow!("Check config.toml syntax and field names"))?;
    config.gestures.validate().map_err(anyhow::Error::msg)?;
    ensure!(
        (0.01..=1.).contains(&config.mouth_threshold),
        "mouth_threshold must be between 0.01 and 1"
    );
    let router = LocalCommandRouter::new(&config.macros)?;
    Ok((config, router))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::Command;

    #[test]
    fn first_run_uses_defaults_without_creating_files() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("airctl-missing-{}", std::process::id()));
        let (config, router) = load(&dir.join("config.toml"))?;
        assert!(config.voice);
        assert_eq!(router.parse("copy"), Some(Command::Copy));
        assert!(!dir.try_exists()?);
        assert_eq!(
            toml::to_string_pretty(&config)?,
            include_str!("../settings.example.toml").replace("\r\n", "\n")
        );
        Ok(())
    }

    #[test]
    fn reload_never_rewrites_settings_or_echoes_private_values() -> Result<()> {
        let dir = std::env::temp_dir().join(format!(
            "airctl-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let path = dir.join("config.toml");
        fs::create_dir(&dir)?;
        let edited = "voice=false\n[macros]\n'add name'='type Sam'\n";
        fs::write(&path, edited)?;
        let (new, router) = load(&path)?;
        assert!(!new.voice);
        assert_eq!(router.parse("Add name."), Some(Command::Type("Sam".into())));
        assert_eq!(fs::read_to_string(&path)?, edited);
        for invalid in [
            "garbage",
            "mouth_threshold=nan",
            "[gestures]\npinch=-1",
            "[gestures]\nsmoothing=101",
            "[gestures]\nair_taps=1",
            "voiec=false",
            "[macros]\nx='launch'",
            "[macros]\n'private phrase'='private invalid action'",
            "voice='private value'",
        ] {
            fs::write(&path, invalid)?;
            let error = load(&path).err().expect("invalid settings");
            assert!(!format!("{error:#}").contains("private"));
            assert_eq!(fs::read_to_string(&path)?, invalid);
        }
        fs::remove_file(path)?;
        fs::remove_dir(dir)?;
        Ok(())
    }
}
