# Dial v1.0 Design Notes

## Architecture

```text
Dial.app (Swift 5.10+, SwiftUI + AppKit, macOS 14+)     ~25–30 MB idle
   │  shells out to `dial … --json` / `--stream-json` (NDJSON)
   │  watches auth files (kqueue) + Keychain mtime (SecItemCopyMatching)
   ▼
dial (Go 1.25+, stdlib only)                            single static binary
   ├── vault        ~/.dial/profiles/<provider>/<id> (0700/0600)
   ├── claude       keychain / .credentials.json, ~/.claude.json, OAuth refresh, /api/oauth/usage
   ├── codex        $CODEX_HOME/auth.json, OAuth refresh, wham/usage
   ├── antigravity  slottedTokenStorage (gemini/antigravity[-unified]), secret-tool/file fallback, agy usage --json
   ├── desktop      Electron app control (Claude, Codex, Antigravity), Claude sign-in slices, Codex instance homes
   ├── remote       ssh → `dial remote-agent info|apply`, ~/.ssh/config discovery, remote install
   ├── stream       NDJSON emitter + URL/code extraction + process-group runner with cancellation
   └── core         import, sync-back, identity, CAS refresh, usage cache, keep-alive, 5-day prune, follow
```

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
