use crate::{commands::LocalCommandRouter, gestures::GestureConfig};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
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
    if !path.try_exists()? {
        fs::create_dir_all(path.parent().context("Invalid config path")?)?;
        let mut file = fs::File::create_new(path)?;
        file.write_all(toml::to_string_pretty(&Config::default())?.as_bytes())?;
    }
    let data = fs::read_to_string(path)?;
    let config: Config = toml::from_str(&data).context("Check config.toml")?;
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
    fn first_run_reload_and_bad_edits() -> Result<()> {
        let dir = std::env::temp_dir().join(format!(
            "airctl-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let path = dir.join("config.toml");
        let (original, _) = load(&path)?;
        assert!(original.voice);
        assert!(fs::read_to_string(&path)?.contains("[gestures]"));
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
            "voiec=false",
            "[macros]\nx='launch'",
        ] {
            fs::write(&path, invalid)?;
            assert!(load(&path).is_err());
            assert_eq!(fs::read_to_string(&path)?, invalid);
        }
        fs::remove_file(path)?;
        fs::remove_dir(dir)?;
        Ok(())
    }
}
