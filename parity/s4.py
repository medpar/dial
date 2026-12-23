import sys; sys.path.insert(0, ".")
from harness import *
import s2
b = s2.claude
def ps(text): return lambda h: h.write(".fake-ps", text)
def setup(h):
    s2.setup(h)
    h.write(".dial/config.json", {"refresh_inactive": True, "unknown_key": {"b": 1, "a": 2}, "usage_ttl_seconds": 180, "switch_desktop": True, "prune_expired_days": 5, "keepalive_hours": 3, "auto_import_external": True})
seq = [["import"],
    b("at-C", "rt-C", "C", exp=-50, rexp=86400), ["import", "live"], b("at-F", "rt-F", "F", rexp=86400), ["import", "live"], b("at-G", "rt-net", "G", exp=-50, rexp=86400), ["import", "live"], b("at-H", "rt-H", "H", exp=-50, rexp=-10), ["import", "live"], b("at-B", "rt-B", "B", rexp=86400), ["import", "live"],
    ["keepalive"], s2.age, ["keepalive", "--json"], ["keepalive"], ["status"], ["status", "--json"], ["config"], ["config", "keepalive_hours", "4"], s2.expire_since, ["keepalive", "--json"], ["ls"]]
bad = scenario("keepalive", setup, seq, s2.handler)
# The live login itself is due for renewal, with and without a CLI running.
live = [["import"], b("at-C", "rt-C", "C", exp=-50, rexp=86400), ["import", "live"], s2.age, ["usage", "claude:c"], ["keepalive", "--json"], ["status", "--json"], b("at-C2", "rt-C2", "C"), ["status", "--refresh"]]
scenario("live", s2.setup, live, s2.handler)
busy = ps("  101 /usr/local/bin/claude --resume\n  102 node /x/codex\n  103 /usr/bin/codex exec\n  104 agy\n  105 /Applications/Claude.app/Contents/MacOS/Claude\n  106 claude\n")
scenario("busy", s2.setup, [["import"], b("at-C", "rt-C", "C", exp=-50, rexp=86400), ["import", "live"], s2.age, busy, ["status"], ["status", "--json"], ["usage", "claude:c", "--json"], ["keepalive", "--json"], ["use", "claude:a", "--json"], ["use", "codex:2", "--json"], ["use", "agy:1", "--json"], ["doctor", "--json"]], s2.handler)
# Logins changing behind dial's back: rotation, replaced account, sign-out, env.
def rotate(h):
    p = h.p(".codex/auth.json"); a = json.load(open(p)); a["tokens"]["refresh_token"] = "rotated"; a["last_refresh"] = iso(NOW - 5); json.dump(a, open(p, "w"))
    p = h.p(".claude/.credentials.json"); a = json.load(open(p)); a["claudeAiOauth"].update(refreshToken="rotated-c", expiresAt=int(known(NOW + 9000) * 1000)); json.dump(a, open(p, "w"))
def signout(h):
    for f in (".claude/.credentials.json", ".codex/auth.json", ".gemini/antigravity-cli/antigravity-oauth-token-unified"): os.remove(h.p(f))
def torn(h): h.write(".claude/.credentials.json", '{"claudeAiOauth": {"acc'); h.write(".codex/auth.json", "[]"); h.write(".claude.json", "nope")
def noident(h):
    h.claude_live(claude_oauth("at-B", "rt-B"), claude_account("acc-A", "org-A", "a@e.com")); 
scenario("external", s2.setup, [["import"], rotate, ["follow"], ["status", "--json"], ["ls", "--json"], b("at-B", "rt-B", "B"), ["follow", "--json"], ["status"], noident, ["status", "--json"], ["follow"], ["status", "--refresh", "--json"], signout, ["status", "--json"], ["follow", "--json"], ["import", "live"], ["use", "claude:a"], ["use", "codex:one"], ["use", "agy:one"], torn, ["status", "--json"], ["import", "--json"], ["use", "claude:a", "--json"], ["use", "codex:one", "--json"], ["doctor", "--json"],
    (["status", "--json"], {"env": {"CLAUDE_CODE_OAUTH_TOKEN": "x", "OPENAI_API_KEY": "y", "GEMINI_API_KEY": "z"}}), (["status"], {"env": {"ANTHROPIC_API_KEY": "x", "GOOGLE_API_KEY": "z", "CODEX_API_KEY": "k"}}), (["use", "claude:a"], {"env": {"ANTHROPIC_API_KEY": "x"}}), (["status", "--json"], {"env": {"CLAUDE_CONFIG_DIR": HOME + "/alt", "CODEX_HOME": HOME + "/altx"}}), (["use", "claude:a", "--json"], {"env": {"CLAUDE_CONFIG_DIR": HOME + "/alt", "CODEX_HOME": HOME + "/altx"}}), (["import"], {"env": {"DIAL_HOME": HOME + "/other"}})], s2.handler)
