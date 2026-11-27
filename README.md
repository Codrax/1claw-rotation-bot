# 1claw-rotation-bot

Secrets that never get rotated are the ones that leak. Rotation Bot finds [1Claw](https://1claw.co) secrets that are about to expire, rotates them, tells your team, and opens an issue for the ones a human has to do. It runs every day as a **GitHub Action** and also has a **desktop dashboard**.

![Upcoming](docs/screenshots/upcoming.png)

## What it does

- **Finds what's expiring.** Every secret's `expires_at`, across your vaults, on an expiry runway: expired, due in the next *N* days, later.
- **Rotates it your way.** Rules in `.1claw-rotation.toml`, first match wins:
  - **`generate`:** a random value made locally with the OS RNG (length and charset you choose), written as a new version.
  - **`server`:** 1Claw generates the value itself (`secret-rotate`).
  - **`command`:** your script prints the new value. Use this for things like a DB password that has to change on the database first. If the script mentions `$ROTATION_OLD_VALUE`, it gets the old value.
  - **`manual`:** can't be automated (say, a key in the Stripe dashboard), so it's reported as "needs a human".

  Each new version gets a fresh expiry (`extend_days`) and `rotated_by` / `rotated_at` metadata. The old versions stay in 1Claw's history.
- **`after` hooks:** restart or redeploy whatever uses the secret (`kubectl rollout restart ...`). Pairs well with [Clawrun](https://github.com/Codrax/1claw-runtime-manager-llm), which restarts processes by itself when a secret rotates.
- **Tells people:**
  - a Slack or Discord message ("🔄 rotated 3 secrets, 1 need a human")
  - a GitHub step summary
  - an issue for anything that failed or needs a human
  - a README badge
- **Dry run** shows exactly what would happen without touching anything.

| | |
|---|---|
| ![Rules](docs/screenshots/rules.png) | ![Runs](docs/screenshots/runs.png) |
| Rules editor, with how many secrets each rule matches | Run history |
| ![Action](docs/screenshots/action.png) | ![Confirm](docs/screenshots/confirm.png) |
| Copy-paste GitHub Action setup | Rotate now |

*(screenshots use a fake local 1Claw server)*

## GitHub Action

`.github/workflows/rotate-secrets.yml`:

```yaml
name: rotate secrets
on:
  schedule:
    - cron: "17 6 * * *"
  workflow_dispatch:

permissions:
  contents: write   # commit the badge
  issues: write     # open "needs a human" issues

jobs:
  rotate:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: Codrax/1claw-rotation-bot@main
        with:
          api-key: ${{ secrets.ONECLAW_API_KEY }}
          webhook: ${{ secrets.ROTATION_WEBHOOK }}   # optional, slack or discord
```

Inputs: `api-key`, `config` (default `.1claw-rotation.toml`), `dry-run`, `webhook`, `open-issue` (default `true`), `badge` (default `.github/rotation-badge.json`, empty to skip), `base-url`. Outputs: `rotated`, `failed`, `manual`. The job fails if any rotation fails.

The action builds the CLI without the GUI (`--no-default-features`), so the runner doesn't need any graphics libraries.

Badge for your README:

```md
![secrets](https://img.shields.io/endpoint?url=https://raw.githubusercontent.com/OWNER/REPO/main/.github/rotation-badge.json)
```

## Config

```toml
days_ahead = 7            # rotate anything expiring within a week
extend_days = 90          # new expiry after rotating
vaults = []               # e.g. ["production"], empty = all
unmatched = "manual"      # expiring secrets no rule matches
webhook = "$ROTATION_WEBHOOK"

[[rule]]
match = "production:stripe/*"     # optional "vault:" prefix, * ** ? globs
strategy = "manual"

[[rule]]
match = "*:db/password"
strategy = "command"
command = "./scripts/rotate-db-password.sh"
after = "kubectl rollout restart deploy/api"

[[rule]]
match = "**/webhook_secret"
strategy = "server"
length = 48
charset = "hex"

[[rule]]
match = "**"
strategy = "generate"
length = 40
charset = "alphanumeric"      # hex, base64, alphanumeric, ascii
```

`rotation-bot init` writes this file and the workflow into the current repo.

## CLI

```sh
rotation-bot check                     # every secret, days left, what would happen
rotation-bot run --dry-run
rotation-bot run                       # rotate everything due
rotation-bot run --only production/db/password
```

```
✅ production/db/password  v5 → v6  (command)
✋ production/stripe/secret_key  needs a human
✅ production/github/webhook_secret  v3 → v5  (server)
✅ staging/db/password  v9 → v10  (command)
🔄 rotated 3 secrets, 1 need a human
```

Values are only held in memory while a secret is rotated. They're never logged or written to disk.

## 1Claw endpoints it uses

| What | Endpoint |
|---|---|
| sign in | `POST /v1/auth/api-key-token` (or `agent-token` for `ocv_` keys) |
| find expiring secrets | `GET /v1/vaults`, `GET /v1/vaults/{id}/secrets` (metadata: `expires_at`, `version`, `type`) |
| write a new version | `PUT /v1/vaults/{id}/secrets/{path}` with `value`, `type`, `metadata`, `expires_at` |
| server-side rotation | `POST /v1/vaults/{id}/secret-rotate/{path}` with `length`, `charset` |
| old value (only for scripts that ask for it) | `GET /v1/vaults/{id}/secrets/{path}` |

## Building

```sh
cargo build --release                        # CLI + dashboard
cargo build --release --no-default-features  # CLI only
```

The dashboard needs `libxkbcommon-dev libgl1-mesa-dev libwayland-dev` on Linux.

```
src/
  rules.rs   config, glob matching, planner, generator (unit tested)
  rotate.rs  strategies, hooks, summaries, badge, webhooks (tested)
  cli.rs     check / run / init, GitHub outputs
  app.rs ui.rs  the dashboard (feature "gui")
action.yml   the GitHub Action
```

MIT licensed.
