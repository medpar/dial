import sys; sys.path.insert(0, ".")
from harness import *
now = NOW
A = claude_oauth("at-A", "rt-A", weird={"z": 1.0, "a": "<&>"}); AA = claude_account("acc-A", "org-A", "mario@example.com", "Mario", "Acme & Co")
B = claude_oauth("at-B", "rt-B", tier="default_claude_max_5x"); BA = claude_account("acc-B", "org-B", "work@corp.io", "W", "Corp")

def setup(h):
    h.claude_live(A, AA)
    h.codex_live(codex_auth("u1", "a1", "one@x.y", "cr1", name="One"))
    h.agy_live(agy_cred("G@Gmail.com", "g1", "gr1", name="Gee"))
    h.script("bin/claude", 'if [ "$1" = --version ]; then echo "2.1.400 (Claude Code)"; exit; fi; echo "claude args: $*"; env | grep -E "^(CLAUDE|CODEX)" | sort; echo hello >&2; exit 7')
    h.script("bin/codex", 'if [ "$1" = --version ]; then echo "codex-cli 0.200.0"; exit; fi; echo "codex args: $*"; env | grep -E "^(CLAUDE|CODEX)" | sort; cat')
    h.write(".claude/settings.json", {"model": "x"}); h.write(".claude/CLAUDE.md", "hi"); h.write(".claude/projects/p/a.jsonl", "{}\n")
    h.write(".codex/config.toml", 'model = "gpt"\n'); h.write(".codex/AGENTS.md", "x"); h.write(".codex/sessions/2026/a.jsonl", "{}\n")
    h.write(".codex/accounts/registry.json", {"accounts": [{"record_key": "k1", "alias": "Alias One", "email": "e"}]})
    h.write(".codex/accounts/k1.auth.json", codex_auth("u2", "a2", "two@x.y", "cr2", name="Two"))
    h.write(".codex/accounts/plain.json", codex_auth("u3", "a3", "three@x.y", "cr3", plan="pro"))
    h.write(".codex/accounts/" + "Q" * 44 + ".auth.json", codex_auth("u4", "a4", "four@x.y", "cr4"))
    h.write(".codex/accounts/broken.json", "{nope"); h.write(".codex/accounts/key.json", {"OPENAI_API_KEY": "sk-1"})

def profile_handler():
    who = {"at-A": ("acc-A", "org-A", "mario@example.com", "Acme & Co"), "at-B": ("acc-B", "org-B", "work@corp.io", "Corp")}
    def f(method, url, h, body):
        if url.endswith("/api/oauth/profile"):
            t = h.get("authorization", "").removeprefix("Bearer ")
            if t in who:
                a, o, e, n = who[t]
                return 200, {}, {"account": {"uuid": a, "email": e, "full_name": "Full", "display_name": "Disp", "created_at": "2025-01-01T00:00:00Z"}, "organization": {"uuid": o, "name": n, "organization_type": "claude_max", "rate_limit_tier": "default_claude_max_20x"}}
            return 401, {}, {"error": {"type": "authentication_error", "message": "bad"}}
        return 404, {}, "nope"
    return f

def login_b(h): h.claude_live(B, BA)
bad = 0
bad += scenario("basics", setup, [
    ["status"], ["status", "--json"], ["ls"], ["ls", "--json"], ["import", "--json"], ["import"], ["ls"], ["ls", "--json"], ["status"], ["status", "--json"],
    login_b, ["status", "--json"], ["follow", "--json"], ["import", "live"], ["status"], ["ls"],
    ["use", "mario@example.com", "--json"], ["use", "claude:2"], ["claude", "1"], ["cc", "work"], ["use", "nope"], ["use"], ["use", "codex:three", "--cli"], ["codex", "alias-one", "--json"],
    ["cx", "2", "--no-remote"], ["next", "codex"], ["next", "claude", "--json"], ["next"], ["next", "zzz"], ["next", "agy"],
    ["rename", "claude:1", "My <Label> & Co"], ["rename", "claude:2", "Work Two", "--id", "--json"], ["rename", "x"], ["ls"],
    ["edit", "claude:1", "--note", " hello & <x> ", "--pin", "--color", "red"], ["edit", "claude:1", "--json", "--label=New"], ["edit", "claude:1", "--unpin", "--json"], ["edit"],
    ["cooldown", "codex:1", "1h", "--json"], ["cooldown", "codex:2", "reset"], ["cooldown", "codex:3", "1h30m"], ["status"], ["next", "codex"], ["cooldown", "codex:1", "clear"], ["cooldown", "codex:1", "xx"], ["cooldown", "codex:1", "-1h"],
    ["reorder", "codex", "three-x-y, alias-one"], ["reorder", "codex", "alias-one,plain", "--json"], ["ls"], ["reorder", "z", "a"],
    ["env", "codex:1"], ["env", "claude:1"], ["env", "agy:1"],
    (["run", "claude:1", "a", "--", "--resume", "b c"], {}), (["run", "codex:1", "--", "exec"], {"stdin": "piped\n"}), ["run", "agy:1"], ["run"],
    ["doctor"], ["doctor", "--json"],
    ["config"], ["config", "usage_ttl_seconds"], ["config", "keepalive_hours", "7"], ["config", "switch_desktop", "false", "--json"], ["config", "nope"], ["config", "nope", "1"], ["config", "preferred_terminal", "iTerm"], ["config", "remotes", '[{"name":"v","ssh":"u@h","auto":true}]'], ["config", "remotes"], ["config", "remotes", "null", "--json"], ["config", "claude_click_action", "cli_only"],
    (["rm", "codex:1"], {"stdin": "n\n"}), (["rm", "codex:1"], {"stdin": "yes\n"}), ["rm", "codex:1", "--json"], ["rm", "claude:1", "-y"], ["rm", "zz"], ["ls"],
    ["prune"], ["prune", "--days", "3", "--json", "--dry-run"], ["prune", "--days", "x"], ["prune", "--all", "--json"],
    ["desktop"], ["desktop", "--json"], ["desktop", "accounts"], ["desktop", "add", "codex"], ["desktop", "add"], ["desktop", "add", "--stream-json"], ["desktop", "where", "claude:1"], ["desktop", "where", "claude:1", "--json"], ["desktop", "show", "claude:1", "--json"], ["desktop", "show", "claude:1"], ["desktop", "close", "claude:1", "--json"], ["desktop", "zz"], ["desktop", "use", "claude:1", "--json"], ["open", "claude:1"], ["open", "claude:1", "--json"], ["open", "codex:1"], ["show", "agy:1"], ["focus", "claude:1", "--json"],
    ["reload"], ["reload", "codex", "--json"], ["reload", "claude"], ["reload", "zz"], ["reload", "agy", "--cli", "--json"],
    ["version"], ["help"], ["bogus"], ["completion"], ["completion", "bash"], ["completion", "fish"], ["add"], ["add", "zz"], ["add", "--stream-json"], ["add", "zz", "--stream-json"], ["login", "--stream-json"], ["login", "zz", "--stream-json"], ["status", "--provider", "codex"], ["status", "--provider", "codex", "--json"], ["remote-agent"], ["remote-agent", "zz"],
], profile_handler)
