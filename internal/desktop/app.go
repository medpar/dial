// Package desktop controls the Claude and Codex desktop apps on macOS:
// finding, quitting and relaunching them, and running extra instances
// with their own user-data directory (and, for Codex, CODEX_HOME).
package desktop

import (
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"syscall"
	"time"

	"github.com/medpar/dial/internal/paths"
	"github.com/medpar/dial/internal/procs"
)

// App describes an Electron desktop app.
type App struct {
	Name     string
	BundleID string
	Bundles  []string // candidate bundle names in /Applications
	Exec     string   // main executable inside Contents/MacOS
	// DataDir returns the default user-data directory.
	DataDir func() string
	// Override names the env var that relocates DataDir (tests, demos).
	// When set, the "default" instance is the one launched with
	// --user-data-dir=<DataDir>, never the real app launched without it.
	Override string
}

func (a App) overridden() bool { return a.Override != "" && os.Getenv(a.Override) != "" }

// Overridden reports whether DataDir was relocated (tests, demos).
func (a App) Overridden() bool { return a.overridden() }

var Claude = App{
	Name:     "Claude",
	BundleID: "com.anthropic.claudefordesktop",
	Bundles:  []string{"Claude.app"},
	Exec:     "Claude",
	DataDir:  paths.ClaudeDesktopData,
	Override: "DIAL_CLAUDE_DESKTOP_DATA",
}

var Codex = App{
	Name:     "Codex",
	BundleID: "com.openai.codex",
	Bundles:  []string{"ChatGPT.app", "Codex.app"},
	DataDir:  paths.CodexDesktopData,
	Override: "DIAL_CODEX_DESKTOP_DATA",
}

var Antigravity = App{
	Name:     "Antigravity",
	BundleID: "com.google.antigravity",
	Bundles:  []string{"Antigravity.app"},
	Exec:     "Antigravity",
	DataDir:  paths.AntigravityDesktopData,
	Override: "DIAL_ANTIGRAVITY_DESKTOP_DATA",
}

// Path finds the installed bundle.
func (a App) Path() (string, error) {
	for _, root := range []string{"/Applications", filepath.Join(paths.Home(), "Applications")} {
		for _, b := range a.Bundles {
			p := filepath.Join(root, b)
			if st, err := os.Stat(p); err == nil && st.IsDir() {
				return p, nil
			}
		}
	}
	out, err := exec.Command("mdfind", "kMDItemCFBundleIdentifier == '"+a.BundleID+"'").Output()
	if err == nil {
		for _, l := range strings.Split(strings.TrimSpace(string(out)), "\n") {
			if strings.HasSuffix(l, ".app") {
				return l, nil
			}
		}
	}
	return "", fmt.Errorf("%s desktop app not found", a.Name)
}

// Installed reports whether the app exists on this machine.
func (a App) Installed() bool {
	if !paths.IsMac() {
		return false
	}
	_, err := a.Path()
	return err == nil
}

func (a App) execPath() string {
	p, err := a.Path()
	if err != nil {
		return ""
	}
	name := a.Exec
	if name == "" {
		name = strings.TrimSuffix(filepath.Base(p), ".app")
	}
	return filepath.Join(p, "Contents", "MacOS", name)
}

func userDataArg(args string) string {
	const flag = "--user-data-dir="
	i := strings.Index(args, flag)
	if i < 0 {
		return ""
	}
	rest := args[i+len(flag):]
	// Paths may contain spaces; the flag is the last argument dial passes,
	// and Chromium switches that follow always start with " --".
	if j := strings.Index(rest, " --"); j >= 0 {
		rest = rest[:j]
	}
	return strings.TrimSpace(rest)
}

func samePath(a, b string) bool {
	ca, err1 := filepath.EvalSymlinks(a)
	cb, err2 := filepath.EvalSymlinks(b)
	if err1 == nil && err2 == nil {
		return ca == cb
	}
	return filepath.Clean(a) == filepath.Clean(b)
}

