# Dial Design Notes

## Architecture

```text
Dial.app (Rust, AppKit through objc2, macOS 14+)        crates/dial-app
   │  shells out to `dial … --json` / `--stream-json` (NDJSON)
   │  watches auth files (kqueue) + Keychain mtime (SecItemCopyMatching)
   ▼
dial (Rust)                                             crates/dial, one binary
   ├── vault        ~/.dial/profiles/<provider>/<id> (0700/0600)
   ├── claude       keychain / .credentials.json, ~/.claude.json, OAuth refresh, /api/oauth/usage
   ├── codex        $CODEX_HOME/auth.json, OAuth refresh, wham/usage
   ├── antigravity  slottedTokenStorage (gemini/antigravity[-unified]), secret-tool/file fallback, agy usage --json
   ├── desktop      Electron app control (Claude, Codex, Antigravity), Claude sign-in slices, Codex instance homes
   ├── remote       ssh → `dial remote-agent info|apply`, ~/.ssh/config discovery, remote install
   ├── stream       NDJSON emitter + URL/code extraction + process-group runner with cancellation
   └── core         import, sync-back, identity, CAS refresh, usage cache, keep-alive, 5-day prune, follow
```

### The app

`crates/dial-app` keeps everything that isn't AppKit apart, so it compiles and is tested on Linux too:

- **Core:** the store, the client that runs `dial`, and the token dashboard's filtering and grouping. Everything lives on the main thread; futures wait for processes and timers (`rt.rs`).
- **`ui/`:** each screen is a function from state to a tree of elements (`el.rs`). `layout.rs` places them the way SwiftUI would: a parent proposes a size, the child picks one, the parent places it.
- **`mac/`:** turns the placed elements into views and reuses them by identity between drawings. Controls, menus, the sidebar, toolbars, sheets and the Settings tabs are AppKit's own.

`crates/dial-app/fixtures` photographs every screen on made-up data. The `ui` workflow runs it on a GitHub Mac, so a change can be looked at without having one.

### Files shared with older versions

