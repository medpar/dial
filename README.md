<p align="center">
  <img src="docs/assets/icon.png" width="128" alt="Dial icon">
</p>

<h1 align="center">dial</h1>

<p align="center">
  Fast, native account switcher for <b>Claude</b>, <b>Codex</b>, and <b>Google Antigravity</b>.<br>
  Switch CLIs, desktop apps, and remote VPS hosts in one click — with live usage limits and automatic token keep-alive.
</p>

<p align="center">
  <img src="docs/assets/menubar.png" width="424" alt="Dial menu bar popover">
</p>

## What's new in v2.0

- **Rewritten in Rust,** the `dial` command and the Mac app. Both look and work as before, and read the same accounts, settings and token history, so there is nothing to migrate.
- **Smaller downloads:** the command is about half the size.
- **Intel Macs** run the app natively: `Dial.app` is now a universal binary.
- **Sign-in progress shows again:** adding or renewing an account opens its sheet with the link, the code and a Cancel button. In v1.2.3 that sheet never appeared.

## What's new in v1.2

- **Tokens & Cost dashboard** in the Dial window: every token you have spent with Claude, Codex, Antigravity and Gemini CLI, back to the oldest log on disk. It shows a live counter (last hour, last 5 hours, today), totals with deltas, a stacked chart over time, breakdowns by provider, model, account, app, machine and project, the input/cache/output mix with what caching saved, a one-year calendar, an hour-of-week heatmap, top sessions and insights.
- **Cost two ways:** API-equivalent cost at each provider's list prices, and what your subscriptions cost, prorated by day, so you can see how much each plan returns. Plans are detected from your accounts. You can edit them, set start and end dates, or mark an account as having no plan. Costs show in USD or EUR (ECB daily rate).
- **Servers included:** `dial tokens sync` pulls usage from your VPS hosts over SSH, incrementally, and removes duplicates.
- **Official sources:** connect an Anthropic or OpenAI Admin API key (stored in the Keychain) to add your organization's API usage and billed cost, or import the Claude Team spend CSV.
- **History kept:** Dial keeps what it has read in `~/.dial/tokens`, so usage stays even after the apps delete old transcripts.
- **Tracks in the background** (v1.2.2): while Dial runs it reads new logs, servers and connected APIs about every 30 minutes, as a low-priority macOS background activity. The live view refreshes only while the window is on screen. Turn it off in Tokens & Cost › Data.
- Nothing is added to the menu bar or the popover.

## What's new in v1.1

- **Rebuilt Dial window:** a native sidebar with every account grouped by provider, servers and activity. Each page shows one thing: an account's usage and app window, a server's accounts, or setup problems. Labels, pins, pauses and the rest live in each account's More menu.
- **Native Settings window** (`⌘,`) with General, Switching and Maintenance panes.
- **Calmer menu bar popover:** same layout, less on screen. No search bar until you press `⌘F`, no repeated badges, and cards show the two main limits only.
- Removing an account now always asks first.

## What's new in v1.0

Dial v1.0 is a ground-up rebuild focused on **reliability, zero-terminal UX, and multi-account scale**:

- **Native macOS UI (Menu Bar + Manager Window):**
  - Spacious **424 pt menu bar popover** (`⌥⌘D`) with native provider tabs (`Claude`, `Codex`, `Antigravity`), comfortable card and **compact list** modes for large account lists, instant search (`⌘F`), full keyboard navigation (`↑`/`↓`/`↩`/`⌘↩`/`⌘1–3`/`⌘R`), and unmistakable **Active CLI**, **Desktop window**, and **Health** indicators.
  - Full native **Management Window** (`NavigationSplitView`, `⌘,`) for Accounts (search, filter, sort, pin, color tags, notes, manual cooldowns, inspector), **Desktop Windows**, **Remotes (VPS)** (per-host account matrix, auto-discovered `~/.ssh/config` hosts, one-click remote install/update), **Health & Activity**, and **Settings**.
  - **Zero Terminal required for setup:** adding accounts, renewing expired logins, Claude Desktop sign-in, seeding VPS accounts, and installing Dial on a VPS all run inside native sheets with clickable browser links, copyable device codes, live progress, and clean cancellation. (Terminal only opens when you explicitly launch an isolated CLI session, using your preferred terminal: Terminal, iTerm2, Ghostty, Warp, Kitty, or WezTerm.)
