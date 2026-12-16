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
  - **Zero Terminal required for setup:** adding accounts, renewing expired logins, Claude Desktop sign-in, seeding VPS accounts, and installing Dial on a VPS all run inside native SwiftUI sheets with clickable browser links, copyable device codes, live progress, and clean cancellation. (Terminal only opens when you explicitly launch an isolated CLI session, using your preferred terminal: Terminal, iTerm2, Ghostty, Warp, Kitty, or WezTerm.)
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

To build from source (Go 1.25+ and Swift 5.10+):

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
dial usage | watch | waybar | keepalive | follow | doctor | config | completion
```

Most commands accept `--json`. Long-running commands (`add`, `login`, `desktop add/login`, `remote seed`, `remote install`) accept `--stream-json` for NDJSON progress events.

## Architecture & Security

- **Tiny footprint:** dependency-free Go static CLI + native SwiftUI/AppKit macOS app. No Electron, no resident background daemon, no telemetry. The popover and manager window release their SwiftUI view trees when closed.
- **Single source of truth:** all vault, token-refresh, switching, and remote logic lives in `dial` under `~/.dial` (dirs `0700`, files `0600`, serialized via `flock`).
- **Keychain safety:** reads and writes macOS Keychain via `/usr/bin/security` (stdin `-i`, in-place `-U`, byte-for-byte read-back verification) so Claude Code and `agy` keep their ACLs without extra prompts.

See [docs/DESIGN.md](docs/DESIGN.md) for deep technical details.

## License

MIT