// PIDs returns main-process pids of the instance using dataDir. The default
// instance is the one launched without --user-data-dir.
func (a App) PIDs(ps []procs.Proc, dataDir string) []int {
	exe := a.execPath()
	if exe == "" {
		return nil
	}
	isDefault := samePath(dataDir, a.DataDir()) && !a.overridden()
	var out []int
	for _, p := range ps {
		if !strings.HasPrefix(p.Args, exe) {
			continue
		}
		// Helpers live under Frameworks/, so a prefix match on the main
		// executable followed by end-of-string or a space is the app itself.
		rest := p.Args[len(exe):]
		if rest != "" && rest[0] != ' ' {
			continue
		}
		ud := userDataArg(rest)
		switch {
		case ud == "" && isDefault:
			out = append(out, p.PID)
		case ud != "" && samePath(ud, dataDir):
			out = append(out, p.PID)
		}
	}
	return out
}

func (a App) Running(dataDir string) bool { return len(a.PIDs(procs.List(), dataDir)) > 0 }

// Instances returns user-data dirs of every running non-default instance.
func (a App) Instances(ps []procs.Proc) []string {
	exe := a.execPath()
	var out []string
	for _, p := range ps {
		if exe == "" || !strings.HasPrefix(p.Args, exe) {
			continue
		}
		rest := p.Args[len(exe):]
		if rest != "" && rest[0] != ' ' {
			continue
		}
		if ud := userDataArg(rest); ud != "" && (a.overridden() || !samePath(ud, a.DataDir())) {
			out = append(out, ud)
		}
	}
	return out
}

// Instance is one running copy of the app and the user-data dir it uses.
type Instance struct {
	PID     int
	Dir     string
	Default bool // the app's normal window (no --user-data-dir)
}

// RunningInstances lists every running main process of the app.
func (a App) RunningInstances(ps []procs.Proc) []Instance {
	exe := a.execPath()
	if exe == "" {
		return nil
	}
	var out []Instance
	for _, p := range ps {
		if !strings.HasPrefix(p.Args, exe) {
			continue
		}
		rest := p.Args[len(exe):]
		if rest != "" && rest[0] != ' ' {
			continue
		}
		ud := userDataArg(rest)
		in := Instance{PID: p.PID, Dir: ud}
		switch {
		case ud == "" && a.overridden():
			continue // the real app; never part of an overridden (test) world
		case ud == "":
			in.Dir, in.Default = a.DataDir(), true
		default:
			in.Default = samePath(ud, a.DataDir())
		}
		out = append(out, in)
	}
	return out
}

// childPIDs lists direct children of pid (Codex keeps an app-server child).
func childPIDs(pid int) []int {
	out, err := exec.Command("pgrep", "-P", fmt.Sprint(pid)).Output()
	if err != nil {
		return nil
	}
	var kids []int
	for _, f := range strings.Fields(string(out)) {
		var k int
		if _, err := fmt.Sscan(f, &k); err == nil {
			kids = append(kids, k)
		}
	}
	return kids
}

// Quit closes the instance using dataDir and waits for it to exit.
func (a App) Quit(dataDir string, timeout time.Duration) error {
	ps := procs.List()
	pids := a.PIDs(ps, dataDir)
	if len(pids) == 0 {
		return nil
	}
	var kids []int
	for _, pid := range pids {
		kids = append(kids, childPIDs(pid)...)
	}
	onlyDefault := samePath(dataDir, a.DataDir()) && !a.overridden() && len(a.Instances(ps)) == 0
	if onlyDefault {
		// AppleScript quit runs the app's own quit path (flushes cookies,
		// LevelDB). It is ambiguous once extra instances run, so then we
		// fall back to SIGTERM, which Chromium also handles gracefully.
		_ = exec.Command("osascript", "-e", fmt.Sprintf(`tell application id "%s" to quit`, a.BundleID)).Run()
	} else {
		for _, pid := range pids {
			_ = syscall.Kill(pid, syscall.SIGTERM)
		}
	}
	deadline := time.Now().Add(timeout)
	for time.Now().Before(deadline) {
		if len(a.PIDs(procs.List(), dataDir)) == 0 {
			for _, k := range kids {
				_ = syscall.Kill(k, syscall.SIGTERM)
			}
			time.Sleep(300 * time.Millisecond)
			return nil
		}
		time.Sleep(200 * time.Millisecond)
	}
	return fmt.Errorf("%s did not quit within %s; close it and retry", a.Name, timeout)
}

