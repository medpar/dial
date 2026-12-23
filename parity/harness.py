"""Runs the Go and Rust dial binaries through the same scenario and diffs
stdout, stderr, exit status, HTTP requests and every file they leave behind."""
import base64, difflib, http.server, json, os, re, shutil, socket, ssl, stat, subprocess, sys, threading, time, datetime

ROOT = os.path.dirname(os.path.abspath(__file__))
GO, RUST = os.environ["OLD_DIAL"], os.environ["NEW_DIAL"]
MAC = sys.platform == "darwin"
WORK = os.environ.get("WORK", os.path.join(ROOT, "work"))
HOME = os.path.join(WORK, "home")
HOSTS = ["platform.claude.com", "api.anthropic.com", "auth.openai.com", "chatgpt.com", "github.com"]

def certs():
    d = os.path.join(ROOT, "ca")
    if os.path.exists(d + "/leaf.pem"):
        return d
    os.makedirs(d, exist_ok=True)
    run = lambda *a: subprocess.run(a, check=True, cwd=d, capture_output=True)
    run("openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", "ca.key", "-out", "ca.pem", "-days", "30",
        "-subj", "/CN=dial test CA", "-addext", "basicConstraints=critical,CA:TRUE", "-addext", "keyUsage=critical,keyCertSign,cRLSign")
    run("openssl", "req", "-newkey", "rsa:2048", "-nodes", "-keyout", "leaf.key", "-out", "leaf.csr", "-subj", "/CN=mock")
    open(d + "/ext", "w").write("basicConstraints=CA:FALSE\nextendedKeyUsage=serverAuth\nsubjectAltName=" + ",".join("DNS:" + h for h in HOSTS))
    run("openssl", "x509", "-req", "-in", "leaf.csr", "-CA", "ca.pem", "-CAkey", "ca.key", "-CAcreateserial", "-days", "30", "-extfile", "ext", "-out", "leaf.pem")
    return d

class Mock:
    """A CONNECT proxy that terminates TLS and answers from `handler`."""
    def __init__(self):
        d = certs()
        self.ca = d + "/ca.pem"
        self.ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        self.ctx.load_cert_chain(d + "/leaf.pem", d + "/leaf.key")
        self.ctx.set_alpn_protocols(["http/1.1"])
        self.handler = None
        self.log = []
        self.lock = threading.Lock()
        self.sock = socket.create_server(("127.0.0.1", 0))
        self.port = self.sock.getsockname()[1]
        threading.Thread(target=self.serve, daemon=True).start()
    def serve(self):
        while True:
            c, _ = self.sock.accept()
            threading.Thread(target=self.conn, args=(c,), daemon=True).start()
    def conn(self, c):
        try:
            buf = b""
            while b"\r\n\r\n" not in buf:
                buf += c.recv(4096)
            host = buf.split()[1].decode().split(":")[0]
            c.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
            s = self.ctx.wrap_socket(c, server_side=True)
            f = s.makefile("rb")
            while True:
                line = f.readline()
                if not line: return
                method, path, _ = line.decode().split(" ", 2)
                headers = {}
                while True:
                    h = f.readline().decode().rstrip("\r\n")
                    if not h: break
                    k, v = h.split(":", 1)
                    headers[k.lower()] = v.strip()
                body = f.read(int(headers.get("content-length", 0)))
                keep = {k: v for k, v in headers.items() if k not in ("host", "content-length", "accept-encoding", "connection", "accept")}
                with self.lock:
                    self.log.append((method, host + path, keep, body.decode()))
                    status, hs, out = self.handler(method, host + path, headers, body)
                if not isinstance(out, bytes):
                    out = (out if isinstance(out, str) else json.dumps(out)).encode()
                head = f"HTTP/1.1 {status} X\r\nContent-Length: {len(out)}\r\n" + "".join(f"{k}: {v}\r\n" for k, v in hs.items()) + "\r\n"
                s.sendall(head.encode() + out)
        except (OSError, ssl.SSLError, ValueError, IndexError):
            pass

MOCK = Mock()
NOW = time.time()
KNOWN = set()
def known(t):
    for d in (-1, 0, 1): KNOWN.add(int(t * 1000) + d)
    for d in (-1, 0, 1): KNOWN.add(int(t) * 1000 + d)
    return t

def b64(o): return base64.urlsafe_b64encode(json.dumps(o).encode()).rstrip(b"=").decode()
def jwt(claims): return "e30." + b64(claims) + ".sig"

