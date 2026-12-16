// Package remote runs dial on another machine over the system ssh client,
// discovers ~/.ssh/config host aliases, and installs/updates dial remotely.
package remote

import (
	"bufio"
	"bytes"
	"context"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"sort"
	"strings"
	"time"

	"github.com/medpar/dial/internal/paths"
	"github.com/medpar/dial/internal/state"
	"github.com/medpar/dial/internal/stream"
)

func shellQuote(s string) string {
	if s != "" && strings.IndexFunc(s, func(r rune) bool {
		return !(r == '-' || r == '_' || r == '.' || r == '/' || r == ':' || r == '@' || r == '=' ||
			(r >= 'a' && r <= 'z') || (r >= 'A' && r <= 'Z') || (r >= '0' && r <= '9'))
	}) < 0 {
		return s
	}
	return "'" + strings.ReplaceAll(s, "'", `'\''`) + "'"
}

// Command builds the remote shell command for dial args.
func Command(r state.Remote, args []string) string {
	bin := `"$HOME/.local/bin/dial"`
	if r.Dial != "" {
		bin = shellQuote(r.Dial)
		if strings.HasPrefix(r.Dial, "~/") {
			bin = `"$HOME/"` + shellQuote(r.Dial[2:])
		}
	}
	q := make([]string, len(args))
	for i, a := range args {
		q[i] = shellQuote(a)
	}
	return bin + " " + strings.Join(q, " ")
}

func sshArgs(target, remoteCmd string) []string {
	return []string{
		"-o", "BatchMode=yes",
		"-o", "ConnectTimeout=6",
		"-o", "ServerAliveInterval=5",
		"-o", "ServerAliveCountMax=2",
		"-o", "LogLevel=ERROR",
		target, remoteCmd,
	}
}

// Run executes dial on r with stdin and returns stdout.
func Run(ctx context.Context, r state.Remote, args []string, stdin []byte, timeout time.Duration) ([]byte, error) {
	return RunShell(ctx, r.Name, r.SSH, Command(r, args), stdin, timeout)
}

// RunShell executes an arbitrary command string on sshTarget.
func RunShell(ctx context.Context, label, sshTarget, remoteCmd string, stdin []byte, timeout time.Duration) ([]byte, error) {
	ctx, cancel := context.WithTimeout(ctx, timeout)
	defer cancel()
	cmd := exec.CommandContext(ctx, "ssh", sshArgs(sshTarget, remoteCmd)...)
	if stdin != nil {
		cmd.Stdin = bytes.NewReader(stdin)
	}
	var out, errb bytes.Buffer
	cmd.Stdout, cmd.Stderr = &out, &errb
	if err := cmd.Run(); err != nil {
		msg := strings.TrimSpace(errb.String())
		if ctx.Err() == context.DeadlineExceeded {
			msg = "timed out"
		}
		if len(msg) > 300 {
			msg = msg[:300]
		}
		if out.Len() > 0 {
			return out.Bytes(), fmt.Errorf("%s: %s", label, firstLine(msg, err))
		}
		return nil, fmt.Errorf("%s: %s", label, firstLine(msg, err))
	}
	return out.Bytes(), nil
}