- **Google Antigravity support (`agy` CLI + Antigravity App / IDE):**
  - Full support for Antigravity's unified and legacy session slots (`gemini / antigravity-unified` + `~/.gemini/antigravity-unified-session`, and `gemini / antigravity`), plus Linux Secret Service and headless file fallback.
  - Live quota (5-hour and weekly for Gemini and Claude/GPT model groups) via the official unmodified `agy usage --json` CLI — no custom Google HTTP endpoints.
  - Safe in-place Keychain updates (`-U`) with byte-for-byte read-back verification, plus one-click (or automatic) client reload for `Antigravity.app` and `agy acp` so switching never interrupts an active conversation unexpectedly.
- **Reliable auth & zero false "login expired":**
  - Fixed live Claude Keychain write-back after token refresh using strict compare-and-swap on the previous refresh token (so refreshing a live account can no longer leave Claude Code with a revoked token).
  - Structured auth states: only authoritative terminal rejections from the OAuth token endpoint (`invalid_grant`, `refresh_token_expired`, `refresh_token_reused`, etc.) mark an account **Expired**. Rate limits (429), 5xx, offline errors, and busy-CLI skips never mark an account expired or block switching.
  - Fixed the exponential backoff timer (no longer resets on skipped polls).
  - Seeding a VPS, renewing a login, or syncing back a fresher token immediately clears any stale expired verdict (tracked by token fingerprint).
  - **Proactive keep-alive** runs on launch, on wake from sleep, and every 3 hours (via app timer on macOS and cron on Linux) — refreshing Claude tokens before their ~5-day refresh window and Codex tokens every 3 days, never colliding with running CLI or side-by-side desktop sessions.
  - **Auto-remove expired accounts after 5 days:** accounts confirmed expired/logged-out get a visible countdown and are automatically pruned after 5 days (configurable in Settings or `dial config prune_expired_days <n>`, `0` to disable). Active accounts and running desktop windows are never pruned.
- **Reliable active indicator:**
  - Always reads live credential stores (never stale `state.json`), backed by a 30-day fingerprint cache and historical refresh-token hashes so an expired 8-hour access token never makes your active account disappear.
  - Watches auth files via `kqueue` **and** polls lightweight macOS Keychain modification timestamps (`SecItemCopyMatching`, zero prompts, <1 ms) every 5 seconds so external `/login`, `codex login`, and `agy login` changes appear automatically.
  - Monotonic generation guard in the macOS store prevents stale background refreshes from overwriting a newer switch.
- **Removed per-account Dock launcher icons:**
  - The fragile per-account `~/Applications/Dial/*.app` Dock icons from v0.3.x have been removed. Installing v1.0 automatically removes any legacy Dock launchers and restores the original Claude and ChatGPT/Codex Dock icons. Use Dial's menu bar (`⌥⌘D`) or Desktop Windows panel to focus/open any account's exact window PID reliably.

## Install

```bash
curl -fsSL https://raw.githubusercontent.com/medpar/dial/main/scripts/install.sh | bash
```

- **macOS (14+):** installs `Dial.app` into `/Applications`, cleans up any legacy v0.3.x Dock launchers, and symlinks `dial` into `~/.local/bin`.
- **Linux:** installs `dial` into `~/.local/bin` and sets up a 3-hourly `dial keepalive` cron entry.

