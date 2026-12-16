package main

import (
	"context"
	"fmt"
	"os"
	"strings"
	"time"

	"github.com/medpar/dial/internal/core"
	"github.com/medpar/dial/internal/procs"
	"github.com/medpar/dial/internal/state"
	"github.com/medpar/dial/internal/ui"
	"github.com/medpar/dial/internal/usage"
	"github.com/medpar/dial/internal/vault"
)

// Status is the JSON model the macOS app and CLI scripts consume.
type Status struct {
	Version          string           `json:"version"`
	Host             string           `json:"host"`
	GeneratedAt      time.Time        `json:"generated_at"`
	PruneExpiredDays int              `json:"prune_expired_days"`
	Config           state.Config     `json:"config"`
	Providers        []ProviderStatus `json:"providers"`
	Desktop          DesktopInfo      `json:"desktop"`
	Remotes          []RemoteStatus   `json:"remotes,omitempty"`
	Events           []state.Event    `json:"events,omitempty"`
	Warnings         []string         `json:"warnings,omitempty"`
}

type ProviderStatus struct {
	Provider      string          `json:"provider"`
	DisplayName   string          `json:"display_name"`
	Active        string          `json:"active,omitempty"`
	LiveState     string          `json:"live_state"` // active | unsaved | signed_out | unidentified | env | error
	LiveEmail     string          `json:"live_email,omitempty"`
	LiveEnvVar    string          `json:"live_env_var,omitempty"`
	LiveError     string          `json:"live_error,omitempty"`
	CLIInstalled  bool            `json:"cli_installed"`
	RunningCLIs   int             `json:"running_clis"`
	PendingReload bool            `json:"pending_reload,omitempty"`
	Profiles      []ProfileStatus `json:"profiles"`
}

type ProfileStatus struct {
	ID              string          `json:"id"`
	Key             string          `json:"key"`
	Label           string          `json:"label"`
	Email           string          `json:"email,omitempty"`
	Name            string          `json:"name,omitempty"`
	Org             string          `json:"org,omitempty"`
	Plan            string          `json:"plan,omitempty"`
	Note            string          `json:"note,omitempty"`
	Color           string          `json:"color,omitempty"`
	Pinned          bool            `json:"pinned,omitempty"`
	Order           int             `json:"order,omitempty"`
	Active          bool            `json:"active"`
	LoggedIn        bool            `json:"logged_in"`
	AuthState       usage.AuthState `json:"auth_state"`
	AuthError       string          `json:"auth_error,omitempty"`
	Desktop         string          `json:"desktop,omitempty"` // main | window | saved
	DesktopRunning  bool            `json:"desktop_running,omitempty"`
	DesktopPID      int             `json:"desktop_pid,omitempty"`
	ExpiredSince    *time.Time      `json:"expired_since,omitempty"`
	PruneAt         *time.Time      `json:"prune_at,omitempty"`
	CooldownUntil   *time.Time      `json:"cooldown_until,omitempty"`
	LastUsedAt      *time.Time      `json:"last_used_at,omitempty"`
	LastAuthAt      *time.Time      `json:"last_auth_at,omitempty"`
	LastRefreshedAt *time.Time      `json:"last_refreshed_at,omitempty"`
	Usage           *usage.Report   `json:"usage,omitempty"`
}

type DesktopInfo struct {
	Claude      core.DesktopStatus `json:"claude"`
	Codex       core.DesktopStatus `json:"codex"`
	Antigravity core.DesktopStatus `json:"antigravity"`
}

type RemoteStatus struct {
	Name      string                      `json:"name"`
	SSH       string                      `json:"ssh"`
	Dial      string                      `json:"dial,omitempty"`
	Auto      bool                        `json:"auto"`
	Providers []string                    `json:"providers,omitempty"`
	Sync      map[string]state.SyncResult `json:"sync,omitempty"`
}

