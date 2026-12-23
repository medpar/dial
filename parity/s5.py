"""The parts of dial that only exist on a Mac: the login keychain and the
desktop apps, played by small stand-ins (fakeapp.m)."""
import sys; sys.path.insert(0, ".")
from harness import *
import s2
APPS = os.environ["FAKE_APPS"]
LSREG = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"
b64s = lambda c: "go-keyring-base64:" + base64.b64encode(json.dumps(c).encode()).decode()
def put(h, service, account, value): security(h.root, "add-generic-password", "-U", "-s", service, "-a", account, "-w", value, keychain(h.root))
def claude(t, r, u, **k):
    def step(h):
        put(h, "Claude Code-credentials", "tester", json.dumps({"claudeAiOauth": claude_oauth(t, r, **k), "mcpOAuth": {"k": 1.0}}))
        h.write(".claude.json", {"numStartups": 7, "oauthAccount": claude_account("acc-" + u, "org-" + u, u.lower() + "@e.com", u, "Org " + u), "big": 12345678901234567890})
    return step
def agy(t, e, unified=True):
    def step(h):
        put(h, "gemini", "antigravity-unified" if unified else "antigravity", b64s(agy_cred(e, t, "gr-" + t, unified=unified)))
        if unified: h.write(".gemini/antigravity-cli/antigravity-oauth-token-unified-session", "")
    return step
def codex(tag): return lambda h: h.codex_live(s2.cxauth(tag, "cr" + tag, email=tag + "@x.y"))
def desktop(rel, account):
    def step(h):
        h.write(rel + "/Cookies", "cookies-" + account); h.write(rel + "/Local Storage/leveldb/000001.log", "ls-" + account)
        h.write(rel + "/config.json", {"darkMode": "dark", "lastKnownAccountUuid": account, "oauth:tokenCacheV2": "djEw" + "y" * 400})
    return step
MAIN = "Library/Application Support/Claude"

def setup(h):
    s2.setup(h)
    shutil.rmtree(h.p(".claude"), ignore_errors=True)
    os.remove(h.p(".codex/auth.json")); shutil.rmtree(h.p(".gemini"))
    h.script("bin/ps", '/bin/ps "$@" | grep "$HOME/Applications/" | grep -v grep; exit 0')
    h.script("bin/mdfind", "exit 0")  # Spotlight finds the stand-ins sooner or later
    h.write("Library/Application Support/Claude/claude_desktop_config.json", {"mcpServers": {"x": {}}})
    desktop(MAIN, "acc-A")(h)

def install(h):
    shutil.copytree(APPS, h.p("Applications"), symlinks=True)
    for a in ("Claude", "ChatGPT", "Antigravity"): subprocess.run([LSREG, "-f", h.p(f"Applications/{a}.app")])
def start(app, wait=2.0):
    def step(h): subprocess.run(["/usr/bin/open", "-n", "-a", h.p(f"Applications/{app}.app")]); time.sleep(wait)
    return step
def settle(h): time.sleep(2.0)
def as_(who): return lambda h: h.write("sign-in-as", who)
def show(h):
    p = h.p("apps.log")
    if "-v" in sys.argv and os.path.exists(p): print(open(p).read())
def after(h):
    subprocess.run(["/usr/bin/pkill", "-f", h.p("Applications/")]); time.sleep(1)
    print("---- apps.log"); print(open(h.p("apps.log")).read() if os.path.exists(h.p("apps.log")) else "(none)")

def handler():
    rest = s2.handler()
    def f(m, url, h, body):
        if not url.startswith("api.anthropic.com/v1/organizations/"): return rest(m, url, h, body)
        if h.get("x-api-key") == "bad": return 401, {}, {"error": {"message": "invalid x-api-key"}}
        return 200, {}, {"name": "Acme"} if url.endswith("/me") else {"data": [], "has_more": False, "next_page": None}
    return f