def codex_auth(user, account, email, refresh, last=None, exp=864000, plan="plus", name=""):
    now = NOW; known(now + exp)
    idt = jwt({"email": email, "name": name, "https://api.openai.com/auth": {"chatgpt_user_id": user, "chatgpt_account_id": account, "chatgpt_plan_type": plan}})
    return {"auth_mode": "chatgpt", "OPENAI_API_KEY": None, "tokens": {"id_token": idt, "access_token": jwt({"exp": int(now + exp)}), "refresh_token": refresh, "account_id": account},
            "last_refresh": iso(last if last is not None else now - 3600), "agent_x": {"keep": [1, 2.50, "a<b&c"]}}

def claude_oauth(access, refresh, exp=7200, rexp=400000, sub="max", tier="default_claude_max_20x", **extra):
    now = int(NOW * 1000); known(NOW + exp); known(NOW + rexp)
    return {"accessToken": access, "refreshToken": refresh, "expiresAt": now + int(exp * 1000), "refreshTokenExpiresAt": now + int(rexp * 1000),
            "scopes": ["user:inference", "user:profile"], "subscriptionType": sub, "rateLimitTier": tier, **extra}

def claude_account(uuid, org, email, name="", orgname=""):
    return {"accountUuid": uuid, "organizationUuid": org, "emailAddress": email, "displayName": name, "organizationName": orgname, "organizationType": "claude_max", "x<y": "&"}

def agy_cred(email, access, refresh, unified=True, method="consumer", exp=3600, name=""):
    return {"id_token_email": email, "id_token_name": name, "auth_method": method, "unified": unified, "token": {"access_token": access, "refresh_token": refresh, "token_type": "Bearer", "expiry": iso(NOW + exp)}, "extra": [1, None]}

