import sys; sys.path.insert(0, ".")
from harness import *
now = NOW
R5, R7 = iso(now + 3 * 3600), iso(now + 4 * 86400)

CL = {  # access token -> response
 "at-A": (200, {}, {"limits": [{"kind": "session", "group": "session", "percent": 12.5, "resets_at": R5, "is_active": True}, {"kind": "weekly_all", "percent": 80, "resets_at": R7, "is_active": False},
          {"kind": "weekly_scoped", "percent": 3, "resets_at": None, "scope": {"model": {"id": None, "display_name": "Opus"}, "surface": None}}, {"kind": "weekly_scoped", "percent": 4, "scope": {"model": None, "surface": "Cowork"}}, {"kind": "odd_kind_x", "percent": 100, "resets_at": "bad"}, {"kind": "none", "percent": None}],
          "spend": {"enabled": True, "used": {"amount_minor": 1234, "currency": "USD", "exponent": 2}, "limit": {"amount_minor": 5000}}}),
 "at-B": (200, {}, {"five_hour": {"utilization": 91.0, "resets_at": R5}, "seven_day": {"utilization": 100, "resets_at": R7}, "seven_day_opus": {"utilization": 1.5, "resets_at": None}, "seven_day_sonnet": None, "extra_usage": {"is_enabled": True, "monthly_limit": 10000, "used_credits": 250.0, "currency": None}}),
 "at-C2": (200, {}, {"limits": [], "five_hour": {"utilization": 33, "resets_at": R5}}),
 "at-D": (429, {"Retry-After": "120"}, {"error": {"message": "slow <down> & wait"}}),
 "at-E": (500, {}, "<html>oops</html>"),
}
CX = {
 "cx1": (200, {}, {"email": "one@x.y", "plan_type": "pro", "rate_limit": {"allowed": True, "limit_reached": False, "primary_window": {"used_percent": 7, "limit_window_seconds": 18000, "reset_after_seconds": 10, "reset_at": int(known(now + 9000))}, "secondary_window": {"used_percent": 55.5, "limit_window_seconds": 604800, "reset_after_seconds": 86400}},
        "code_review_rate_limit": {"primary_window": {"used_percent": 1, "limit_window_seconds": 604800, "reset_at": int(known(now + 86400))}}, "credits": {"has_credits": True, "unlimited": False, "balance": "12.50"}, "rate_limit_reset_credits": {"available_count": 2}}),
 "cx2": (200, {}, {"plan_type": "free", "rate_limit": {"limit_reached": True, "primary_window": {"used_percent": 100, "limit_window_seconds": 2592000, "reset_at": int(known(now + 86400 * 9))}, "secondary_window": None}, "credits": {"has_credits": False, "unlimited": True, "balance": None}}),
}
def cxauth(tag, refresh, **k):
    a = codex_auth("u" + tag, "a" + tag, k.pop("email", f"{tag}@x.y"), refresh, **k); a["tokens"]["access_token"] = jwt({"exp": int(now + k.get("exp", 864000)), "tag": tag}); return a

def handler():
    used = set()
    def f(m, url, h, body):
        tok = h.get("authorization", "").removeprefix("Bearer ")
        if url == "api.anthropic.com/api/oauth/usage": return CL.get(tok, (401, {}, {"type": "error", "error": {"type": "authentication_error", "message": "OAuth token has expired"}}))
        if url == "api.anthropic.com/api/oauth/profile":
            if tok in ("at-A", "at-B", "at-C2"): t = tok[3]; return 200, {}, {"account": {"uuid": "acc-" + t, "email": t.lower() + "@e.com", "full_name": "F " + t, "display_name": t}, "organization": {"uuid": "org-" + t, "name": "Org " + t, "organization_type": "claude_team", "rate_limit_tier": "default_raven", "billing_type": "stripe"}}
            return 401, {}, {"error": "x"}
        if url == "platform.claude.com/v1/oauth/token":
            b = json.loads(body); r = b["refresh_token"]
            if r == "rt-C" and r not in used: used.add(r); return 200, {}, {"access_token": "at-C2", "refresh_token": "rt-C2", "expires_in": 28800, "refresh_token_expires_in": 864000, "scope": "user:inference user:profile"}
            if r == "rt-net": return 503, {}, "busy"
            return 400, {}, {"error": "invalid_grant", "error_description": "Refresh token not found or invalid"}
        if url == "auth.openai.com/oauth/token":
            b = json.loads(body); r = b["refresh_token"]
            if r == "cr-ok" and r not in used: used.add(r); n = cxauth("3", "cr-ok2", plan="team"); return 200, {}, {k: n["tokens"][k] for k in ("id_token", "access_token", "refresh_token")}
            if r == "cr-500": return 500, {}, {"error": "x"}
            return 401, {}, {"error": {"message": "Your refresh token has already been used", "code": "refresh_token_reused"}}
        if url == "chatgpt.com/backend-api/wham/usage":
            try: tag = json.loads(base64.urlsafe_b64decode(tok.split(".")[1] + "==")).get("tag")
            except Exception: tag = ""
            return {"1": CX["cx1"], "2": CX["cx2"], "3": CX["cx2"], "5": (403, {}, "<html>cloudflare</html>"), "6": (429, {}, "{}")}.get(tag, (401, {}, {"detail": {"code": "token_expired"}}))
        return 404, {}, "no"
    return f