E = {"DIAL_CLAUDE_STORE": None, "DIAL_AGY_STORE": None}
base = [claude("at-A", "rt-A", "A"), codex("1"), agy("g1", "one@g.com"), ["import"], claude("at-B", "rt-B", "B"), codex("2"), agy("g2", "two@g.com"), ["import", "live"], claude("at-C", "rt-C", "C", exp=-100), agy("g3", "three@g.com", False), ["import", "live"]]
D = lambda *a: ["desktop", *a]
if __name__ == "__main__":
    bad = scenario("keychain", setup, base + [
        ["ls"], ["status", "--json"], ["doctor"], ["doctor", "--json"], ["use", "claude:a"], ["use", "codex:1", "--json"], ["use", "agy:one"], ["use", "agy:three", "--json"], ["use", "agy:two", "--json"], ["status", "--refresh", "--json"], ["status"],
        ["use", "claude:c", "--json"], ["usage", "--json"], s2.age, ["keepalive", "--json"], ["use", "claude:b"], ["env", "claude:a"], ["run", "claude:a", "--", "x"], ["run", "codex:1", "--", "x"],
        ["add", "claude", "--stream-json"], ["add", "codex", "--stream-json"], ["add", "agy", "--stream-json"], (["login", "claude:a", "--stream-json"], {"env": {"FAKE_ACCOUNT": "1"}}), ["status", "--json"],
        ["tokens", "connect", "anthropic", "--key", "sk-ant-admin-1", "--json"], ["tokens", "official"], ["tokens", "disconnect", "anthropic"], (["tokens", "connect", "anthropic"], {"stdin": "bad\n"}),
        D(), D("--json"), D("add"), D("use", "claude:a", "--json"), ["rm", "claude:c", "-y"], ["follow", "--json"],
        lambda h: security(h.root, "delete-generic-password", "-s", "Claude Code-credentials", keychain(h.root)), ["status", "--json"], ["use", "claude:a", "--json"], ["follow", "--json"],
    ], handler, env=E)
    bad += scenario("apps", setup, [install] + base + [
        D(), D("--json"), D("accounts"), D("where", "claude:a"), D("show", "claude:b", "--json"), ["status", "--json"], D("use", "claude:b", "--json"), ["open", "claude:b", "--json"],
        # Sign another account in while the main window runs.
        start("Claude"), D("--json"), D("where", "claude:a", "--json"), as_("acc-B"), D("add", "--stream-json"), settle, D("--json"), D("accounts"), D("where", "claude:b"), D("show", "claude:b", "--json"), D("show", "claude:a", "--json"), ["focus", "claude:b", "--json"], D("show", "claude:c", "--json"),
        D("use", "claude:b", "--json"), D("close", "claude:b", "--json"), D("close", "claude:b"), D("use", "claude:b", "--json"), settle, D(), D("where", "claude:b", "--json"), ["open", "claude:a", "--json"], settle, D("--json"), ["doctor", "--json"],
        ["use", "claude:a", "--json"], D("close", "claude:a"), ["use", "claude:a", "--json"], settle, ["status", "--json"], ["reload", "claude", "--json"],
        as_("acc-Z"), D("add"), settle, D("--json"), as_("close"), D("add", "--json"), settle, as_("acc-Z"), D("add", "claude", "--no-window", "--json"), as_("acc-Z"), D("login", "claude:b", "--stream-json"), settle, D("accounts"),
        D("close", "claude:a", "--json"), D("where", "claude:a"),
        # Codex and Antigravity share the CLI's login.
        start("ChatGPT"), D(), ["use", "codex:1", "--json"], settle, D("where", "codex:1", "--json"), ["open", "codex:2", "--json"], settle, D("--json"), D("where", "codex:2"), ["open", "codex:1"], ["use", "codex:2", "--json"], ["reload", "codex", "--json"], settle, D("close", "codex:2", "--json"), D("where", "codex:2"), D("add", "codex"),
        start("Antigravity"), D("--json"), ["use", "agy:one", "--json"], settle, ["use", "agy:three"], ["reload", "agy", "--json"], settle, ["reload", "agy"], D("show", "agy:three", "--json"), ["open", "agy:one", "--json"], ["status", "--json"],
        ["config", "restart_apps", "true"], D("close", "codex:1", "--json"), ["use", "codex:1", "--json"], settle, D(), ["prune", "--all", "--json"], ["rm", "claude:b", "-y"], D("accounts"),
    ], handler, env=E, after=after)
    sys.exit(bad > 0)