v1 was written in Go and Swift. v2 reads and writes the same files byte for byte where another program or version may read them: JSON in `~/.dial`, the token index and server caches (Go's `gob` encoding, `tokens/gob.rs`), and the app's `UserDefaults`. Going back to v1.2.3 works. A v2 `dial` also talks to servers that still run v1, and the other way around.

## Auth Health & Single-Refresher Rules

Claude and OpenAI rotate single-use refresh tokens. Dial enforces:

1. **Single source of truth.** `~/.dial/profiles/<provider>/<id>/` stores each account. Live locations hold only a copy of the active account, folded back before every switch.
2. **Global lock + busy checks.** Every refresh holds `~/.dial/.lock`, re-syncs the live store, and skips if an interactive CLI, `dial run`, or side-by-side desktop instance holds the account.
3. **Exact CAS write-back.** Before refreshing, `beforeRefresh` is captured. After saving the new token to the vault, the live store (and idle run dir) is updated whenever its refresh token equals `beforeRefresh` — never relying on `identifyClaude` against a just-replaced token.
4. **Structured auth verdicts (`AuthState`).**
   - `ok`: verified valid.
   - `expired`: OAuth token endpoint returned a terminal rejection (`invalid_grant`, `refresh_token_expired`, `refresh_token_reused`, etc.) for the current `token_fp`.
   - `logged_out`: credentials missing.
   - `error`: transient failure (HTTP 429, 5xx, offline, timeout, busy session). Uses non-resetting exponential backoff (2m → 5m → 15m → 30m) and **never** blocks switching or sets `expired_since`.
5. **Token-fingerprint invalidation.** Cached reports record `token_fp` (first 12 bytes of SHA-256 of the refresh token). Fresh logins, seeds, and sync-backs immediately clear stale errors and `expired_since`.
6. **Proactive keep-alive & 5-day auto-prune.**
   - Claude idle tokens refresh when `refreshTokenExpiresAt` is within 4 days (and last refresh ≥ 12h ago).
   - Codex idle tokens refresh when `last_refresh` is older than 3 days.
   - Antigravity inactive usage calls run `agy usage --json` in a private `0700` temp `HOME` (`AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1`) and fold refreshed `access_token` + `expiry` back via CAS.
   - Profiles confirmed `expired` / `logged_out` record `expired_since`. After `prune_expired_days` (default `5`), `keepalive` and `prune` remove them (skipping active CLI accounts and running desktop windows) and log the event.

## Claude Identity

Because Claude Desktop's embedded Claude Code can rewrite `~/.claude.json`, identity is derived from the credential itself:

1. Exact refresh/access token match against vault profiles.
2. Historical refresh-token fingerprint match (`profile.prev_refresh_fps`, last 5 hashes).
3. Persistent fingerprint cache (`~/.dial/identity.json`, 30-day retention — survives 8-hour access token expiry).
4. `GET /api/oauth/profile` only when `allowNetwork=true` and access token is still valid.

## Antigravity Storage (`slottedTokenStorage`)

Matches `agy` 1.5.30+ and Antigravity 2.6+:

- **macOS Keychain / Linux Secret Service:** service `"gemini"`, account `"antigravity-unified"` when `~/.gemini/antigravity-unified-session` exists, else `"antigravity"`. macOS payloads use `go-keyring-base64:<base64(json)>`.
- **File fallback (headless Linux, WSL, `AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1`, `DIAL_AGY_STORE=file`):** `~/.gemini/antigravity-cli/antigravity-oauth-token` (legacy) or `-unified` + `-unified-session` flag.
- **Writes:** in-place (`-U`), toggled flag file, verified via read-back, plus optional sync to already-existing `~/.gemini/jetski-standalone-oauth-token(-unified)`.
- **Reload:** by default (`auto_reload_antigravity: false`), switching updates the credential and flags `pending_reload` if `Antigravity.app` is running, showing a one-click **Reload** button that recycles `agy acp`, restarts `Antigravity.app`, and re-verifies the Keychain entry afterwards.

## Token Accounting (v1.2)

`crates/dial/src/tokens` turns the apps' own logs into one deduplicated record per model call.

- **Parsers.** Claude Code JSONL (`message.usage`, keyed by message and request id so a reply logged in several lines or files counts once; subagent files inherit their parent session); Codex rollouts (`token_usage_record` events when present, otherwise the deltas of cumulative `token_count` totals, with resets as new baselines; `.zst` files via `zstd`); Antigravity's per-conversation SQLite (protobuf steps, usage in field 9); Gemini CLI chat JSON.
- **Index.** `~/.dial/tokens/index.gob` holds every parsed file with its size, mtime and records. A refresh re-reads only changed files, and records from files the apps have deleted stay, which is how history survives log rotation. A full rebuild (`dial tokens sync --full`) re-parses everything.
- **Attribution.** An account comes from the log when it names one (Claude Desktop's bridge-session lines, Codex's `creator_account_id` session metadata); otherwise from `timeline.jsonl`, which dial appends on every switch; otherwise it is *unattributed*, which the user can assign.
- **Servers.** `dial remote-agent tokens` on the server returns only files changed since the client's last pull; the client keeps one cache per server (`~/.dial/tokens/remotes/<name>.gob`), and records with the same dedupe key as a local one count once.
- **Pricing.** `price_table.rs` lists public prices per million tokens for input, 5-minute and 1-hour cache writes, cache reads and output, including long-context tiers, fast mode and dated price changes. Models without a public price count in tokens but not in cost.
- **Official data.** Admin API usage and cost reports are fetched in 31-day windows back to the organization's first day, then incrementally. Keys live in the Keychain (`dial-tokens-<provider>-admin`), are checked before being stored, and reach dial only through stdin.
- **Tracking.** The app schedules `dial tokens sync --background` with `NSBackgroundActivityScheduler` (about every 30 minutes, background QoS, so macOS defers it on low battery, thermal pressure or heavy use) and catches up a minute after launch when the last check is older. It skips a run when a sync happened in the last 10 minutes. `--background` parses with two threads and calls provider APIs at most hourly. `dial keepalive` (the app's 3-hourly timer, the servers' cron) also refreshes the local index. The dashboard's 20-second live refresh runs only while its window is visible (`NSWindow.occlusionState`), refreshes with `Lazy`, which writes the index at most every 5 minutes because the next pass re-reads only appended lines, and the app frees the decoded dashboard 3 minutes after the page closes. A failed exchange-rate download backs off for an hour.
- **Dashboard.** `dial tokens --json` returns dimension tables plus compact fact rows (day × provider × app × machine × account × model × project) and hour rows, so the app filters and groups locally without calling dial again.

