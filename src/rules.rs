// .1claw-rotation.toml: which secrets get rotated, how, and when.
// Plus the planner that turns "secrets + config" into a to-do list.

use crate::api::SecretMeta;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

pub const FILE_NAME: &str = ".1claw-rotation.toml";

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Strategy {
    /// random value made here (OS RNG), written as a new version
    #[default]
    Generate,
    /// 1Claw makes the value itself (secret-rotate)
    Server,
    /// your script prints the new value, e.g. after changing a DB password
    Command,
    /// can't be automated: open an issue / ping a human
    Manual,
}

impl Strategy {
    #[cfg_attr(not(feature = "gui"), allow(dead_code))]
    pub const ALL: [Strategy; 4] = [Strategy::Generate, Strategy::Server, Strategy::Command, Strategy::Manual];

    pub fn label(self) -> &'static str {
        match self {
            Strategy::Generate => "generate",
            Strategy::Server => "server",
            Strategy::Command => "command",
            Strategy::Manual => "manual",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Rule {
    /// glob on the secret path, optionally "vault:path" (`*`, `**`, `?`)
    #[serde(rename = "match")]
    pub pattern: String,
    pub strategy: Strategy,
    pub length: u32,
    /// hex, base64, alphanumeric or ascii
    pub charset: String,
    /// for strategy = "command": prints the new value on stdout
    #[serde(skip_serializing_if = "String::is_empty")]
    pub command: String,
    /// run after a successful rotation (restart a service, redeploy...)
    #[serde(skip_serializing_if = "String::is_empty")]
    pub after: String,
    /// how long the new version is valid, overrides the top-level value
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extend_days: Option<i64>,
}

impl Default for Rule {
    fn default() -> Self {
        Self { pattern: "**".into(), strategy: Strategy::Generate, length: 40, charset: "alphanumeric".into(), command: String::new(), after: String::new(), extend_days: None }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Config {
    /// rotate anything expiring within this many days
    pub days_ahead: i64,
    /// new expiry = now + this
    pub extend_days: i64,
    /// vault names to look at, empty = all
    pub vaults: Vec<String>,
    /// what to do with expiring secrets no rule matches
    pub unmatched: Strategy,
    /// slack or discord incoming webhook. "$ENV_VAR" is read from the environment
    #[serde(skip_serializing_if = "String::is_empty")]
    pub webhook: String,
    #[serde(rename = "rule")]
    pub rules: Vec<Rule>,
}

impl Default for Config {
    fn default() -> Self {
        Self { days_ahead: 7, extend_days: 90, vaults: vec![], unmatched: Strategy::Manual, webhook: String::new(), rules: vec![] }
    }
}

pub const EXAMPLE: &str = r#"# rotation-bot config. Secrets expiring within `days_ahead` get rotated.
days_ahead = 7
extend_days = 90          # new expiry after a rotation
vaults = []               # e.g. ["production"], empty = every vault
unmatched = "manual"      # expiring secrets no rule matches: open an issue
webhook = "$ROTATION_WEBHOOK"   # slack or discord, optional

# first matching rule wins
[[rule]]
match = "production:stripe/*"
strategy = "manual"       # needs the stripe dashboard

[[rule]]
match = "db/**"
strategy = "command"
command = "./scripts/rotate-db-password.sh"   # prints the new password
after = "kubectl rollout restart deploy/api"

[[rule]]
match = "**/webhook_secret"
strategy = "server"       # 1Claw generates it
length = 48
charset = "hex"

[[rule]]
match = "**"
strategy = "generate"
length = 40
charset = "alphanumeric"
"#;

impl Config {
    pub fn parse(s: &str) -> Result<Self, String> {
        toml::from_str(s).map_err(|e| e.to_string())
    }

    #[cfg_attr(not(feature = "gui"), allow(dead_code))]
    pub fn to_toml(&self) -> String {
        toml::to_string_pretty(self).unwrap_or_default()
    }

    pub fn webhook_url(&self) -> Option<String> {
        let w = self.webhook.trim();
        let w = match w.strip_prefix('$') {
            Some(var) => std::env::var(var).ok()?,
            None => w.to_string(),
        };
        (!w.is_empty()).then_some(w)
    }

    pub fn rule_for(&self, vault: &str, path: &str) -> Option<(usize, &Rule)> {
        self.rules.iter().enumerate().find(|(_, r)| rule_matches(&r.pattern, vault, path))
    }
}

pub fn rule_matches(pattern: &str, vault: &str, path: &str) -> bool {
    match pattern.split_once(':') {
        Some((v, p)) => glob_match(v, vault) && glob_match(p, path),
        None => glob_match(pattern, path),
    }
}

/// `*` = anything inside one segment, `**` = any number of segments, `?` = one char
pub fn glob_match(pattern: &str, path: &str) -> bool {
    let p: Vec<&str> = pattern.trim_matches('/').split('/').collect();
    let s: Vec<&str> = path.trim_matches('/').split('/').collect();
    segs(&p, &s)
}

fn segs(p: &[&str], s: &[&str]) -> bool {
    match p.first() {
        None => s.is_empty(),
        Some(&"**") => (0..=s.len()).any(|i| segs(&p[1..], &s[i..])),
        Some(seg) => !s.is_empty() && one(seg.as_bytes(), s[0].as_bytes()) && segs(&p[1..], &s[1..]),
    }
}

fn one(p: &[u8], s: &[u8]) -> bool {
    match p.first() {
        None => s.is_empty(),
        Some(b'*') => (0..=s.len()).any(|i| one(&p[1..], &s[i..])),
        Some(b'?') => !s.is_empty() && one(&p[1..], &s[1..]),
        Some(c) => s.first() == Some(c) && one(&p[1..], &s[1..]),
    }
}

#[derive(Clone, Debug)]
pub struct Item {
    pub vault_id: String,
    pub vault: String,
    pub secret: SecretMeta,
    pub expires: Option<DateTime<Utc>>,
    /// rule index, None = unmatched
    pub rule: Option<usize>,
    pub strategy: Strategy,
}

impl Item {
    pub fn days_left(&self, now: DateTime<Utc>) -> Option<i64> {
        self.expires.map(|e| {
            let s = (e - now).num_seconds();
            // round towards "sooner" so 0.5 days left reads as 0
            if s < 0 { -((-s + 86399) / 86400) } else { s / 86400 }
        })
    }

    pub fn due(&self, days_ahead: i64, now: DateTime<Utc>) -> bool {
        self.expires.is_some_and(|e| e <= now + chrono::Duration::days(days_ahead))
    }

    pub fn name(&self) -> String {
        format!("{}/{}", self.vault, self.secret.path)
    }
}

/// every secret with its rule, soonest expiry first, no-expiry last
pub fn plan(cfg: &Config, secrets: Vec<(String, String, SecretMeta)>) -> Vec<Item> {
    let mut out: Vec<Item> = secrets
        .into_iter()
        .filter(|(_, vname, _)| cfg.vaults.is_empty() || cfg.vaults.iter().any(|v| v == vname))
        .map(|(vid, vname, s)| {
            let expires = s.expires_at.as_deref().and_then(|e| DateTime::parse_from_rfc3339(e).ok()).map(|t| t.with_timezone(&Utc));
            let hit = cfg.rule_for(&vname, &s.path);
            Item { strategy: hit.map(|(_, r)| r.strategy).unwrap_or(cfg.unmatched), rule: hit.map(|(i, _)| i), vault_id: vid, vault: vname, secret: s, expires }
        })
        .collect();
    out.sort_by(|a, b| match (a.expires, b.expires) {
        (Some(x), Some(y)) => x.cmp(&y),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.name().cmp(&b.name()),
    });
    out
}

/// random value from the OS RNG. Rejection sampling so there's no modulo bias.
pub fn generate(length: u32, charset: &str) -> Result<String, String> {
    let alphabet: Vec<u8> = match charset {
        "hex" => b"0123456789abcdef".to_vec(),
        "base64" => b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/".to_vec(),
        "ascii" => (33u8..127).filter(|c| !matches!(c, b'"' | b'\'' | b'\\' | b'`')).collect(),
        _ => b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789".to_vec(),
    };
    let n = alphabet.len();
    let limit = 256 - (256 % n);
    let mut out = String::with_capacity(length as usize);
    let mut buf = [0u8; 64];
    while out.len() < length as usize {
        getrandom::fill(&mut buf).map_err(|e| format!("rng: {e}"))?;
        for &b in &buf {
            if (b as usize) < limit && out.len() < length as usize {
                out.push(alphabet[b as usize % n] as char);
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(path: &str, exp: Option<DateTime<Utc>>) -> SecretMeta {
        SecretMeta { path: path.into(), expires_at: exp.map(|e| e.to_rfc3339()), ..Default::default() }
    }

    #[test]
    fn example_parses() {
        let c = Config::parse(EXAMPLE).unwrap();
        assert_eq!(c.rules.len(), 4);
        assert_eq!(c.rules[1].strategy, Strategy::Command);
        assert_eq!(c.rules[2].length, 48);
        assert_eq!(c.unmatched, Strategy::Manual);
        // round trip
        assert_eq!(Config::parse(&c.to_toml()).unwrap(), c);
    }

    #[test]
    fn matching() {
        assert!(rule_matches("production:stripe/*", "production", "stripe/secret_key"));
        assert!(!rule_matches("production:stripe/*", "staging", "stripe/secret_key"));
        assert!(rule_matches("**/webhook_secret", "x", "github/webhook_secret"));
        assert!(rule_matches("db/**", "x", "db/prod/password"));
        assert!(!rule_matches("db/*", "x", "db/prod/password"));
    }

    #[test]
    fn planning() {
        let now = Utc::now();
        let c = Config::parse(EXAMPLE).unwrap();
        let s = vec![
            ("v1".into(), "production".into(), meta("misc/token", Some(now + chrono::Duration::days(30)))),
            ("v1".into(), "production".into(), meta("stripe/secret_key", Some(now + chrono::Duration::days(2)))),
            ("v1".into(), "production".into(), meta("db/password", Some(now - chrono::Duration::days(1)))),
            ("v1".into(), "production".into(), meta("no/expiry", None)),
        ];
        let p = plan(&c, s);
        assert_eq!(p[0].secret.path, "db/password");
        assert_eq!(p[0].strategy, Strategy::Command);
        assert_eq!(p[1].strategy, Strategy::Manual);
        assert_eq!(p[3].secret.path, "no/expiry");
        assert!(p[0].due(7, now) && p[1].due(7, now) && !p[2].due(7, now));
        assert_eq!(p[0].days_left(now), Some(-1));
    }

    #[test]
    fn generator() {
        let v = generate(64, "hex").unwrap();
        assert_eq!(v.len(), 64);
        assert!(v.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(generate(32, "alphanumeric").unwrap(), generate(32, "alphanumeric").unwrap());
    }
}