func buildStatus(c *core.Core, refresh bool, force bool, only vault.Provider) Status {
	host, _ := os.Hostname()
	st := Status{
		Version:          version,
		Host:             host,
		GeneratedAt:      time.Now().UTC(),
		PruneExpiredDays: c.Config.PruneExpiredDays,
		Config:           c.Config,
		Providers:        []ProviderStatus{},
	}
	c.SyncCodexWindows()
	ctx := context.Background()
	if refresh || force {
		c.FollowExternalChanges(ctx)
	}
	st.Desktop.Claude = c.ClaudeDesktopStatus()
	st.Desktop.Codex = c.CodexDesktopStatus()
	st.Desktop.Antigravity = c.AntigravityDesktopStatus()

	deskClaude := map[string]core.DesktopAccount{}
	for _, a := range st.Desktop.Claude.Accounts {
		deskClaude[a.AccountUUID] = a
	}
	codexWindows := map[string]bool{}
	for _, id := range st.Desktop.Codex.Windows {
		codexWindows[id] = true
	}

	var all []vault.Profile
	for _, prov := range vault.Providers {
		if only != "" && prov != only {
			continue
		}
		list, _ := c.Vault.List(prov)
		all = append(all, list...)
	}

	repByRef := map[string]usage.Report{}
	if refresh || force {
		for _, r := range c.Usage(ctx, all, core.UsageOptions{MaxAge: time.Duration(c.Config.UsageTTL) * time.Second, Force: force}) {
			repByRef[r.Provider+":"+r.ProfileID] = r
		}
	} else {
		cache := usage.LoadCache()
		for _, p := range all {
			if r, ok := cache.Get(p.Ref()); ok {
				repByRef[p.Ref()] = r
			}
		}
	}

	psList := procs.List()
	runningCounts := map[vault.Provider]int{
		vault.Claude:      len(procs.ClaudeCLIs(psList)),
		vault.Codex:       len(procs.CodexCLIs(psList)),
		vault.Antigravity: len(procs.AgyProcs(psList)),
	}
	cliBins := map[vault.Provider]string{
		vault.Claude:      "claude",
		vault.Codex:       "codex",
		vault.Antigravity: "agy",
	}

	rtState := state.Load()
	for _, prov := range vault.Providers {
		if only != "" && prov != only {
			continue
		}
		probe := c.ProbeLive(ctx, prov, false)
		_, binErr := core.FindBinary(cliBins[prov])
		ps := ProviderStatus{
			Provider:     string(prov),
			DisplayName:  prov.DisplayName(),
			Active:       probe.ProfileID,
			LiveState:    probe.State,
			LiveEmail:    probe.Email,
			LiveEnvVar:   probe.EnvVar,
			LiveError:    probe.Error,
			CLIInstalled: binErr == nil,
			RunningCLIs:  runningCounts[prov],
			Profiles:     []ProfileStatus{},
		}
		if prov == vault.Antigravity && st.Desktop.Antigravity.PendingReload {
			ps.PendingReload = true
		}

		// Reload profiles so any plan/expired_since updates made by c.Usage appear immediately.
		list, _ := c.Vault.List(prov)
		for _, p := range list {
			loggedIn := c.ProfileHasLogin(p)
			tokFP := c.ProfileTokenFP(p)
			pst := ProfileStatus{
				ID:              p.ID,
				Key:             p.Key(),
				Label:           p.Display(),
				Email:           p.Email,
				Name:            p.Name,
				Org:             p.OrgName,
				Plan:            p.Plan,
				Note:            p.Note,
				Color:           p.Color,
				Pinned:          p.Pinned,
				Order:           p.Order,
				Active:          probe.State == "active" && p.ID == probe.ProfileID,
				LoggedIn:        loggedIn,
				AuthState:       usage.AuthUnknown,
				ExpiredSince:    p.ExpiredSince,
				CooldownUntil:   p.CooldownUntil,
				LastUsedAt:      p.LastUsedAt,
				LastAuthAt:      p.LastAuthAt,
				LastRefreshedAt: p.LastRefreshedAt,
			}
			if !loggedIn {
				pst.AuthState = usage.AuthLoggedOut
			}
			switch prov {
			case vault.Claude:
				if d, ok := deskClaude[p.AccountID]; ok {
					switch {
					case d.Live:
						pst.Desktop = "main"
						pst.DesktopRunning = d.Running
						pst.DesktopPID = d.PID
					case d.Window:
						pst.Desktop = "window"
						pst.DesktopRunning = true
						pst.DesktopPID = d.PID
					case d.Saved:
						pst.Desktop = "saved"
					}
				}
			case vault.Codex:
				if codexWindows[p.ID] {
					pst.Desktop = "window"
					pst.DesktopRunning = true
				} else if pst.Active && st.Desktop.Codex.Installed {
					pst.Desktop = "main"
					pst.DesktopRunning = st.Desktop.Codex.Running
				}
			case vault.Antigravity:
				if pst.Active && st.Desktop.Antigravity.Installed {
					pst.Desktop = "main"
					pst.DesktopRunning = st.Desktop.Antigravity.Running
				}
			}
			if r, hasRep := repByRef[p.Ref()]; hasRep && !r.FetchedAt.IsZero() {
				// Ignore stale reports from a different token fingerprint.
				if r.TokenFP == "" || tokFP == "" || r.TokenFP == tokFP {
					if r.Windows == nil {
						r.Windows = []usage.Window{}
					}
					pst.Usage = &r
					if r.Plan != "" && pst.Plan == "" {
						pst.Plan = r.Plan
					}
					if loggedIn {
						switch {
						case r.IsExpiredFor(tokFP):
							pst.AuthState = usage.AuthExpired
							pst.AuthError = r.Error
						case r.AuthState == usage.AuthOK || (r.Error == "" && len(r.Windows) > 0):
							pst.AuthState = usage.AuthOK
							if r.Error != "" {
								pst.AuthError = r.Error
							}
						case r.AuthState == usage.AuthError:
							pst.AuthState = usage.AuthError
							pst.AuthError = r.Error
						}
					}
				}
			}
			if (pst.AuthState == usage.AuthExpired || pst.AuthState == usage.AuthLoggedOut) && p.ExpiredSince != nil && c.Config.PruneExpiredDays > 0 {
				pa := p.ExpiredSince.Add(time.Duration(c.Config.PruneExpiredDays) * 24 * time.Hour)
				pst.PruneAt = &pa
			}
			ps.Profiles = append(ps.Profiles, pst)
		}
		st.Providers = append(st.Providers, ps)
	}

	for _, r := range c.Config.Remotes {
		rs := RemoteStatus{
			Name:      r.Name,
			SSH:       r.SSH,
			Dial:      r.Dial,
			Auto:      r.Auto,
			Providers: r.Providers,
			Sync:      map[string]state.SyncResult{},
		}
		for _, prov := range vault.Providers {
			if res, ok := rtState.Sync[r.Name+":"+string(prov)]; ok {
				rs.Sync[string(prov)] = res
			}
		}
		st.Remotes = append(st.Remotes, rs)
	}
	if len(rtState.Events) > 30 {
		st.Events = rtState.Events[:30]
	} else {
		st.Events = rtState.Events
	}
	st.Warnings = c.Warnings
	return st
}

