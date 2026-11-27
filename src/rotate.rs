// Doing the rotations, and telling people about it afterwards.
// Shared by the CLI (GitHub Action) and the app's "run now".

use crate::api::Client;
use crate::rules::{Config, Item, Strategy, generate, plan};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::process::Command;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "result", rename_all = "lowercase")]
pub enum Outcome {
    Rotated { version: i64 },
    Planned,
    Manual,
    Failed { error: String },
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ItemResult {
    pub name: String,
    pub strategy: Strategy,
    pub old_version: i64,
    pub expired_at: Option<String>,
    pub outcome: Outcome,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Run {
    pub started: String,
    pub finished: String,
    pub dry_run: bool,
    pub checked: usize,
    pub results: Vec<ItemResult>,
}

impl Run {
    pub fn count(&self, f: impl Fn(&Outcome) -> bool) -> usize {
        self.results.iter().filter(|r| f(&r.outcome)).count()
    }
    pub fn rotated(&self) -> usize {
        self.count(|o| matches!(o, Outcome::Rotated { .. }))
    }
    pub fn failed(&self) -> usize {
        self.count(|o| matches!(o, Outcome::Failed { .. }))
    }
    pub fn manual(&self) -> usize {
        self.count(|o| matches!(o, Outcome::Manual))
    }
    pub fn planned(&self) -> usize {
        self.count(|o| matches!(o, Outcome::Planned))
    }
}

pub fn now() -> String {
    Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// every secret in the configured vaults, planned against the rules
pub fn fetch(c: &mut Client, cfg: &Config) -> Result<Vec<Item>, String> {
    let mut all = vec![];
    for v in c.vaults()? {
        if !cfg.vaults.is_empty() && !cfg.vaults.contains(&v.name) {
            continue;
        }
        for s in c.secrets(&v.id)? {
            all.push((v.id.clone(), v.name.clone(), s));
        }
    }
    Ok(plan(cfg, all))
}

fn shell(cmd: &str) -> Command {
    #[cfg(windows)]
    {
        let mut c = Command::new("cmd");
        c.args(["/C", cmd]);
        c
    }
    #[cfg(not(windows))]
    {
        let mut c = Command::new("sh");
        c.args(["-c", cmd]);
        c
    }
}

/// Rotate one secret. Values only live in memory here and are never logged.
pub fn rotate_one(c: &mut Client, cfg: &Config, item: &Item) -> Outcome {
    let rule = item.rule.map(|i| cfg.rules[i].clone()).unwrap_or_default();
    let days = rule.extend_days.unwrap_or(cfg.extend_days);
    let expires = (days > 0).then(|| (Utc::now() + chrono::Duration::days(days)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
    let (vid, path) = (item.vault_id.as_str(), item.secret.path.as_str());
    let kind = if item.secret.kind.is_empty() { "generic" } else { item.secret.kind.as_str() };
    let mut meta = item.secret.metadata.clone().filter(Value::is_object).unwrap_or_else(|| json!({}));
    meta["rotated_by"] = json!("rotation-bot");
    meta["rotated_at"] = json!(now());

    let new_value = match item.strategy {
        Strategy::Manual => return Outcome::Manual,
        Strategy::Generate => match generate(rule.length.clamp(8, 1024), &rule.charset) {
            Ok(v) => v,
            Err(e) => return Outcome::Failed { error: e },
        },
        Strategy::Server => {
            // 1Claw makes the value. It doesn't take an expiry, so read it back
            // and write it once more with one (costs one extra version).
            if let Err(e) = c.rotate(vid, path, rule.length.clamp(8, 1024), &rule.charset) {
                return Outcome::Failed { error: e };
            }
            match c.secret(vid, path) {
                Ok(s) => s.value,
                Err(e) => return Outcome::Failed { error: format!("rotated, but couldn't set the new expiry: {e}") },
            }
        }
        Strategy::Command => {
            if rule.command.trim().is_empty() {
                return Outcome::Failed { error: "strategy is command but no command is set".into() };
            }
            let mut cmd = shell(&rule.command);
            cmd.env("ROTATION_VAULT", &item.vault).env("ROTATION_PATH", path);
            // only hand over the old value if the script asks for it
            if rule.command.contains("ROTATION_OLD_VALUE") || std::env::var("ROTATION_PASS_OLD").is_ok() {
                match c.secret(vid, path) {
                    Ok(s) => {
                        cmd.env("ROTATION_OLD_VALUE", s.value);
                    }
                    Err(e) => return Outcome::Failed { error: format!("couldn't read the old value: {e}") },
                }
            }
            match cmd.output() {
                Ok(o) if o.status.success() => {
                    let v = String::from_utf8_lossy(&o.stdout).trim_end_matches(['\n', '\r']).to_string();
                    if v.is_empty() {
                        return Outcome::Failed { error: "command printed nothing".into() };
                    }
                    v
                }
                Ok(o) => {
                    let err = String::from_utf8_lossy(&o.stderr);
                    return Outcome::Failed { error: format!("command exited {}: {}", o.status.code().unwrap_or(-1), err.lines().last().unwrap_or("").trim()) };
                }
                Err(e) => return Outcome::Failed { error: format!("couldn't run command: {e}") },
            }
        }
    };

    let version = match c.put(vid, path, kind, &new_value, &meta, expires.as_deref()) {
        Ok(m) => m.version,
        Err(e) => return Outcome::Failed { error: e },
    };
    if !rule.after.trim().is_empty() {
        let mut cmd = shell(&rule.after);
        cmd.env("ROTATION_VAULT", &item.vault).env("ROTATION_PATH", path).env("ROTATION_VERSION", version.to_string());
        if rule.after.contains("ROTATION_NEW_VALUE") {
            cmd.env("ROTATION_NEW_VALUE", &new_value);
        }
        match cmd.status() {
            Ok(s) if s.success() => {}
            Ok(s) => return Outcome::Failed { error: format!("rotated to v{version}, but the after hook exited {}", s.code().unwrap_or(-1)) },
            Err(e) => return Outcome::Failed { error: format!("rotated to v{version}, but the after hook failed: {e}") },
        }
    }
    Outcome::Rotated { version }
}

/// The whole job: rotate everything that's due. `only` limits it to one secret (the app's "rotate now").
pub fn run(c: &mut Client, cfg: &Config, dry_run: bool, only: Option<&str>, log: &mut dyn FnMut(&ItemResult)) -> Result<Run, String> {
    let started = now();
    let items = fetch(c, cfg)?;
    let n = Utc::now();
    let mut results = vec![];
    for it in items.iter().filter(|i| match only {
        Some(name) => i.name() == name,
        None => i.due(cfg.days_ahead, n),
    }) {
        let outcome = if dry_run {
            if it.strategy == Strategy::Manual { Outcome::Manual } else { Outcome::Planned }
        } else {
            rotate_one(c, cfg, it)
        };
        let r = ItemResult { name: it.name(), strategy: it.strategy, old_version: it.secret.version, expired_at: it.secret.expires_at.clone(), outcome };
        log(&r);
        results.push(r);
    }
    Ok(Run { started, finished: now(), dry_run, checked: items.len(), results })
}

// --- reporting ---

pub fn line(r: &ItemResult) -> String {
    match &r.outcome {
        Outcome::Rotated { version } => format!("✅ {}  v{} → v{version}  ({})", r.name, r.old_version, r.strategy.label()),
        Outcome::Planned => format!("🕑 {}  would rotate ({})", r.name, r.strategy.label()),
        Outcome::Manual => format!("✋ {}  needs a human", r.name),
        Outcome::Failed { error } => format!("❌ {}  {error}", r.name),
    }
}

pub fn headline(run: &Run) -> String {
    if run.results.is_empty() {
        return format!("🔄 nothing due ({} secrets checked)", run.checked);
    }
    if run.dry_run {
        return format!("🔄 dry run: {} would rotate, {} need a human", run.planned(), run.manual());
    }
    let mut s = format!("🔄 rotated {} secret{}", run.rotated(), if run.rotated() == 1 { "" } else { "s" });
    if run.failed() > 0 {
        s += &format!(", {} failed", run.failed());
    }
    if run.manual() > 0 {
        s += &format!(", {} need a human", run.manual());
    }
    s
}

/// for $GITHUB_STEP_SUMMARY and the issue body
pub fn markdown(run: &Run) -> String {
    let mut s = format!("## {}\n\n", headline(run));
    if !run.results.is_empty() {
        s += "| | secret | strategy | result |\n|---|---|---|---|\n";
        for r in &run.results {
            let (icon, res) = match &r.outcome {
                Outcome::Rotated { version } => ("✅", format!("v{} → v{version}", r.old_version)),
                Outcome::Planned => ("🕑", "would rotate".into()),
                Outcome::Manual => ("✋", "rotate by hand, then update it in 1Claw".into()),
                Outcome::Failed { error } => ("❌", error.replace('|', "/")),
            };
            s += &format!("| {icon} | `{}` | {} | {res} |\n", r.name, r.strategy.label());
        }
    }
    s += &format!("\n<sub>{} secrets checked · {} · rotation-bot for 1Claw</sub>\n", run.checked, run.finished);
    s
}

pub fn chat(run: &Run) -> String {
    let mut s = headline(run);
    for r in run.results.iter().take(15) {
        s += "\n";
        s += &line(r);
    }
    s
}

/// shields.io endpoint badge
pub fn badge(run: &Run) -> String {
    let (msg, color) = if run.failed() > 0 {
        (format!("{} failed", run.failed()), "red")
    } else if run.manual() > 0 {
        (format!("{} need a human", run.manual()), "orange")
    } else {
        (format!("ok · {}", &run.finished[..10.min(run.finished.len())]), "brightgreen")
    };
    json!({ "schemaVersion": 1, "label": "secrets rotated", "message": msg, "color": color }).to_string()
}

pub fn notify(url: &str, text: &str) -> Result<(), String> {
    let body = if url.contains("discord.com") || url.contains("discordapp.com") { json!({ "content": text }) } else { json!({ "text": text }) };
    let r = reqwest::blocking::Client::new().post(url).json(&body).send().map_err(|e| e.to_string())?;
    if r.status().is_success() { Ok(()) } else { Err(format!("webhook said {}", r.status())) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn res(o: Outcome) -> ItemResult {
        ItemResult { name: "production/stripe/key".into(), strategy: Strategy::Generate, old_version: 4, expired_at: None, outcome: o }
    }

    #[test]
    fn summaries() {
        let run = Run {
            finished: "2026-11-27T10:00:00Z".into(),
            checked: 9,
            results: vec![res(Outcome::Rotated { version: 5 }), res(Outcome::Failed { error: "boom".into() }), res(Outcome::Manual)],
            ..Default::default()
        };
        assert_eq!(headline(&run), "🔄 rotated 1 secret, 1 failed, 1 need a human");
        assert!(markdown(&run).contains("v4 → v5"));
        assert!(badge(&run).contains("\"red\""));
        let ok = Run { finished: "2026-11-27T10:00:00Z".into(), results: vec![res(Outcome::Rotated { version: 5 })], ..Default::default() };
        assert!(badge(&ok).contains("ok · 2026-11-27"));
        assert_eq!(headline(&Run { checked: 3, ..Default::default() }), "🔄 nothing due (3 secrets checked)");
    }
}