def iso(t):
    known(t)
    return datetime.datetime.fromtimestamp(t, datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.%f") + "Z"

class Home:
    def __init__(self, root=HOME): self.root = root
    def p(self, rel): return os.path.join(self.root, rel)
    def write(self, rel, data, mode=0o600):
        p = self.p(rel); os.makedirs(os.path.dirname(p), exist_ok=True)
        if not isinstance(data, (str, bytes)): data = json.dumps(data, indent=2)
        with open(p, "wb") as f: f.write(data if isinstance(data, bytes) else data.encode())
        os.chmod(p, mode)
    def script(self, rel, body): self.write(rel, "#!/bin/bash\n" + body + "\n", 0o755)
    def base(self):
        self.script("bin/ps", 'cat "$HOME/.fake-ps" 2>/dev/null; exit 0')
        self.script("bin/hostname", "echo testhost")
    def claude_live(self, oauth, account):
        self.write(".claude/.credentials.json", {"claudeAiOauth": oauth, "mcpOAuth": {"k": 1.0}})
        self.write(".claude.json", {"numStartups": 7, "oauthAccount": account, "zeta": "a<b>&c", "userID": "u", "big": 12345678901234567890})
    def codex_live(self, auth): self.write(".codex/auth.json", auth)
    def agy_live(self, cred, unified=True):
        base = ".gemini/antigravity-cli/antigravity-oauth-token"
        self.write(base + ("-unified" if unified else ""), json.dumps(cred))
        if unified: self.write(base + "-unified-session", "")

def env(home):
    return {"HOME": home, "PATH": home + "/bin:/usr/bin:/bin", "DIAL_CLAUDE_STORE": "file", "DIAL_AGY_STORE": "file", "HTTPS_PROXY": f"http://127.0.0.1:{MOCK.port}",
            "SSL_CERT_FILE": MOCK.ca, "TZ": "UTC", "TERM": "xterm", "USER": "tester", "LANG": "C.UTF-8"}

ISO = re.compile(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?(?:Z|[+-]\d\d:\d\d)")
def normalise(text, start, lineages):
    def when(t, raw):
        if t < start - 1 or int(t * 1000) in KNOWN or t > start + 366 * 86400: return raw
        return f"<T+{int((t - start + 5) // 60) * 60}s>"
    def iso_sub(m):
        s = m.group(0)
        if s.startswith("0001"): return s
        frac = re.search(r"\.(\d+)", s); base = re.sub(r"\.\d+", "", s).replace("Z", "+00:00")
        t = datetime.datetime.fromisoformat(base).timestamp() + (float("0." + frac.group(1)) if frac else 0)
        return when(t, s)
    text = ISO.sub(iso_sub, text)
    text = re.sub(r"(?<!\d)1[789]\d{11}(?!\d)", lambda m: when(int(m.group(0)) / 1000, m.group(0)), text)
    def lin(m): return m.group(1) + lineages.setdefault(m.group(2), f"<lineage{len(lineages)}>") + '"'
    text = re.sub(r'("lineage": ?")([0-9a-f]{16})"', lin, text)
    text = re.sub(r"dial-agy-usage-[0-9A-Za-z]+|login-[0-9A-Za-z]+|\.signin-[0-9A-Za-z]+", "<tmpdir>", text)
    text = re.sub(r'("(?:desktop_)?pid": ?|\(pid )[1-9]\d*', r"\1<pid>", text)
    text = re.sub(r"(parse agy usage|bad request|parse [^:]*): (invalid character[^\"\n]*|expected [^\"\n]*|EOF [^\"\n]*|unexpected end[^\"\n]*|key must[^\"\n]*)", r"\1: <json error>", text)
    text = text.replace("\\u0026", "&").replace("\\u003c", "<").replace("\\u003e", ">")
    text = text.replace("1.2.3", "<ver>").replace("2.0.0", "<ver>").replace('"1.0.0"', '"<ver>"').replace("dial 1.0.0", "dial <ver>")
    return text

def snapshot(root, start, lineages):
    out = {}
    for d, dirs, files in os.walk(root):
        dirs.sort()
        rel = os.path.relpath(d, root)
        if rel != ".": out[rel + "/"] = oct(stat.S_IMODE(os.lstat(d).st_mode))
        for f in sorted(files) + [x for x in dirs if os.path.islink(os.path.join(d, x))]:
            p = os.path.join(d, f); r = os.path.relpath(p, root)
            if not os.path.exists(p) and not os.path.islink(p): continue
            if r.startswith(("Applications/", "Library/")) and not r.startswith(("Library/Application Support/Claude/", "Library/Application Support/Codex/")): continue
            if os.path.islink(p): out[r] = "-> " + os.readlink(p); continue
            if f == "apps.log": time.sleep(1.5)  # the apps write it after dial is done
            data = open(p, "rb").read()
            if data[:4] in (b"\x7fELF", b"\xcf\xfa\xed\xfe", b"\xca\xfe\xba\xbe"): out[r] = "<binary>"; continue
            if f == "ssh.log": data = b"\n".join(sorted(data.split(b"\n")))
            try: text = normalise(data.decode(), start, lineages)
            except UnicodeDecodeError: text = repr(data[:200])
            out[r] = oct(stat.S_IMODE(os.stat(p).st_mode)) + "\n" + text
    if MAC: out.update(secrets(root, start, lineages))
    return {re.sub(r"\.trash/\d{8}-\d{6}\.\d+", ".trash/<when>", k): v for k, v in out.items()}

def security(home, *a, **kw):
    return subprocess.run(["/usr/bin/security", *a], env={"HOME": home, "PATH": "/usr/bin:/bin", "USER": "tester"}, capture_output=True, text=True, timeout=30, **kw)
def keychain(home): return home + "/Library/Keychains/test.keychain-db"
def new_keychain(home):
    os.makedirs(home + "/Library/Keychains", exist_ok=True); os.makedirs(home + "/Library/Preferences", exist_ok=True)
    for a in (["create-keychain", "-p", "x"], ["list-keychains", "-d", "user", "-s"], ["default-keychain", "-d", "user", "-s"], ["set-keychain-settings"]):
        r = security(home, *a, keychain(home))
        if r.returncode: print("keychain", a, r.stderr)
def secrets(home, start, lineages):
    """Every generic password in the home's keychain, by service and account."""
    out = {}; item = {}
    for l in security(home, "dump-keychain", keychain(home)).stdout.splitlines() + ["keychain:"]:
        m = re.match(r'\s+"(svce|acct)"<blob>=(?:0x[0-9A-F]+\s+)?"(.*)"', l)
        if m: item[m.group(1)] = m.group(2)
        if l.startswith("keychain:") and "svce" in item:
            s, a = item.get("svce", ""), item.get("acct", ""); item = {}
            v = security(home, "find-generic-password", "-s", s, "-a", a, "-w", keychain(home)).stdout.strip()
            if v.startswith("go-keyring-base64:"): v = "b64 " + base64.b64decode(v[18:]).decode()
            out[f"keychain/{s}/{a}"] = normalise(v, start, lineages)
    return out

def run_side(binary, setup_dir, steps, handler, opts):
    if MAC and os.path.exists(keychain(HOME)): security(HOME, "delete-keychain", keychain(HOME))
    shutil.rmtree(HOME, ignore_errors=True)
    subprocess.run(["cp", "-a", setup_dir, HOME], check=True)
    h = Home()
    os.makedirs(h.p("bin"), exist_ok=True)
    shutil.copy(binary, h.p("bin/dial"))
    if MAC: new_keychain(HOME)
    results = []
    lineages = {}
    start = time.time()
    for step in steps:
        if callable(step): step(h); continue
        args, kw = (step, {}) if isinstance(step, (list, tuple)) and not (len(step) == 2 and isinstance(step[1], dict)) else step
        MOCK.handler = handler() if opts.get("fresh") else MOCK.handler or handler()
        MOCK.log = []
        e = env(HOME); e.update(opts.get("env", {})); e.update(kw.get("env", {}))
        t0 = time.time()
        try: r = subprocess.run([h.p("bin/dial")] + list(args), env={k: v for k, v in e.items() if v is not None}, input=kw.get("stdin", "").encode(), capture_output=True, cwd=HOME, timeout=90)
        except subprocess.TimeoutExpired as x: r = subprocess.CompletedProcess(args, "timed out", x.stdout or b"", x.stderr or b"")
        took = time.time() - t0
        n = lambda b: normalise(b.decode(errors="replace"), start, lineages)
        reqs = [f"{m} {u} {json.dumps(hd, sort_keys=True)}\n{b}" for m, u, hd, b in MOCK.log]
        if kw.get("sort_requests", True): reqs.sort()
        snap = snapshot(HOME, start, lineages)
        snap.pop("bin/dial", None)
        if not opts.get("tokens"): snap = {k: v for k, v in snap.items() if not k.startswith("bin/") and ".dial/tokens" not in k and not k.endswith("state.lock")}
        results.append(dict(args=args, code=r.returncode, stdout=n(r.stdout), stderr=n(r.stderr), requests=normalise("\n".join(reqs), start, lineages), files=snap, took=took))
    MOCK.handler = None
    if opts.get("after"): opts["after"](h)
    return results

def compare(name, a, b, verbose=False):
    bad = 0
    seen = {}
    for x, y in zip(a, b):
        diffs = []
        if x["code"] != y["code"]: diffs.append(f"exit {x['code']} vs {y['code']}")
        for k in ("stdout", "stderr", "requests"):
            if x[k] != y[k]:
                diffs.append(k + ":\n" + "\n".join(list(difflib.unified_diff(x[k].splitlines(), y[k].splitlines(), "go", "rust", lineterm="", n=2))[:60]))
        for f in sorted(set(x["files"]) | set(y["files"])):
            p, q = x["files"].get(f), y["files"].get(f)
            if (p, q) == seen.get(f): continue
            seen[f] = (p, q)
            if p != q:
                diffs.append(f"file {f}:\n" + "\n".join(list(difflib.unified_diff((p or "<absent>").splitlines(), (q or "<absent>").splitlines(), "go", "rust", lineterm="", n=2))[:40]))
        if diffs:
            bad += 1
            print(f"--- [{name}] dial {' '.join(x['args'])}")
            print("\n".join(diffs))
        elif verbose:
            print(f"ok  [{name}] dial {' '.join(x['args'])}  ({x['took']:.2f}s / {y['took']:.2f}s)")
            print("    " + (x["stdout"] or x["stderr"]).replace("\n", "\n    ")[:1500])
    return len(a), bad

def scenario(name, setup, steps, handler=lambda: (lambda *a: (500, {}, "{}")), **opts):
    sd = os.path.join(WORK, "setup")
    shutil.rmtree(sd, ignore_errors=True); os.makedirs(sd)
    h = Home(sd); h.base(); setup(h)
    # Setup scripts may mention the final home.
    a = run_side(GO, sd, steps, handler, opts)
    b = run_side(RUST, sd, steps, handler, opts)
    n, bad = compare(name, a, b, opts.get("verbose") or "-v" in sys.argv)
    print(f"{'FAIL' if bad else 'PASS'} {name}: {n - bad}/{n} steps identical")
    return bad
