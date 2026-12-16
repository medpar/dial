package main

import (
	"context"
	"fmt"
	"sort"
	"time"

	"github.com/medpar/dial/internal/core"
	"github.com/medpar/dial/internal/state"
	"github.com/medpar/dial/internal/ui"
	"github.com/medpar/dial/internal/usage"
	"github.com/medpar/dial/internal/vault"
)

type UseResult struct {
	OK            bool               `json:"ok"`
	Provider      string             `json:"provider"`
	Profile       string             `json:"profile"`
	Label         string             `json:"label"`
	CLI           string             `json:"cli"`     // ok | skipped | error text
	Desktop       string             `json:"desktop"` // ok | skipped: … | needs_reload | error text
	PendingReload bool               `json:"pending_reload,omitempty"`
	Remotes       []state.SyncResult `json:"remotes,omitempty"`
	Warnings      []string           `json:"warnings,omitempty"`
}

func cmdUse(args []string) {
	o := parse(args)
	if len(o.pos) == 0 {
		dief("usage: dial use <account> [--cli|--desktop] [--focus|--show] [--no-remote] [--no-restart] [--reload] [--force]")
	}
	c := core.New()
	p, err := c.Vault.Resolve(o.pos[0], "")
	die(err)
	res := switchTo(c, p, o)
	if o.has("json") {
		printJSON(res)
		return
	}
	reportUse(res)
	if !res.OK {
		ui.Fatal(fmt.Errorf("switch incomplete"))
	}
}

func switchTo(c *core.Core, p vault.Profile, o opts) UseResult {
	ctx := context.Background()
	res := UseResult{Provider: string(p.Provider), Profile: p.ID, Label: p.Display(), OK: true}

	// Refuse switching to an authoritatively expired token matching the current
	// fingerprint unless --force is passed.
	if !o.has("force") {
		if r, ok := usage.LoadCache().Get(p.Ref()); ok && r.IsExpiredFor(c.ProfileTokenFP(p)) {
			res.OK = false
			res.CLI = fmt.Sprintf("%s's session expired; sign in again (or pass --force)", p.Display())
			return res
		}
	}

	onlyCLI, onlyDesktop := o.has("cli"), o.has("desktop", "app")
	doCLI := !onlyDesktop
	doDesktop := !onlyCLI && c.Config.SwitchDesktop
	if onlyDesktop {
		doDesktop = true
	}

	if p.Provider == vault.Codex && c.CodexDesktopStatus().Installed {
		for _, w := range c.CodexDesktopStatus().Windows {
			if w == p.ID {
				res.OK = false
				res.CLI = p.Display() + " is open in its own Codex window; close that window first"
				return res
			}
		}
	}

	if doCLI || ((p.Provider == vault.Codex || p.Provider == vault.Antigravity) && doDesktop) {
		if err := c.Use(ctx, p); err != nil {
			res.OK, res.CLI = false, err.Error()
		} else {
			res.CLI = "ok"
		}
	} else {
		res.CLI = "skipped"
	}

	switch {
	case !doDesktop:
		res.Desktop = "skipped"
	case p.Provider == vault.Codex:
		if res.CLI != "ok" {
			res.Desktop = "skipped"
		} else if o.has("no-restart") || !c.Config.RestartApps {
			res.Desktop = "ok (restart Codex app to apply)"
		} else if err := c.RestartCodexApp(); err != nil {
			res.Desktop = err.Error()
		} else {
			res.Desktop = "ok"
		}
	case p.Provider == vault.Claude:
		res.Desktop = applyClaudeDesktop(c, p, o, onlyDesktop, &res)
	case p.Provider == vault.Antigravity:
		if res.CLI != "ok" {
			res.Desktop = "skipped"
		} else {
			ast := c.AntigravityDesktopStatus()
			shouldReload := (o.has("reload") || c.Config.AutoReloadAntigravity) && !o.has("no-restart")
			if ast.Running && shouldReload {
				rr := c.ReloadAntigravity(false)
				if rr.OK {
					res.Desktop = "ok"
				} else {
					res.Desktop = rr.Message
				}
			} else if ast.Running {
				res.Desktop = "needs_reload"
				res.PendingReload = true
				_ = state.Update(func(s *state.State) {
					s.PendingReload["antigravity"] = time.Now().UTC()
				})
			} else {
				res.Desktop = "skipped: Antigravity not running"
			}
		}
	}

	if res.CLI == "ok" && !o.has("no-remote", "local") {
		res.Remotes = c.SyncRemotes(ctx, p)
	}
	c.FollowExternalChanges(ctx)
	res.Warnings = c.Warnings
	return res
}

func applyClaudeDesktop(c *core.Core, p vault.Profile, o opts, swap bool, res *UseResult) string {
	if !c.ClaudeDesktopStatus().Installed {
		return "skipped: Claude Desktop not installed"
	}
	w := c.WhereDesktop(p)
	switch {
	case swap:
		switch w.Kind {
		case "none":
			res.OK = false
			return "no Claude Desktop sign-in for this account yet"
		case "window":
			res.OK = false
			return p.Display() + " is open in its own window; close it before making it the main window"
		}
		if err := c.SwitchClaudeDesktop(p); err != nil {
			res.OK = false
			return err.Error()
		}
		return "ok"
	case o.has("show"):
		if _, err := c.ShowDesktop(p); err != nil {
			if w.Kind == "none" {
				return "skipped: no Desktop sign-in yet"
			}
			return err.Error()
		}
		return "ok"
	case o.has("focus"):
		focused, err := c.FocusDesktop(p)
		if err != nil {
			return err.Error()
		}
		if focused {
			return "ok"
		}
		return "skipped: window not open"
	}
	return "skipped"
}