func cmdStatus(args []string) {
	o := parse(args, "provider")
	c := core.New()
	prov, _ := vault.ParseProvider(o.get("provider"))
	st := buildStatus(c, o.has("refresh", "r"), o.has("force", "f"), prov)
	if o.has("json") {
		printJSON(st)
		return
	}
	renderStatus(st)
}

func providerTitle(p string) string {
	switch p {
	case "claude":
		return ui.Orange("◖ CLAUDE")
	case "codex":
		return ui.Cyan("◗ CODEX")
	case "antigravity":
		return ui.Blue("◈ ANTIGRAVITY")
	default:
		return strings.ToUpper(p)
	}
}

func renderStatus(st Status) {
	empty := true
	for _, ps := range st.Providers {
		if len(ps.Profiles) == 0 && ps.LiveState != "unsaved" {
			continue
		}
		empty = false
		fmt.Println(ui.Bold(providerTitle(ps.Provider)))
		if ps.LiveState == "unsaved" {
			fmt.Printf("   %s Active login (%s) is not saved in dial yet — run `dial import`\n", ui.Yellow("!"), ps.LiveEmail)
		} else if ps.LiveState == "signed_out" && len(ps.Profiles) > 0 {
			fmt.Printf("   %s %s CLI is currently signed out\n", ui.Dim("·"), ps.DisplayName)
		} else if ps.LiveState == "env" {
			fmt.Printf("   %s Using %s (overrides saved accounts)\n", ui.Yellow("!"), ps.LiveEnvVar)
		}
		if ps.PendingReload {
			fmt.Printf("   %s Antigravity.app is running on the previous account — run `dial reload antigravity`\n", ui.Yellow("↻"))
		}
		labelW := 12
		for _, p := range ps.Profiles {
			if l := len([]rune(p.Label)); l > labelW {
				labelW = l
			}
		}
		if labelW > 32 {
			labelW = 32
		}
		for i, p := range ps.Profiles {
			mark := "  "
			if p.Active {
				mark = ui.Green("● ")
			}
			num := ui.Dim(fmt.Sprintf("%d ", i+1))
			label := ui.Pad(p.Label, labelW)
			if p.Active {
				label = ui.Bold(label)
			}
			meta := p.Plan
			if p.Org != "" && !strings.Contains(strings.ToLower(p.Org), strings.ToLower(strings.Split(p.Email, "@")[0])) {
				meta = p.Org + " · " + meta
			}
			tags := ""
			if p.Pinned {
				tags += " ★"
			}
			switch p.Desktop {
			case "main":
				if p.DesktopRunning {
					tags += ui.Green(" ⌂app")
				} else {
					tags += ui.Dim(" ⌂main")
				}
			case "window":
				tags += ui.Cyan(" ⧉window")
			case "saved":
				tags += ui.Dim(" ⌂saved")
			}
			if p.AuthState == usage.AuthExpired || p.AuthState == usage.AuthLoggedOut {
				if p.PruneAt != nil {
					tags += ui.Red(" expired (removes in " + ui.Until(*p.PruneAt) + ")")
				} else {
					tags += ui.Red(" expired")
				}
			}
			if p.CooldownUntil != nil && time.Now().Before(*p.CooldownUntil) {
				tags += ui.Yellow(" paused " + ui.Until(*p.CooldownUntil))
			}
			fmt.Printf(" %s%s%s  %s%s\n", mark, num, label, ui.Dim(meta), tags)
			renderUsage(p.Usage)
		}
		fmt.Println()
	}
	if empty {
		fmt.Println("No accounts yet. Start with:")
		fmt.Println("  dial import               # import active Claude, Codex & Antigravity logins")
		fmt.Println("  dial add claude           # sign in a Claude account")
		fmt.Println("  dial add codex            # sign in a Codex account")
		fmt.Println("  dial add antigravity      # sign in a Google Antigravity account")
		return
	}
	for _, r := range st.Remotes {
		var parts []string
		for _, prov := range []string{"claude", "codex", "antigravity"} {
			if res, ok := r.Sync[prov]; ok {
				if res.OK {
					parts = append(parts, ui.Green("✓ ")+prov+"→"+res.Message+ui.Dim(" "+ui.Ago(res.At)))
				} else {
					parts = append(parts, ui.Yellow("! ")+prov+": "+res.Message)
				}
			}
		}
		auto := ""
		if !r.Auto {
			auto = ui.Dim(" (manual)")
		}
		line := strings.Join(parts, "  ")
		if line == "" {
			line = ui.Dim("not synced yet")
		}
		fmt.Printf("%s %s%s  %s\n", ui.Dim("⇄"), ui.Bold(r.Name), auto, line)
	}
	for _, w := range st.Warnings {
		ui.Warn(w)
	}
}