// Launch starts the instance using dataDir, or brings it to the front when
// it already runs. Claude Desktop takes no single-instance lock, so a second
// process on the same data dir would fight over its cookie and LevelDB
// stores; that never happens. `open -n` is always used because a plain
// `open -a` just focuses whichever instance of the app is already running,
// which is how the main window used to fail to come back.
func (a App) Launch(dataDir string, env map[string]string) error {
	if pids := a.PIDs(procs.List(), dataDir); len(pids) > 0 {
		return Activate(pids[0])
	}
	path, err := a.Path()
	if err != nil {
		return err
	}
	isDefault := samePath(dataDir, a.DataDir()) && !a.overridden()
	args := []string{"-n"}
	for k, v := range env {
		args = append(args, "--env", k+"="+v)
	}
	args = append(args, "-a", path)
	if !isDefault {
		args = append(args, "--args", "--user-data-dir="+dataDir)
	}
	cmd := exec.Command("/usr/bin/open", args...)
	var cleanEnv []string
	for _, kv := range os.Environ() {
		if strings.HasPrefix(kv, "ELECTRON_RUN_AS_NODE=") {
			continue
		}
		cleanEnv = append(cleanEnv, kv)
	}
	cmd.Env = cleanEnv
	if out, err := cmd.CombinedOutput(); err != nil {
		return fmt.Errorf("open %s: %v %s", a.Name, err, strings.TrimSpace(string(out)))
	}
	return nil
}

// WaitRunning polls until the instance using dataDir is up.
func (a App) WaitRunning(dataDir string, timeout time.Duration) bool {
	deadline := time.Now().Add(timeout)
	for {
		if a.Running(dataDir) {
			return true
		}
		if time.Now().After(deadline) {
			return false
		}
		time.Sleep(250 * time.Millisecond)
	}
}

// Focus brings the instance using dataDir to the front.
func (a App) Focus(dataDir string) error {
	pids := a.PIDs(procs.List(), dataDir)
	if len(pids) == 0 {
		return errors.New("not running")
	}
	return Activate(pids[0])
}

// PID returns the main process of the instance using dataDir, or 0.
func (a App) PID(dataDir string) int {
	if pids := a.PIDs(procs.List(), dataDir); len(pids) > 0 {
		return pids[0]
	}
	return 0
}

// dialApp finds Dial.app's executable, which can activate a specific
// process natively (no Automation permission needed).
func dialApp() string {
	var cands []string
	if exe, err := os.Executable(); err == nil {
		if real, err := filepath.EvalSymlinks(exe); err == nil {
			// …/Dial.app/Contents/Helpers/dial → …/Dial.app/Contents/MacOS/Dial
			cands = append(cands, filepath.Join(filepath.Dir(filepath.Dir(real)), "MacOS", "Dial"))
		}
	}
	cands = append(cands, "/Applications/Dial.app/Contents/MacOS/Dial", filepath.Join(paths.Home(), "Applications", "Dial.app", "Contents", "MacOS", "Dial"))
	for _, c := range cands {
		if st, err := os.Stat(c); err == nil && !st.IsDir() {
			return c
		}
	}
	return ""
}

// Activate brings process pid to the front: one specific instance, even
// when several of the same app run.
func Activate(pid int) error {
	if helper := dialApp(); helper != "" {
		cmd := exec.Command(helper, "--activate-pid", strconv.Itoa(pid))
		if cmd.Run() == nil {
			return nil
		}
	}
	script := fmt.Sprintf(`tell application "System Events" to set frontmost of (first process whose unix id is %d) to true`, pid)
	return exec.Command("osascript", "-e", script).Run()
}
