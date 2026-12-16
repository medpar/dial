// Package procs finds running Claude, Codex and Antigravity processes with a
// single `ps` call, so dial never races a running session on a rotating token.
package procs

import (
	"bufio"
	"bytes"
	"os/exec"
	"path/filepath"
	"regexp"
	"strconv"
	"strings"
)

type Proc struct {
	PID  int
	Args string
}

func List() []Proc {
	out, err := exec.Command("ps", "-axww", "-o", "pid=,args=").Output()
	if err != nil {
		return nil
	}
	var ps []Proc
	sc := bufio.NewScanner(bytes.NewReader(out))
	sc.Buffer(make([]byte, 64*1024), 1<<20)
	for sc.Scan() {
		line := strings.TrimSpace(sc.Text())
		sp := strings.IndexByte(line, ' ')
		if sp < 0 {
			continue
		}
		pid, err := strconv.Atoi(line[:sp])
		if err != nil || pid <= 0 {
			continue
		}
		ps = append(ps, Proc{PID: pid, Args: strings.TrimSpace(line[sp+1:])})
	}
	return ps
}

func firstToken(args string) string {
	if i := strings.IndexByte(args, ' '); i > 0 {
		return args[:i]
	}
	return args
}

var claudeVersionRe = regexp.MustCompile(`claude/versions/(\d+\.\d+\.\d+)`)

// ClaudeCLI is a running Claude Code CLI that reads a credential store
// (desktop-embedded copies receive a token via environment).
type ClaudeCLI struct {
	PID     int
	Version string
}

func ClaudeCLIs(ps []Proc) []ClaudeCLI {
	var out []ClaudeCLI
	for _, p := range ps {
		a := p.Args
		if strings.Contains(a, "Claude.app/") ||
			strings.Contains(a, "Application Support/Claude/") ||
			strings.Contains(a, "--chrome-native-host") ||
			strings.Contains(a, "auth login") {
			continue
		}
		first := firstToken(a)
		if m := claudeVersionRe.FindStringSubmatch(first); m != nil {
			out = append(out, ClaudeCLI{PID: p.PID, Version: m[1]})
			continue
		}
		if base := filepath.Base(first); base == "claude" {
			out = append(out, ClaudeCLI{PID: p.PID})
		}
	}
	return out
}

// CodexCLIs returns running codex CLI / app-server processes (excluding `codex login`).
func CodexCLIs(ps []Proc) []Proc {
	var out []Proc
	for _, p := range ps {
		if strings.Contains(p.Args, " login") {
			continue
		}
		first := firstToken(p.Args)
		if filepath.Base(first) == "codex" {
			out = append(out, p)
		}
	}
	return out
}

// AgyProc is a running agy CLI or ACP server process.
type AgyProc struct {
	PID  int
	Kind string // "cli" | "acp"
}

func AgyProcs(ps []Proc) []AgyProc {
	var out []AgyProc
	for _, p := range ps {
		if strings.Contains(p.Args, " login") || strings.Contains(p.Args, " usage") || strings.Contains(p.Args, "Antigravity.app/") {
			continue
		}
		first := firstToken(p.Args)
		if filepath.Base(first) != "agy" {
			continue
		}
		kind := "cli"
		fields := strings.Fields(p.Args)
		for _, f := range fields[1:] {
			if f == "acp" {
				kind = "acp"
				break
			}
			if !strings.HasPrefix(f, "-") {
				break
			}
		}
		out = append(out, AgyProc{PID: p.PID, Kind: kind})
	}
	return out
}

// VersionLess compares dotted numeric versions.
func VersionLess(a, b string) bool {
	as, bs := strings.Split(a, "."), strings.Split(b, ".")
	for i := 0; i < len(as) || i < len(bs); i++ {
		var x, y int
		if i < len(as) {
			x, _ = strconv.Atoi(as[i])
		}
		if i < len(bs) {
			y, _ = strconv.Atoi(bs[i])
		}
		if x != y {
			return x < y
		}
	}
	return false
}