func renderUsage(r *usage.Report) {
	indent := "     "
	if r == nil {
		fmt.Println(indent + ui.Dim("usage not fetched yet — dial status --refresh"))
		return
	}
	if len(r.Windows) == 0 && r.Error != "" {
		fmt.Println(indent + ui.Dim(r.Error))
		return
	}
	for _, w := range r.Windows {
		reset := ""
		if w.ResetsAt != nil {
			reset = ui.Dim(fmt.Sprintf("resets in %s (%s)", ui.Until(*w.ResetsAt), ui.When(*w.ResetsAt)))
		}
		pct := ui.Level(w.UsedPercent, fmt.Sprintf("%3.0f%%", w.UsedPercent))
		fmt.Printf("%s%s %s %s  %s\n", indent, ui.Pad(w.Label, 18), ui.Bar(w.UsedPercent, 20), pct, reset)
	}
	var extras []string
	for _, e := range r.Extra {
		extras = append(extras, e.Label+": "+e.Value)
	}
	if len(extras) > 0 {
		fmt.Println(indent + ui.Dim(strings.Join(extras, " · ")))
	}
	if r.Stale && r.Error != "" {
		fmt.Println(indent + ui.Yellow("cached ("+ui.Ago(r.FetchedAt)+"): "+r.Error))
	}
}