AGY = r'''
if [ "$1" = login ]; then
  [ -t 1 ] && echo tty || echo pipe
  mkdir -p "$HOME/.gemini/antigravity-cli"; echo "Open https://accounts.google.com/o/oauth2/auth?x=1&y=2 now"; [ "$2" = --no-browser ] && { read -r code; echo "code=$code"; }
  printf '%s' '{"id_token_email":"new@g.com","auth_method":"consumer","token":{"access_token":"gn","refresh_token":"grn","expiry":"2030-01-01T00:00:00Z"}}' > "$HOME/.gemini/antigravity-cli/antigravity-oauth-token"; exit 0; fi
f="$HOME/.gemini/antigravity-cli/antigravity-oauth-token"; [ -f "$f-unified-session" ] && f="$f-unified"
if grep -q 'g1' "$f"; then
cat <<J
{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[{"name":"Gemini models","buckets":[{"id":"g-w","name":"W","window":"weekly","remaining_fraction":0.75,"reset_time":"2031-01-02T03:04:05Z"},{"id":"g-5","name":"5","window":"5h","remaining_fraction":0.0005,"reset_time":"2031-01-01T00:00:00Z"},{"id":"g-d","name":"Daily","window":"1d","remaining_fraction":1.5}]},{"name":"Claude and GPT","buckets":[{"id":"c-5","window":"5h","remaining_fraction":-1},{"id":"c-n","window":"weekly","remaining_fraction":null}]},{"name":" Other ","buckets":[{"id":"o","window":"weekly","remaining_fraction":0.333}]}]}}}
J
elif grep -q 'g2' "$f"; then perl -pi -e 's/"g2"/"g2-new"/' "$f"; echo '{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[]}}}'
elif grep -q 'g3' "$f"; then echo "Error: Please sign in first" >&2; exit 1
elif grep -q 'g4' "$f"; then echo not json
else echo "  boom: something failed  " >&2; exit 3; fi
'''
def setup(h):
    h.claude_live(claude_oauth("at-A", "rt-A"), claude_account("acc-A", "org-A", "a@e.com", "A", "Org A"))
    h.codex_live(cxauth("1", "cr1", email="one@x.y"))
    h.agy_live(agy_cred("one@g.com", "g1", "gr1"))
    h.script("bin/agy", AGY)
    h.script("bin/claude", r'''
if [ "$1" = --version ]; then echo "2.1.400 (Claude Code)"; exit; fi
echo "args: $*"; echo "Browser didn't open? Use the url below: https://claude.ai/oauth/authorize?code=true&client_id=9d1c"; [ -t 0 ] && echo tty || echo pipe
[ -n "$FAKE_FAIL" ] && { echo "no luck" >&2; exit 4; }
printf '%s' '{"claudeAiOauth":{"accessToken":"at-B","refreshToken":"rt-B","expiresAt":'$(( ($(date +%s)+7200)*1000 ))',"scopes":["user:profile"],"subscriptionType":"team","rateLimitTier":"default_raven"}}' > "$CLAUDE_CONFIG_DIR/.credentials.json"
[ -n "$FAKE_ACCOUNT" ] && printf '%s' '{"oauthAccount":{"accountUuid":"acc-A","organizationUuid":"org-A","emailAddress":"a@e.com","organizationName":"Org A"}}' > "$CLAUDE_CONFIG_DIR/.claude.json"; exit 0''')
    h.script("bin/codex", r'''
if [ "$1" = --version ]; then echo "codex-cli 0.2"; exit; fi
echo "args: $*"; echo "If your browser did not open, navigate to this URL to authenticate:"; echo; echo "https://auth.openai.com/oauth/authorize?response_type=code&client_id=app"; echo "Enter this one-time code"; echo "   ABCD-12345"
cp "$HOME/codex-new.json" "$CODEX_HOME/auth.json"''')
    h.write("codex-new.json", cxauth("2", "cr2", email="two@x.y"))
    # Extra accounts, imported through the codex-auth layout or direct lives.
    h.write(".codex/accounts/three.json", cxauth("3", "cr-ok", email="3@x.y", exp=-100, last=now - 9 * 86400))
    h.write(".codex/accounts/four.json", cxauth("4", "cr-used", email="4@x.y", exp=-100, last=now - 9 * 86400))
    h.write(".codex/accounts/five.json", cxauth("5", "cr-500", email="5@x.y", last=now - 9 * 86400))
    h.write(".codex/accounts/six.json", cxauth("6", "cr6", email="6@x.y"))
