package main

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"os"
	"strings"

	"github.com/medpar/dial/internal/core"
	"github.com/medpar/dial/internal/remote"
	"github.com/medpar/dial/internal/state"
	"github.com/medpar/dial/internal/ui"
	"github.com/medpar/dial/internal/vault"
)

func cmdRemote(args []string) {
	o := parse(args, "providers", "dial", "local-dir")
	emit := makeEmitter(o)
	c := core.New()
	sub := "ls"
	if len(o.pos) > 0 {
		sub = o.pos[0]
	}
	ctx, cancel := signalContext()
	defer cancel()

	switch sub {
	case "discover":
		hosts := remote.DiscoverHosts()
		if hosts == nil {
			hosts = []remote.DiscoveredHost{}
		}
		if o.has("json") {
			printJSON(hosts)
			return
		}
		if len(hosts) == 0 {
			fmt.Println("No hosts found in ~/.ssh/config.")
			return
		}
		for _, h := range hosts {
			detail := h.HostName
			if h.User != "" && detail != "" {
				detail = h.User + "@" + detail
			}
			fmt.Printf("  %-20s %s\n", h.Alias, ui.Dim(detail))
		}

	case "add":
		if len(o.pos) < 3 {
			dief("usage: dial remote add <name> <ssh-target> [--providers claude,codex,antigravity] [--manual] [--dial path]")
		}
		r := state.Remote{Name: strings.TrimSpace(o.pos[1]), SSH: strings.TrimSpace(o.pos[2]), Auto: !o.has("manual"), Dial: o.get("dial")}
		if v := o.get("providers"); v != "" {
			for _, part := range strings.Split(v, ",") {
				if p := strings.TrimSpace(part); p != "" {
					r.Providers = append(r.Providers, p)
				}
			}
		}
		cfg := state.LoadConfig()
		replaced := false
		for i, x := range cfg.Remotes {
			if x.Name == r.Name {
				cfg.Remotes[i], replaced = r, true
			}
		}
		if !replaced {
			cfg.Remotes = append(cfg.Remotes, r)
		}
		die(state.SaveConfig(cfg))
		c.Config = cfg
		info, err := c.RemoteInfo(ctx, r)
		if o.has("json") {
			res := map[string]any{"ok": true, "remote": r, "reachable": err == nil}
			if err == nil {
				res["info"] = info
			} else {
				res["error"] = err.Error()
			}
			printJSON(res)
			return
		}
		if err != nil {
			ui.Warn(fmt.Sprintf("Saved %s, but dial is not reachable yet: %v", r.Name, err))
			fmt.Println("Install dial remotely with: dial remote install " + r.Name)
			return
		}
		ui.OK(fmt.Sprintf("Added %s (%s, dial %s, %d accounts)", r.Name, info.Host, info.Version, len(info.Profiles)))

	case "rm", "remove":
		if len(o.pos) < 2 {
			dief("usage: dial remote rm <name>")
		}
		cfg := state.LoadConfig()
		var keep []state.Remote
		for _, x := range cfg.Remotes {
			if x.Name != o.pos[1] {
				keep = append(keep, x)
			}
		}
		cfg.Remotes = keep
		die(state.SaveConfig(cfg))
		if o.has("json") {
			printJSON(map[string]any{"ok": true, "removed": o.pos[1]})
			return
		}
		ui.OK("Removed remote " + o.pos[1])

	case "ls", "list":
		list := c.Config.Remotes
		if list == nil {
			list = []state.Remote{}
		}
		if o.has("json") {
			printJSON(list)
			return
		}
		if len(list) == 0 {
			fmt.Println("No remotes. Add one in Dial → Remotes or `dial remote add vps user@host`.")
			return
		}
		for _, r := range list {
			mode := "follows switches"
			if !r.Auto {
				mode = "manual"
			}
			provs := "all providers"
			if len(r.Providers) > 0 {
				provs = strings.Join(r.Providers, ",")
			}
			fmt.Printf("%-14s %-28s %-18s %s\n", r.Name, r.SSH, mode, ui.Dim(provs))
		}

	case "status":
		targets := c.Config.Remotes
		if len(o.pos) > 1 {
			r, err := c.Remote(o.pos[1])
			die(err)
			targets = []state.Remote{r}
		}
		type remoteCheck struct {
			Name      string           `json:"name"`
			SSH       string           `json:"ssh"`
			Auto      bool             `json:"auto"`
			Providers []string         `json:"providers,omitempty"`
			Reachable bool             `json:"reachable"`
			Error     string           `json:"error,omitempty"`
			Info      *core.RemoteInfo `json:"info,omitempty"`
		}
		var checks []remoteCheck
		for _, r := range targets {
			info, err := c.RemoteInfo(ctx, r)
			if err != nil {
				checks = append(checks, remoteCheck{Name: r.Name, SSH: r.SSH, Auto: r.Auto, Providers: r.Providers, Reachable: false, Error: err.Error()})
				continue
			}
			ic := info
			checks = append(checks, remoteCheck{Name: r.Name, SSH: r.SSH, Auto: r.Auto, Providers: r.Providers, Reachable: true, Info: &ic})
		}
		if o.has("json") {
			if len(o.pos) > 1 && len(checks) == 1 {
				printJSON(checks[0])
			} else {
				if checks == nil {
					checks = []remoteCheck{}
				}
				printJSON(checks)
			}
			return
		}
		local, _ := c.Vault.All()
		for _, ch := range checks {
			if !ch.Reachable {
				fmt.Printf("%s %s (%s): %s\n", ui.Red("✗"), ui.Bold(ch.Name), ch.SSH, ch.Error)
				continue
			}
			info := ch.Info
			fmt.Printf("%s %s %s\n", ui.Bold(ch.Name), info.Host, ui.Dim("dial "+info.Version))
			have := map[string]core.RemoteProfile{}
			for _, rp := range info.Profiles {
				have[rp.Key] = rp
			}
			for _, p := range local {
				rp, ok := have[p.Key()]
				switch {
				case !ok:
					fmt.Printf("   %s %-22s %s\n", ui.Yellow("○"), p.Ref(), ui.Dim("missing"))
				case rp.AuthState == "expired":
					fmt.Printf("   %s %-22s %s\n", ui.Red("✗"), p.Ref(), ui.Red("expired"))
				case rp.Active:
					fmt.Printf("   %s %-22s %s\n", ui.Green("●"), p.Ref(), ui.Green("active"))
				default:
					fmt.Printf("   %s %-22s %s\n", ui.Dim("·"), p.Ref(), ui.Dim("ready"))
				}
				delete(have, p.Key())
			}
			for _, rp := range have {
				fmt.Printf("   %s %s:%-16s %s\n", ui.Dim("·"), rp.Provider, rp.ID, ui.Dim("only on "+ch.Name))
			}
		}

	case "install", "update":
		if len(o.pos) < 2 {
			err := fmt.Errorf("usage: dial remote install <name> [--local-dir dist]")
			if emit != nil {
				emit.DoneErr(err)
				os.Exit(2)
			}
			die(err)
		}
		r, err := c.Remote(o.pos[1])
		if err != nil {
			if emit != nil {
				emit.DoneErr(err)
				os.Exit(1)
			}
			die(err)
		}
		ver, err := c.InstallRemote(ctx, r, o.get("local-dir"), emit)
		if emit != nil {
			if err != nil {
				emit.DoneErr(err)
				os.Exit(1)
			}
			emit.DoneOK(fmt.Sprintf("Installed %s on %s", ver, r.Name), map[string]string{"version": ver})
			return
		}
		die(err)
		if o.has("json") {
			printJSON(map[string]any{"ok": true, "version": ver})
			return
		}
		ui.OK(fmt.Sprintf("Installed %s on %s (keepalive cron configured every 3h)", ver, r.Name))

	case "seed":
		if len(o.pos) < 2 {
			err := fmt.Errorf("usage: dial remote seed <name> <account|--all> [--share] [--activate]")
			if emit != nil {
				emit.DoneErr(err)
				os.Exit(2)
			}
			die(err)
		}
		r, err := c.Remote(o.pos[1])
		if err != nil {
			if emit != nil {
				emit.DoneErr(err)
				os.Exit(1)
			}
			die(err)
		}
		var profs []vault.Profile
		if o.has("all") {
			emit.Status("Checking which accounts are missing on " + r.Name + "…")
			info, err := c.RemoteInfo(ctx, r)
			if err != nil {
				if emit != nil {
					emit.DoneErr(err)
					os.Exit(1)
				}
				die(err)
			}
			have := map[string]bool{}
			for _, rp := range info.Profiles {
				if rp.LoggedIn && rp.AuthState != "expired" {
					have[rp.Key] = true
				}
			}
			all, _ := c.Vault.All()
			for _, p := range all {
				if core.RemoteFollows(r, p.Provider) && !have[p.Key()] {
					profs = append(profs, p)
				}
			}
			if len(profs) == 0 {
				msg := r.Name + " already has fresh logins for every account"
				if emit != nil {
					emit.DoneOK(msg, nil)
					return
				}
				ui.OK(msg)
				return
			}
		} else {
			for _, ref := range o.pos[2:] {
				p, err := c.Vault.Resolve(ref, "")
				if err != nil {
					if emit != nil {
						emit.DoneErr(err)
						os.Exit(1)
					}
					die(err)
				}
				profs = append(profs, p)
			}
		}
		var seeded []string
		for _, p := range profs {
			var resp core.ApplyResponse
			if o.has("share") {
				emit.Status(fmt.Sprintf("Sharing %s login to %s…", p.Display(), r.Name))
				resp, err = c.Share(ctx, r, p, o.has("activate"))
			} else {
				emit.Status(fmt.Sprintf("Sign in as %s (%s) in your browser for %s…", p.Email, p.Provider.DisplayName(), r.Name))
				if emit == nil && !o.has("json") {
					fmt.Printf("%s Minting separate %s login for %s — sign in as %s\n", ui.Cyan("→"), p.Provider.DisplayName(), r.Name, ui.Bold(p.Email))
				}
				opt := loginOpts(o)
				opt.Emitter = emit
				resp, err = c.Seed(ctx, r, p, opt, o.has("activate"))
			}
			if err != nil {
				if emit != nil && len(profs) == 1 {
					emit.DoneErr(err)
					os.Exit(1)
				}
				if emit == nil {
					fmt.Printf("%s %s: %v\n", ui.Red("✗"), p.Ref(), err)
				} else {
					emit.Status(fmt.Sprintf("Failed %s: %v", p.Display(), err))
				}
				continue
			}
			if !resp.OK {
				if emit != nil && len(profs) == 1 {
					emit.DoneErr(fmt.Errorf("%s", resp.Message))
					os.Exit(1)
				}
				if emit == nil {
					fmt.Printf("%s %s: %s\n", ui.Red("✗"), p.Ref(), resp.Message)
				}
				continue
			}
			seeded = append(seeded, p.Ref())
			if emit == nil && !o.has("json") {
				ui.OK(fmt.Sprintf("%s now has its own login for %s", r.Name, p.Display()))
			}
		}
		if emit != nil {
			emit.DoneOK(fmt.Sprintf("Seeded %d account(s) to %s", len(seeded), r.Name), map[string]any{"seeded": seeded})
		} else if o.has("json") {
			printJSON(map[string]any{"ok": len(seeded) > 0, "seeded": seeded})
		}

	case "use", "switch":
		if len(o.pos) < 3 {
			dief("usage: dial remote use <name> <account>")
		}
		r, err := c.Remote(o.pos[1])
		die(err)
		p, err := c.Vault.Resolve(o.pos[2], "")
		die(err)
		res := c.RemoteUse(ctx, r, p)
		if o.has("json") {
			printJSON(res)
			return
		}
		if res.OK {
			ui.OK(fmt.Sprintf("%s %s → %s", r.Name, p.Provider.DisplayName(), res.Message))
		} else {
			dief("%s: %s", r.Name, res.Message)
		}

	case "rm-account":
		if len(o.pos) < 4 {
			dief("usage: dial remote rm-account <name> <provider> <key>")
		}
		r, err := c.Remote(o.pos[1])
		die(err)
		prov, ok := vault.ParseProvider(o.pos[2])
		if !ok {
			dief("unknown provider %q", o.pos[2])
		}
		resp, err := c.RemoteRemoveProfile(ctx, r, prov, o.pos[3])
		if o.has("json") {
			if err != nil {
				printJSON(map[string]any{"ok": false, "message": err.Error()})
				return
			}
			printJSON(resp)
			return
		}
		die(err)
		if !resp.OK {
			dief("%s", resp.Message)
		}
		ui.OK("Removed account from " + r.Name)

	case "sync":
		var targets []state.Remote
		if len(o.pos) > 1 {
			r, err := c.Remote(o.pos[1])
			die(err)
			r.Auto = true
			targets = []state.Remote{r}
		} else {
			for _, r := range c.Config.Remotes {
				rc := r
				rc.Auto = true
				targets = append(targets, rc)
			}
		}
		c.Config.Remotes = targets
		var all []state.SyncResult
		for _, prov := range vault.Providers {
			id := c.ActiveID(prov)
			if id == "" {
				continue
			}
			p, err := c.Vault.Get(prov, id)
			if err != nil {
				continue
			}
			all = append(all, c.SyncRemotes(ctx, p)...)
		}
		if o.has("json") {
			if all == nil {
				all = []state.SyncResult{}
			}
			printJSON(all)
			return
		}
		if len(all) == 0 {
			fmt.Println(ui.Dim("Nothing to sync."))
			return
		}
		for _, res := range all {
			if res.OK {
				ui.OK(res.Remote + ": " + res.Message)
			} else {
				fmt.Println(ui.Yellow("! ") + res.Remote + ": " + res.Message)
			}
		}

	default:
		dief("unknown remote command %q", sub)
	}
}

// cmdRemoteAgent runs on a remote host over SSH, reading JSON on stdin and
// printing JSON on stdout. It never prints secrets.
func cmdRemoteAgent(args []string) {
	if len(args) == 0 {
		os.Exit(2)
	}
	c := core.New()
	switch args[0] {
	case "info":
		printJSON(c.Info(version))
	case "tokens":
		cmdRemoteAgentTokens()
	case "apply":
		data, err := io.ReadAll(io.LimitReader(os.Stdin, 2<<20))
		if err != nil {
			printJSON(core.ApplyResponse{Message: err.Error()})
			os.Exit(1)
		}
		var req core.ApplyRequest
		if err := json.Unmarshal(data, &req); err != nil {
			printJSON(core.ApplyResponse{Message: "bad request: " + err.Error()})
			os.Exit(1)
		}
		resp := c.Apply(context.Background(), req)
		if resp.OK && len(c.Warnings) > 0 {
			resp.Message = strings.Join(c.Warnings, "; ")
		}
		printJSON(resp)
		if !resp.OK {
			os.Exit(1)
		}
	default:
		os.Exit(2)
	}
}