func cmdUsage(args []string) {
	o := parse(args)
	c := core.New()
	var profs []vault.Profile
	if len(o.pos) == 0 {
		profs, _ = c.Vault.All()
	}
	for _, ref := range o.pos {
		p, err := c.Vault.Resolve(ref, "")
		die(err)
		profs = append(profs, p)
	}
	reps := c.Usage(context.Background(), profs, core.UsageOptions{MaxAge: time.Duration(c.Config.UsageTTL) * time.Second, Force: o.has("refresh", "r", "force")})
	if o.has("json") {
		printJSON(reps)
		return
	}
	for i, p := range profs {
		fmt.Printf("%s %s %s\n", providerTitle(string(p.Provider)), ui.Bold(p.Display()), ui.Dim(reps[i].Plan))
		r := reps[i]
		renderUsage(&r)
	}
}

func cmdWatch(args []string) {
	o := parse(args, "interval")
	interval := 60 * time.Second
	if v := o.get("interval"); v != "" {
		if d, err := time.ParseDuration(v + "s"); err == nil && d >= 15*time.Second {
			interval = d
		}
	}
	for {
		c := core.New()
		st := buildStatus(c, true, false, "")
		fmt.Print("\x1b[H\x1b[2J")
		fmt.Println(ui.Dim(fmt.Sprintf("dial %s · %s · every %s · ctrl-c to quit", version, time.Now().Format("15:04:05"), interval)))
		fmt.Println()
		renderStatus(st)
		time.Sleep(interval)
	}
}

func cmdWaybar(args []string) {
	c := core.New()
	st := buildStatus(c, true, false, "")
	var text, tip []string
	maxPct := 0.0
	for _, ps := range st.Providers {
		for _, p := range ps.Profiles {
			if p.Usage == nil {
				continue
			}
			line := fmt.Sprintf("%s %s:", ps.Provider, p.Label)
			for _, w := range p.Usage.Windows {
				line += fmt.Sprintf(" %s %.0f%%", w.Label, w.UsedPercent)
			}
			tip = append(tip, line)
			if p.Active {
				m := p.Usage.Max()
				if m > maxPct {
					maxPct = m
				}
				short := map[string]string{"claude": "CL", "codex": "CX", "antigravity": "AG"}[ps.Provider]
				text = append(text, fmt.Sprintf("%s %.0f%%", short, m))
			}
		}
	}
	class := "low"
	switch {
	case maxPct >= 90:
		class = "critical"
	case maxPct >= 75:
		class = "high"
	case maxPct >= 50:
		class = "mid"
	}
	printJSON(map[string]any{"text": strings.Join(text, " · "), "tooltip": strings.Join(tip, "\n"), "class": class, "percentage": int(maxPct)})
}