// Install installs or updates dial on r (Linux amd64/arm64) and sets up the
// 3-hourly keepalive cron job. If localDir contains dial-linux-<arch>, it is
// uploaded directly over SSH; otherwise the remote fetches it from GitHub.
func Install(ctx context.Context, r state.Remote, localDir string, emit *stream.Emitter) (string, error) {
	emit.Status(fmt.Sprintf("Connecting to %s…", r.SSH))
	out, err := RunShell(ctx, r.Name, r.SSH, "uname -s; uname -m", nil, 15*time.Second)
	if err != nil {
		return "", err
	}
	lines := strings.Fields(string(out))
	if len(lines) < 2 {
		return "", fmt.Errorf("%s: unexpected uname output %q", r.Name, string(out))
	}
	osName, archRaw := strings.ToLower(lines[0]), lines[1]
	arch := ""
	switch archRaw {
	case "x86_64", "amd64":
		arch = "amd64"
	case "arm64", "aarch64":
		arch = "arm64"
	default:
		return "", fmt.Errorf("%s: unsupported architecture %s", r.Name, archRaw)
	}
	if osName != "linux" {
		return "", fmt.Errorf("%s: automatic remote install supports Linux hosts (got %s)", r.Name, osName)
	}

	asset := "dial-linux-" + arch
	dest := `"$HOME/.local/bin/dial"`
	if r.Dial != "" {
		dest = shellQuote(r.Dial)
		if strings.HasPrefix(r.Dial, "~/") {
			dest = `"$HOME/"` + shellQuote(r.Dial[2:])
		}
	}

	uploaded := false
	if localDir != "" {
		p := filepath.Join(localDir, asset)
		if data, rerr := os.ReadFile(p); rerr == nil && len(data) > 0 {
			emit.Status(fmt.Sprintf("Uploading %s (%.1f MB) to %s…", asset, float64(len(data))/1e6, r.Name))
			installCmd := fmt.Sprintf(`set -e; d=$(dirname %s); mkdir -p "$d"; cat > %s.tmp; chmod 755 %s.tmp; mv -f %s.tmp %s`, dest, dest, dest, dest, dest)
			if _, err := RunShell(ctx, r.Name, r.SSH, installCmd, data, 120*time.Second); err != nil {
				return "", err
			}
			uploaded = true
		}
	}
	if !uploaded {
		emit.Status(fmt.Sprintf("Downloading %s on %s…", asset, r.Name))
		url := "https://github.com/medpar/dial/releases/latest/download/" + asset
		installCmd := fmt.Sprintf(`set -e; d=$(dirname %s); mkdir -p "$d"; curl -fsSL %s -o %s.tmp; chmod 755 %s.tmp; mv -f %s.tmp %s`, dest, shellQuote(url), dest, dest, dest, dest)
		if _, err := RunShell(ctx, r.Name, r.SSH, installCmd, nil, 120*time.Second); err != nil {
			return "", err
		}
	}

	emit.Status("Configuring 3-hourly keepalive cron…")
	cronCmd := fmt.Sprintf(`if command -v crontab >/dev/null 2>&1; then
  bin=$(eval echo %s)
  cur=$(crontab -l 2>/dev/null | grep -v 'dial keepalive' || true)
  line="17 */3 * * * $bin keepalive >/dev/null 2>&1"
  if [ -n "$cur" ]; then printf '%%s\n%%s\n' "$cur" "$line" | crontab -; else printf '%%s\n' "$line" | crontab -; fi
fi`, dest)
	_, _ = RunShell(ctx, r.Name, r.SSH, cronCmd, nil, 15*time.Second)

	verOut, err := Run(ctx, r, []string{"version"}, nil, 15*time.Second)
	if err != nil {
		return "", err
	}
	return strings.TrimSpace(string(verOut)), nil
}

// DiscoveredHost is a host alias found in ~/.ssh/config.
type DiscoveredHost struct {
	Alias    string `json:"alias"`
	HostName string `json:"hostname,omitempty"`
	User     string `json:"user,omitempty"`
}

// DiscoverHosts parses ~/.ssh/config (and single-level Include globs) for
// concrete host aliases, skipping wildcard patterns and duplicates.
func DiscoverHosts() []DiscoveredHost {
	root := filepath.Join(paths.Home(), ".ssh", "config")
	seen := map[string]int{}
	var out []DiscoveredHost
	visited := map[string]bool{}

	var parseFile func(string, int)
	parseFile = func(path string, depth int) {
		if depth > 2 || visited[path] {
			return
		}
		visited[path] = true
		f, err := os.Open(path)
		if err != nil {
			return
		}
		defer f.Close()
		var curIdxs []int
		sc := bufio.NewScanner(f)
		for sc.Scan() {
			line := strings.TrimSpace(sc.Text())
			if line == "" || strings.HasPrefix(line, "#") {
				continue
			}
			fields := strings.Fields(line)
			if len(fields) < 2 {
				continue
			}
			key := strings.ToLower(fields[0])
			switch key {
			case "include":
				for _, pat := range fields[1:] {
					if strings.HasPrefix(pat, "~/") {
						pat = filepath.Join(paths.Home(), pat[2:])
					} else if !filepath.IsAbs(pat) {
						pat = filepath.Join(filepath.Dir(path), pat)
					}
					matches, _ := filepath.Glob(pat)
					for _, m := range matches {
						parseFile(m, depth+1)
					}
				}
			case "host":
				curIdxs = nil
				for _, alias := range fields[1:] {
					if strings.ContainsAny(alias, "*?!") {
						continue
					}
					if idx, ok := seen[alias]; ok {
						curIdxs = append(curIdxs, idx)
						continue
					}
					seen[alias] = len(out)
					out = append(out, DiscoveredHost{Alias: alias})
					curIdxs = append(curIdxs, len(out)-1)
				}
			case "hostname":
				for _, idx := range curIdxs {
					if out[idx].HostName == "" {
						out[idx].HostName = fields[1]
					}
				}
			case "user":
				for _, idx := range curIdxs {
					if out[idx].User == "" {
						out[idx].User = fields[1]
					}
				}
			}
		}
	}
	parseFile(root, 0)
	sort.Slice(out, func(i, j int) bool { return out[i].Alias < out[j].Alias })
	return out
}

func firstLine(msg string, err error) string {
	if msg == "" {
		return err.Error()
	}
	if i := strings.IndexByte(msg, '\n'); i > 0 {
		return msg[:i]
	}
	return msg
}