def claude(t, r, u, **k): return lambda h: h.claude_live(claude_oauth(t, r, **k), claude_account("acc-" + u, "org-" + u, u.lower() + "@e.com", u, "Org " + u))
def agy(t, e, **k): return lambda h: h.agy_live(agy_cred(e, t, "gr-" + t, **k))
def age(h):  # make every login look stale so keepalive renews it
    for d, _, fs in os.walk(h.p(".dial/profiles")):
        for f in fs:
            if f == "profile.json":
                p = os.path.join(d, f); j = json.load(open(p))
                for k in ("last_refreshed_at", "last_auth_at"):
                    if k in j: j[k] = iso(now - 30 * 3600)
                json.dump(j, open(p, "w"), indent=2)
def set_ttl(h):
    c = json.load(open(h.p(".dial/config.json"))) if os.path.exists(h.p(".dial/config.json")) else {}
    c["usage_ttl_seconds"] = 1; json.dump(c, open(h.p(".dial/config.json"), "w")); time.sleep(1.2)
def expire_since(h):
    for d, _, fs in os.walk(h.p(".dial/profiles")):
        if "profile.json" in fs:
            p = os.path.join(d, "profile.json"); j = json.load(open(p))
            if j.get("expired_since"): j["expired_since"] = iso(now - 6 * 86400)
            json.dump(j, open(p, "w"), indent=2)

imports = [["import"]]
for args in [("at-C", "rt-C", "C"), ("at-D", "rt-D", "D"), ("at-E", "rt-E", "E")]:
    imports += [claude(*args, **({"exp": -100} if args[0] == "at-C" else {})), ["import", "live"]]
imports += [claude("at-F", "rt-F", "F"), ["import", "live"], claude("at-G", "rt-net", "G", exp=-50), ["import", "live"], claude("at-H", "rt-H", "H", exp=-50, rexp=-10), ["import", "live"], claude("at-A", "rt-A", "A"), ["import", "live"]]
for t, e in [("g2", "two@g.com"), ("g3", "three@g.com"), ("g4", "four@g.com"), ("g5", "five@g.com"), ("g1", "one@g.com")]:
    imports += [agy(t, e), ["import", "live"]]

if __name__ == "__main__": scenario("usage", setup, imports + [
    ["ls"], ["status", "--refresh", "--json"], ["status"], ["usage"], ["usage", "--json"], ["usage", "claude:a", "--json"], ["usage", "zz"], ["status", "--force"], ["status", "--force", "--json"], ["waybar"],
    ["best", "claude"], ["best", "claude", "--json"], ["best", "codex"], ["best", "agy", "--json"], ["next", "claude"], ["next", "claude", "--json"], ["use", "claude:h", "--json"], ["use", "claude:h"], ["use", "claude:h", "--force"], ["use", "claude:c"], ["use", "agy:two"], ["use", "agy:three", "--json"],
    ["status", "--refresh"], ["keepalive"], ["keepalive", "--json"], age, ["keepalive", "--json"], ["status"], set_ttl, ["status", "--refresh", "--json"], ["ls", "--json"],
    ["prune", "--dry-run"], expire_since, ["prune", "--dry-run", "--json"], ["prune", "--days", "7"], ["prune"], ["ls"], ["prune", "--all", "--dry-run"], ["prune", "--all"], ["status"], ["keepalive"],
    ["cooldown", "codex:1", "reset", "--json"], ["cooldown", "claude:b", "reset"], ["cooldown", "claude:a", "reset", "--json"],
], handler)
if __name__ == "__main__": scenario("login", setup, [
    ["import"], ["add", "claude", "New", "One"], ["add", "claude", "--label", "Renamed", "--json", "--email", "x@y", "--sso"], ["add", "claude", "--stream-json"], ["add", "codex", "--device"], ["add", "codex", "--stream-json"], ["add", "agy", "--stream-json"], (["add", "agy", "--no-browser", "--stream-json"], {"stdin": "4/abc\n"}), ["add", "agy", "Lbl"],
    ["ls"], ["login", "claude:a", "--stream-json"], ["login", "claude:a"], (["login", "claude:a", "--stream-json"], {"env": {"FAKE_ACCOUNT": "1"}}), (["login", "claude:a"], {"env": {"FAKE_ACCOUNT": "1"}}), (["add", "claude"], {"env": {"FAKE_FAIL": "1"}}), (["add", "claude", "--stream-json"], {"env": {"FAKE_FAIL": "1"}}), (["add", "claude", "--json"], {"env": {"FAKE_FAIL": "1"}}),
    ["status", "--json"], ["ls", "--json"],
], handler)
