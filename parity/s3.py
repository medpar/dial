import sys; sys.path.insert(0, ".")
from harness import *
import s2
def setup(h):
    s2.setup(h)
    h.write(".ssh/config", "Include conf.d/*\nHost vps other-*\n  HostName 1.2.3.4\n  User deploy\nHost vps two\n  User late\n  HostName two.example\n# c\nHost !neg ok\nuser x\n")
    h.write(".ssh/conf.d/a", "Host inc\n\tHostName inc.example\n"); h.write(".ssh/conf.d/b", "host  B2 c2\n")
    # The "remote" is a second home on this machine driven by the same binary.
    h.script("bin/ssh", r'''
printf '%s\n' "$*" >> "$HOME/ssh.log"
target="${@: -2:1}"; cmd="${@: -1}"
case "$target" in down) echo "ssh: connect to host down port 22: Connection refused" >&2; echo second >&2; exit 255;; mute) exit 9;; weird) echo "Plan9"; exit 0;; mac) [ "$cmd" = "uname -s; uname -m" ] && { echo Darwin; echo arm64; exit 0; };; old) echo "not json"; exit 0;; esac
export REAL="$HOME"; export HOME="$HOME/remote-$target"; mkdir -p "$HOME/.local/bin"; [ -e "$HOME/.local/bin/dial" ] || cp "$REAL/bin/dial" "$HOME/.local/bin/dial"
export PATH="$HOME/fakebin:$REAL/bin:/usr/bin:/bin"; exec /bin/bash -c "$cmd"''')
    h.script("bin/curl", 'echo "curl $*" >> "$REAL/ssh.log"; while [ $# -gt 0 ]; do [ "$1" = -o ] && cp "$REAL/bin/dial" "$2"; shift; done')
    h.script("bin/crontab", 'if [ "$1" = -l ]; then cat "$HOME/cron" 2>/dev/null; else cat > "$HOME/cron"; fi')
    h.write("dist/dial-linux-amd64", b"")
b = s2.claude
R = lambda *a, **k: (["remote", *a], k)
seq = [
    ["import"], b("at-B", "rt-B", "B"), ["import", "live"],
    ["remote"], ["remote", "ls", "--json"], ["remote", "discover"], ["remote", "discover", "--json"], ["remote", "add"], ["remote", "add", "vps", "user@vps"], ["remote", "add", "man", "user@man", "--manual", "--providers", "claude, codex", "--dial", "~/bin x/dial", "--json"], ["remote", "add", "down", "down"], ["remote", "add", "down", "down", "--json"], ["remote", "ls"], ["remote", "ls", "--json"],
    ["remote", "status"], ["remote", "status", "--json"], ["remote", "status", "vps", "--json"], ["remote", "status", "down", "--json"], ["remote", "status", "zz"],
    ["use", "claude:a"], ["use", "codex:one", "--json"], ["remote", "sync"], ["remote", "sync", "vps", "--json"], ["remote", "sync", "man"],
    ["remote", "seed", "vps", "claude:b", "--share"], ["remote", "seed", "vps", "claude:b", "--share", "--activate", "--json"], ["remote", "seed", "vps", "codex:one", "claude:zz"], ["remote", "seed", "vps", "claude:a", "--json"], ["remote", "seed", "vps", "claude:b", "--activate"], ["remote", "seed", "vps", "claude:b", "--stream-json"], ["remote", "seed", "vps", "agy:one", "--stream-json", "--share"],
    ["remote", "status", "vps"], ["use", "claude:b"], ["use", "claude:a", "--json"], ["remote", "use", "vps", "claude:b"], ["remote", "use", "vps", "claude:b", "--json"], ["remote", "use", "vps", "codex:one"], ["remote", "use", "down", "claude:b", "--json"], ["remote", "use", "vps"],
    ["remote", "seed", "vps", "--all", "--share"], ["remote", "seed", "vps", "--all", "--share", "--stream-json"], ["remote", "seed", "vps", "--all"], ["remote", "seed", "down", "--all"], ["remote", "seed", "down", "claude:b", "--share", "--stream-json"], ["remote", "seed", "down", "claude:b", "codex:one", "--share", "--stream-json"], ["remote", "seed", "down", "claude:b", "--share"], ["remote", "seed", "vps"], ["remote", "seed", "--stream-json"],
    ["status"], ["status", "--json"], ["doctor"], ["doctor", "--json"], ["doctor", "--local"],
    ["remote", "rm-account", "vps", "claude", "acc-B/org-B"], ["remote", "rm-account", "vps", "claude", "acc-B/org-B", "--json"], ["remote", "rm-account", "down", "claude", "k", "--json"], ["remote", "rm-account", "vps"],
    ["remote", "install", "vps"], ["remote", "install", "man", "--json"], ["remote", "install", "vps", "--stream-json"], ["remote", "install", "vps", "--local-dir", "dist"], ["remote", "install", "down", "--stream-json"], ["remote", "install"], ["remote", "install", "--stream-json"],
    ["remote", "add", "mac", "mac"], ["remote", "install", "mac"], ["remote", "add", "weird", "weird"], ["remote", "install", "weird"], ["remote", "add", "mute", "mute"], ["remote", "add", "old", "old"], ["remote", "status", "old", "--json"],
    ["remote", "rm", "man"], ["remote", "rm", "nope", "--json"], ["remote", "zz"], ["remote", "ls"],
    ["remote-agent", "info"], (["remote-agent", "apply"], {"stdin": "{bad"}), (["remote-agent", "apply"], {"stdin": '{"provider":"claude","op":"zz"}'}), (["remote-agent", "apply"], {"stdin": '{}'}), (["remote-agent", "apply"], {"stdin": '{"provider":"claude","op":"use","key":"acc-B/org-B"}'}), (["remote-agent", "apply"], {"stdin": '{"provider":"claude","op":"use","key":"nope"}'}), (["remote-agent", "apply"], {"stdin": '{"provider":"claude","op":"remove","key":"acc-B/org-B"}'}),
]
if __name__ == "__main__": scenario("remote", setup, seq, s2.handler)