func reportUse(res UseResult) {
	if res.CLI == "ok" {
		ui.OK(fmt.Sprintf("%s → %s", res.Provider, ui.Bold(res.Label)))
	} else if res.CLI != "skipped" {
		fmt.Println(ui.Red("✗ ") + "CLI: " + res.CLI)
	}
	switch {
	case res.Desktop == "ok":
		ui.OK(fmt.Sprintf("%s desktop app → %s", res.Provider, ui.Bold(res.Label)))
	case res.Desktop == "needs_reload":
		fmt.Println(ui.Yellow("↻ ") + "Antigravity.app is open — run `dial reload antigravity` (or click Reload) to apply there")
	case res.Desktop == "skipped" || res.Desktop == "":
	case len(res.Desktop) > 8 && res.Desktop[:8] == "skipped:":
		fmt.Println(ui.Dim("· desktop " + res.Desktop))
	case len(res.Desktop) > 2 && res.Desktop[:2] == "ok":
		ui.OK("desktop " + res.Desktop)
	default:
		fmt.Println(ui.Red("✗ ") + "desktop: " + res.Desktop)
	}
	for _, r := range res.Remotes {
		if r.OK {
			ui.OK(fmt.Sprintf("%s → %s", r.Remote, r.Message))
		} else {
			fmt.Println(ui.Yellow("! ") + r.Remote + ": " + r.Message)
		}
	}
	for _, w := range res.Warnings {
		ui.Warn(w)
	}
}

func cmdReload(args []string) {
	o := parse(args)
	target := "antigravity"
	if len(o.pos) > 0 {
		target = o.pos[0]
	}
	prov, ok := vault.ParseProvider(target)
	if !ok {
		dief("usage: dial reload antigravity|codex [--cli]")
	}
	c := core.New()
	switch prov {
	case vault.Antigravity:
		res := c.ReloadAntigravity(o.has("cli"))
		if o.has("json") {
			printJSON(res)
			return
		}
		if !res.OK {
			dief("%s", res.Message)
		}
		ui.OK("Reloaded Antigravity clients")
	case vault.Codex:
		err := c.RestartCodexApp()
		if o.has("json") {
			msg := "ok"
			if err != nil {
				msg = err.Error()
			}
			printJSON(map[string]any{"ok": err == nil, "message": msg})
			return
		}
		die(err)
		ui.OK("Restarted Codex app")
	default:
		dief("reload is supported for antigravity and codex")
	}
}

// cmdCycle switches provider to the next healthy account, or the one with the
// most headroom when best is set (skipping expired and cooling-down profiles).
func cmdCycle(args []string, best bool) {
	o := parse(args)
	if len(o.pos) == 0 {
		dief("usage: dial %s claude|codex|antigravity", map[bool]string{true: "best", false: "next"}[best])
	}
	prov, ok := vault.ParseProvider(o.pos[0])
	if !ok {
		dief("unknown provider %q", o.pos[0])
	}
	c := core.New()
	list, _ := c.Vault.List(prov)
	cache := usage.LoadCache()
	now := time.Now().UTC()
	var usable []vault.Profile
	for _, p := range list {
		if !c.ProfileHasLogin(p) || p.InCooldown(now) {
			continue
		}
		if r, has := cache.Get(p.Ref()); has && r.IsExpiredFor(c.ProfileTokenFP(p)) {
			continue
		}
		usable = append(usable, p)
	}
	if len(usable) == 0 {
		dief("no available %s accounts (all expired or paused)", prov.DisplayName())
	}
	active := c.ActiveID(prov)
	var target vault.Profile
	if best {
		reps := c.Usage(context.Background(), usable, core.UsageOptions{MaxAge: time.Duration(c.Config.UsageTTL) * time.Second})
		type cand struct {
			p    vault.Profile
			peak float64
			w5h  float64
			w7d  float64
		}
		var cands []cand
		for i, p := range usable {
			r := reps[i]
			cd := cand{p: p, peak: r.Max()}
			if r.AuthState == usage.AuthExpired || (r.Error != "" && len(r.Windows) == 0) {
				cd.peak = 1000
			}
			for _, w := range r.Windows {
				if w.WindowSeconds > 0 && w.WindowSeconds <= 6*3600 && w.UsedPercent > cd.w5h {
					cd.w5h = w.UsedPercent
				}
				if w.WindowSeconds >= 6*86400 && w.UsedPercent > cd.w7d {
					cd.w7d = w.UsedPercent
				}
			}
			cands = append(cands, cd)
		}
		sort.SliceStable(cands, func(i, j int) bool {
			if cands[i].peak != cands[j].peak {
				return cands[i].peak < cands[j].peak
			}
			if cands[i].w5h != cands[j].w5h {
				return cands[i].w5h < cands[j].w5h
			}
			return cands[i].w7d < cands[j].w7d
		})
		target = cands[0].p
		if target.ID == active && !o.has("json") {
			ui.OK(fmt.Sprintf("%s already has the most headroom (%.0f%% used)", target.Display(), cands[0].peak))
			return
		}
	} else {
		idx := 0
		for i, p := range usable {
			if p.ID == active {
				idx = (i + 1) % len(usable)
			}
		}
		target = usable[idx]
	}
	res := switchTo(c, target, o)
	if o.has("json") {
		printJSON(res)
		return
	}
	reportUse(res)
}
