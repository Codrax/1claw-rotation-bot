// The part that runs in CI.
//
//   rotation-bot check                 what's expiring and what would happen
//   rotation-bot run [--dry-run]       rotate everything that's due
//   rotation-bot init                  example config + GitHub workflow

use crate::api::{Client, Credentials, DEFAULT_BASE_URL, KeyKind};
use crate::rotate::{self, Outcome};
use crate::rules::{Config, EXAMPLE, FILE_NAME};
use std::io::Write;
use std::path::{Path, PathBuf};

const HELP: &str = "rotation-bot: rotate expiring 1Claw secrets on a schedule

usage:
  rotation-bot                          open the app
  rotation-bot check [--config F]       list secrets and what would happen to them
  rotation-bot run [options]            rotate everything that's due
      --config F      config file (default ./.1claw-rotation.toml)
      --dry-run       just say what would happen
      --only V/PATH   rotate this one secret now, due or not
      --badge F       write a shields.io endpoint badge json
      --report F      write the markdown summary
  rotation-bot init                     write an example config and GitHub workflow

Needs ONECLAW_API_KEY (ONECLAW_BASE_URL to point elsewhere).
In GitHub Actions it also writes the step summary and sets outputs
rotated / failed / manual.";

pub const WORKFLOW: &str = r#"name: rotate secrets

on:
  schedule:
    - cron: "17 6 * * *"   # every day, 06:17 UTC
  workflow_dispatch:
    inputs:
      dry-run:
        type: boolean
        default: false

permissions:
  contents: write   # to commit the badge
  issues: write     # to open "needs a human" issues

jobs:
  rotate:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: Codrax/1claw-rotation-bot@main
        with:
          api-key: ${{ secrets.ONECLAW_API_KEY }}
          webhook: ${{ secrets.ROTATION_WEBHOOK }}
          dry-run: ${{ inputs.dry-run || false }}
"#;

fn flag(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
}

fn fail(e: &str) -> i32 {
    eprintln!("rotation-bot: {e}");
    1
}

pub fn load_config(explicit: Option<&str>) -> Result<(Config, PathBuf), String> {
    let p = explicit.map(PathBuf::from).unwrap_or_else(|| PathBuf::from(FILE_NAME));
    match std::fs::read_to_string(&p) {
        Ok(s) => Config::parse(&s).map(|c| (c, p.clone())).map_err(|e| format!("{}: {e}", p.display())),
        Err(_) if explicit.is_none() => {
            #[cfg(feature = "gui")]
            if let Some(c) = crate::config::load_rules() {
                return Ok((c, crate::config::rules_path().unwrap_or_default()));
            }
            Ok((Config::default(), PathBuf::from("(defaults)")))
        }
        Err(e) => Err(format!("{}: {e}", p.display())),
    }
}

pub fn client() -> Result<Client, String> {
    let key = std::env::var("ONECLAW_API_KEY").ok().filter(|k| !k.trim().is_empty());
    #[cfg(feature = "gui")]
    let key = key.or_else(|| {
        let s = crate::config::Settings::load();
        (!s.api_key.is_empty()).then_some(s.api_key)
    });
    let key = key.ok_or("no api key: set ONECLAW_API_KEY")?;
    let base = std::env::var("ONECLAW_BASE_URL").unwrap_or_else(|_| DEFAULT_BASE_URL.into());
    let mut c = Client::new(Credentials { base_url: base, kind: if key.starts_with("ocv_") { KeyKind::Agent } else { KeyKind::User }, api_key: key.trim().to_string() });
    c.login()?;
    Ok(c)
}

fn append(path: &str, text: &str) {
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = f.write_all(text.as_bytes());
    }
}

pub fn run(args: &[String]) -> Option<i32> {
    let cmd = args.get(1)?.as_str();
    let rest = &args[2..];
    Some(match cmd {
        "-h" | "--help" | "help" => {
            println!("{HELP}");
            0
        }
        "init" => init(Path::new(".")),
        "check" => {
            let (cfg, from) = match load_config(flag(rest, "--config").as_deref()) {
                Ok(x) => x,
                Err(e) => return Some(fail(&e)),
            };
            let items = match client().and_then(|mut c| rotate::fetch(&mut c, &cfg)) {
                Ok(i) => i,
                Err(e) => return Some(fail(&e)),
            };
            eprintln!("config: {}  ·  rotating anything expiring within {} days", from.display(), cfg.days_ahead);
            let now = chrono::Utc::now();
            for it in &items {
                let left = it.days_left(now).map(|d| if d < 0 { format!("expired {}d ago", -d) } else { format!("{d}d left") }).unwrap_or_else(|| "no expiry".into());
                let mark = if it.due(cfg.days_ahead, now) { "DUE" } else { "   " };
                println!("{mark} {:<14} {:<9} {}", left, it.strategy.label(), it.name());
            }
            0
        }
        "run" => {
            let (cfg, _) = match load_config(flag(rest, "--config").as_deref()) {
                Ok(x) => x,
                Err(e) => return Some(fail(&e)),
            };
            let dry = rest.iter().any(|a| a == "--dry-run") || std::env::var("ROTATION_DRY_RUN").is_ok_and(|v| v == "true" || v == "1");
            let mut c = match client() {
                Ok(c) => c,
                Err(e) => return Some(fail(&e)),
            };
            let only = flag(rest, "--only");
            let run = match rotate::run(&mut c, &cfg, dry, only.as_deref(), &mut |r| println!("{}", rotate::line(r))) {
                Ok(r) => r,
                Err(e) => return Some(fail(&e)),
            };
            println!("{}", rotate::headline(&run));
            let md = rotate::markdown(&run);
            if let Ok(p) = std::env::var("GITHUB_STEP_SUMMARY") {
                append(&p, &md);
            }
            if let Ok(p) = std::env::var("GITHUB_OUTPUT") {
                append(&p, &format!("rotated={}\nfailed={}\nmanual={}\nheadline={}\n", run.rotated(), run.failed(), run.manual(), rotate::headline(&run)));
            }
            if let Some(p) = flag(rest, "--report") {
                let _ = std::fs::write(p, &md);
            }
            if let Some(p) = flag(rest, "--badge")
                && !dry
            {
                let _ = std::fs::write(p, rotate::badge(&run));
            }
            if let Some(url) = cfg.webhook_url().or_else(|| std::env::var("ROTATION_WEBHOOK").ok().filter(|s| !s.is_empty()))
                && !run.results.is_empty()
                && !dry
                && let Err(e) = rotate::notify(&url, &rotate::chat(&run))
            {
                eprintln!("rotation-bot: webhook: {e}");
            }
            #[cfg(feature = "gui")]
            crate::config::log_run(&run);
            i32::from(run.results.iter().any(|r| matches!(r.outcome, Outcome::Failed { .. })))
        }
        _ => return None,
    })
}

fn init(dir: &Path) -> i32 {
    let cfg = dir.join(FILE_NAME);
    let wf = dir.join(".github/workflows/rotate-secrets.yml");
    for (p, body) in [(&cfg, EXAMPLE), (&wf, WORKFLOW)] {
        if p.exists() {
            println!("exists, left alone: {}", p.display());
            continue;
        }
        if let Some(parent) = p.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match std::fs::write(p, body) {
            Ok(_) => println!("wrote {}", p.display()),
            Err(e) => return fail(&format!("{}: {e}", p.display())),
        }
    }
    println!("\nnext: add ONECLAW_API_KEY (and optionally ROTATION_WEBHOOK) to the repo's Actions secrets.");
    0
}
