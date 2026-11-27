// In the config dir: settings.json (api key only with "remember me"),
// rotation.toml (the rules, same format as .1claw-rotation.toml) and
// runs.jsonl (one line per run, no values). 0600 on unix.

use crate::api::{DEFAULT_BASE_URL, KeyKind};
use crate::rotate::Run;
use crate::rules::Config;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Settings {
    pub base_url: String,
    pub kind: KeyKind,
    pub dark: bool,
    pub seed: [u8; 3],
    pub remember: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub api_key: String,
    /// repo folder for "save to repo"
    pub repo: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            base_url: DEFAULT_BASE_URL.into(),
            kind: KeyKind::User,
            dark: true,
            seed: [0x43, 0xA0, 0x47],
            remember: false,
            api_key: String::new(),
            repo: String::new(),
        }
    }
}

pub fn dir() -> Option<PathBuf> {
    directories::ProjectDirs::from("co", "1claw", "rotation-bot").map(|d| d.config_dir().to_path_buf())
}

fn read<T: for<'de> Deserialize<'de> + Default>(name: &str) -> T {
    dir().and_then(|d| std::fs::read_to_string(d.join(name)).ok()).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn write(name: &str, s: &str) {
    let Some(d) = dir() else { return };
    let _ = std::fs::create_dir_all(&d);
    let p = d.join(name);
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        if let Ok(mut f) = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&p) {
            let _ = f.set_permissions(std::fs::Permissions::from_mode(0o600));
            let _ = f.write_all(s.as_bytes());
        }
    }
    #[cfg(not(unix))]
    let _ = std::fs::write(p, s);
}

impl Settings {
    pub fn load() -> Self {
        read("settings.json")
    }

    pub fn save(&self) {
        if let Ok(s) = serde_json::to_string_pretty(self) {
            write("settings.json", &s);
        }
    }
}

pub fn rules_path() -> Option<PathBuf> {
    dir().map(|d| d.join("rotation.toml"))
}

pub fn load_rules() -> Option<Config> {
    let s = std::fs::read_to_string(rules_path()?).ok()?;
    Config::parse(&s).ok()
}

pub fn save_rules(c: &Config) {
    write("rotation.toml", &c.to_toml());
}

pub fn log_run(r: &Run) {
    let Some(d) = dir() else { return };
    let _ = std::fs::create_dir_all(&d);
    let Ok(line) = serde_json::to_string(r) else { return };
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(d.join("runs.jsonl")) {
        let _ = writeln!(f, "{line}");
    }
}

/// newest first
pub fn load_runs() -> Vec<Run> {
    let Some(d) = dir() else { return vec![] };
    let s = std::fs::read_to_string(d.join("runs.jsonl")).unwrap_or_default();
    let mut v: Vec<Run> = s.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    v.reverse();
    v.truncate(200);
    v
}