To build from source (Rust 1.85+ and Xcode's command line tools):

```bash
git clone https://github.com/medpar/dial && cd dial
./scripts/build-macos.sh
DIAL_FROM=$PWD/dist ./scripts/install.sh
```

The macOS app is ad-hoc signed. If Gatekeeper blocks it, run `xattr -dr com.apple.quarantine /Applications/Dial.app`.

## Quick Start

1. Open **Dial** from the menu bar (or press **⌥⌘D**).
2. Click **Import Current** to pull in your active Claude, Codex, and Antigravity logins, or **Add Account** to sign in additional accounts right in your browser.
3. Click any account to switch, press **⌘↩** (**Use Best**) to jump to the account with the most headroom, or click **Manage** to organize accounts, app windows, and servers. Settings are under `⌘,`.

## Side-by-Side Windows & CLI Sessions

- **Desktop windows:** Open separate **Claude Desktop** and **Codex / ChatGPT** windows concurrently from **Open Window** (or `dial open <account>`). Each window gets its own isolated user-data directory while sharing non-account settings, skills, and MCP config. Focusing targets the exact `NSRunningApplication` PID.
- **CLI sessions:** `dial run <account>` starts an isolated `claude` or `codex` session (with private credentials and symlinked settings/history) without touching the global active account. Or run `eval "$(dial env <account>)"` in any shell.

## Remote VPS Sync

Add a VPS from **Manage → + → Server…** (offers aliases from `~/.ssh/config`) or via CLI:

```bash
dial remote add vps user@host
dial remote install vps            # installs Linux binary over SSH + 3h keepalive cron
dial remote seed vps --all         # mints separate logins for the VPS (browser sign-in)
dial remote status vps
```

Each VPS keeps its own independent OAuth token family per account (via **Set Up / Seed**), so refreshing on your Mac never logs out your VPS. After seeding, switching sends only the account key — no secrets cross the wire.

## Tokens & Cost

Open the Dial window and choose **Tokens & Cost** in the sidebar. Dial reads the logs each app already keeps:

| Source | Where |
|---|---|
| Claude Code and Claude Desktop | `~/.claude/projects` (and `CLAUDE_CONFIG_DIR`) |
| Codex CLI and Codex app | `~/.codex/sessions` and `archived_sessions` (`.jsonl` and `.jsonl.zst`) |
| Antigravity | `~/.gemini/antigravity*/conversations` (needs `sqlite3`) |
| Gemini CLI | `~/.gemini/tmp/*/chats` |
| Servers | the same logs on each `dial remote`, read over SSH |
| Anthropic / OpenAI organizations | Admin API usage and cost reports, with an Admin key |
| Claude Team seats | the spend CSV exported from claude.ai › Analytics |

Dial keeps the history current on its own: about every 30 minutes it reads new logs, pulls servers and calls connected APIs (at most hourly), at background priority, at a moment macOS picks. On servers, the 3-hourly `dial keepalive` cron also indexes new logs, so nothing is lost while the Mac is off.

Usage is attributed to the account that made it: from the logs where they say, otherwise from Dial's own switch history. Usage Dial can't place shows as *Unattributed*, and you can count it towards an account (`dial tokens assign`). Personal Claude, ChatGPT and Gemini plans have no usage-history API, so local logs are the only record of that usage.

```text
dial tokens                         summary
dial tokens sync [--full]           read new logs, servers and connected APIs
dial tokens sync --background       the app's periodic sync: 2 threads, APIs at most hourly
dial tokens daily | models | accounts | apps | projects | machines | sessions
dial tokens export                  CSV of every day × provider × app × machine × account × model × project
dial tokens plan <account> --name "Claude Max 5x" --price 100 [--since 2026-01-01]
dial tokens connect anthropic|openai   (Admin key on stdin)
dial tokens import-csv <spend-report.csv>
```

## CLI Reference

```text
dial                                status of every account (cached usage)
dial status [--refresh|--force]     refresh stale (or all) usage
dial use <account>                  switch CLI + desktop app (+ auto remotes)
dial claude|codex|agy <account>     shorthand for use
dial next|best claude|codex|agy     cycle, or switch to most headroom
dial reload antigravity [--cli]     restart Antigravity.app & recycle agy acp

dial add claude|codex|agy [--label] [--email] [--sso] [--device]
dial login <account>                renew a login in the browser
dial import [live|codex-auth|cps|all]
dial ls | rename | edit | cooldown | reorder | rm
dial prune [--days 5] [--dry-run] [--all]

dial run <account> [-- args]        dial env <account>
dial open <account>                 dial show <account>
dial desktop [status|add|login|use|where|show|close]

dial remote add|rm|ls|discover|status|install|seed|use|rm-account|sync
dial tokens [sync|daily|models|accounts|sessions|export|plan|label|assign|connect|import-csv]
dial usage | watch | waybar | keepalive | follow | doctor | config | completion
```

Most commands accept `--json`. Long-running commands (`add`, `login`, `desktop add/login`, `remote seed`, `remote install`) accept `--stream-json` for NDJSON progress events.

## Architecture & Security

- **Tiny footprint:** a single Rust binary for the command (static on Linux) + a native AppKit macOS app, also in Rust. No Electron or web views, no resident background daemon, no telemetry. The token dashboard only reaches the network for your own servers (SSH), the provider APIs you connect, and the ECB's public exchange-rate feed when costs are shown in euros. The popover and manager window release their views when closed.
- **Single source of truth:** all vault, token-refresh, switching, and remote logic lives in `dial` under `~/.dial` (dirs `0700`, files `0600`, serialized via `flock`).
- **Keychain safety:** reads and writes macOS Keychain via `/usr/bin/security` (stdin `-i`, in-place `-U`, byte-for-byte read-back verification) so Claude Code and `agy` keep their ACLs without extra prompts.

See [docs/DESIGN.md](docs/DESIGN.md) for deep technical details.

## License

MIT
