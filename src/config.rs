use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub const DEFAULT_PORT: u16 = 9420;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub interval_ms: u64,
    pub theme: String,
    /// "braille" or "block"
    pub graph: String,
    /// "auto", "truecolor" or "256"
    pub color: String,
    pub tree: bool,
    pub kernel_threads: bool,
    pub threads: bool,
    pub sort: String,
    /// Address for the API while the TUI runs, e.g. "0.0.0.0:9420". Empty: off.
    pub listen: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            interval_ms: 1000,
            theme: "midnight".into(),
            graph: "braille".into(),
            color: "auto".into(),
            tree: false,
            kernel_threads: false,
            threads: false,
            sort: "cpu".into(),
            listen: String::new(),
        }
    }
}

pub fn dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config")
        })
        .join("emtop")
}

impl Config {
    pub fn load() -> Config {
        let path = dir().join("config.toml");
        match fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text).unwrap_or_else(|e| {
                eprintln!("emtop: ignoring {}: {e}", path.display());
                Config::default()
            }),
            Err(_) => Config::default(),
        }
    }

    pub fn save(&self) -> std::io::Result<()> {
        create_dir()?;
        let text = toml::to_string_pretty(self).map_err(std::io::Error::other)?;
        fs::write(dir().join("config.toml"), text)
    }
}

fn create_dir() -> std::io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir())
}

/// Returns the API token, generating it on first use.
pub fn token() -> std::io::Result<String> {
    let path = dir().join("token");
    if let Ok(t) = fs::read_to_string(&path) {
        let t = t.trim();
        if !t.is_empty() {
            return Ok(t.to_string());
        }
    }
    create_dir()?;
    let mut bytes = [0u8; 24];
    fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&path)?;
    writeln!(f, "{token}")?;
    Ok(token)
}
