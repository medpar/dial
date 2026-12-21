package main

import (
	"bufio"
	"context"
	"fmt"
	"os"
	"strconv"
	"strings"
	"time"

	"github.com/medpar/dial/internal/core"
	"github.com/medpar/dial/internal/ui"
	"github.com/medpar/dial/internal/usage"
	"github.com/medpar/dial/internal/vault"
)

func loginOpts(o opts) core.LoginOptions {
	return core.LoginOptions{
		Email:     o.get("email"),
		SSO:       o.has("sso"),
		Device:    o.has("device", "device-auth", "headless"),
		NoBrowser: o.has("no-browser"),
		Emitter:   makeEmitter(o),
	}
}

func cmdAdd(args []string) {
	o := parse(args, "label", "email")
	emit := makeEmitter(o)
	if len(o.pos) == 0 {
		err := fmt.Errorf("usage: dial add claude|codex|antigravity [--label name] [--email you@x] [--device]")
		if emit != nil {
			emit.DoneErr(err)
			os.Exit(2)
		}
		die(err)
	}
	prov, ok := vault.ParseProvider(o.pos[0])
	if !ok {
		err := fmt.Errorf("unknown provider %q", o.pos[0])
		if emit != nil {
			emit.DoneErr(err)
			os.Exit(1)
		}
		die(err)
	}
	c := core.New()
	label := o.get("label")
	if label == "" && len(o.pos) > 1 {
		label = strings.Join(o.pos[1:], " ")
	}
	if emit == nil && !o.has("json") {
		fmt.Println(ui.Dim("Your current login stays untouched. Pick the account you want to add in your browser."))
	}
	ctx, cancel := signalContext()
	defer cancel()
	opt := loginOpts(o)
	opt.Emitter = emit
	p, created, err := c.Add(ctx, prov, label, opt)
	if emit != nil {
		if err != nil {
			emit.DoneErr(err)
			os.Exit(1)
		}
		verb := "Updated"
		if created {
			verb = "Added"
		}
		emit.DoneOK(fmt.Sprintf("%s %s (%s)", verb, p.Display(), p.Provider.DisplayName()), p)
		return
	}
	die(err)
	if o.has("json") {
		printJSON(map[string]any{"ok": true, "created": created, "profile": p})
		return
	}
	verb := "Updated"
	if created {
		verb = "Added"
	}
	ui.OK(fmt.Sprintf("%s %s (%s %s)", verb, p.Ref(), p.Email, p.Plan))
}

func cmdLogin(args []string) {
	o := parse(args, "email")
	emit := makeEmitter(o)
	if len(o.pos) == 0 {
		err := fmt.Errorf("usage: dial login <account>")
		if emit != nil {
			emit.DoneErr(err)
			os.Exit(2)
		}
		die(err)
	}
	c := core.New()
	p, err := c.Vault.Resolve(o.pos[0], "")
	if err != nil {
		if emit != nil {
			emit.DoneErr(err)
			os.Exit(1)
		}
		die(err)
	}
	wasActive := c.ActiveID(p.Provider) == p.ID
	opt := loginOpts(o)
	opt.Emitter = emit
	if opt.Email == "" {
		opt.Email = p.Email
	}
	ctx, cancel := signalContext()
	defer cancel()
	np, _, err := c.Add(ctx, p.Provider, p.Label, opt)
	if err != nil {
		if emit != nil {
			emit.DoneErr(err)
			os.Exit(1)
		}
		die(err)
	}
	if np.ID != p.ID {
		msg := fmt.Sprintf("signed in as %s (%s), which is a different account than %s", np.Email, np.Ref(), p.Display())
		if emit != nil {
			emit.DoneOK(msg, np)
			return
		}
		ui.Warn(msg)
		return
	}
	if wasActive {
		_ = c.Use(context.Background(), np)
	}
	if emit != nil {
		emit.DoneOK(fmt.Sprintf("Renewed %s", p.Display()), np)
		return
	}
	ui.OK(fmt.Sprintf("Renewed login for %s", p.Ref()))
}

func cmdImport(args []string) {
	o := parse(args)
	src := "all"
	if len(o.pos) > 0 {
		src = o.pos[0]
	}
	c := core.New()
	ctx := context.Background()
	var results []core.ImportResult
	if src == "all" || src == "codex-auth" {
		results = append(results, c.ImportCodexAuthTool()...)
	}
	if src == "cps" || src == "codex-profile-switcher" || (src == "all" && o.has("cps")) {
		results = append(results, c.ImportCPS(ctx, o.has("disable-cps"))...)
	}
	if src == "all" || src == "live" || src == "current" {
		results = append(results, c.ImportLive(ctx)...)
	}
	if results == nil {
		results = []core.ImportResult{}
	}
	if o.has("json") {
		printJSON(results)
		return
	}
	if len(results) == 0 {
		fmt.Println("Nothing to import. Sign in with `dial add claude|codex|antigravity`.")
		return
	}
	for _, r := range results {
		switch {
		case r.Err != nil:
			fmt.Printf("%s %s: %v\n", ui.Yellow("!"), r.Source, r.Err)
		case r.Created:
			ui.OK(fmt.Sprintf("%s → %s (%s)", r.Source, r.Profile.Ref(), r.Profile.Email))
		default:
			fmt.Printf("%s %s → %s already saved\n", ui.Dim("="), r.Source, r.Profile.Ref())
		}
	}
}

func cmdList(args []string) {
	o := parse(args)
	c := core.New()
	all, err := c.Vault.All()
	die(err)
	if o.has("json") {
		printJSON(all)
		return
	}
	for _, prov := range vault.Providers {
		active := c.ActiveID(prov)
		for _, p := range all {
			if p.Provider != prov {
				continue
			}
			mark := "  "
			if p.ID == active {
				mark = ui.Green("● ")
			}
			fmt.Printf("%s%-24s %-34s %s\n", mark, p.Ref(), p.Email, ui.Dim(p.Plan))
		}
	}
}

func cmdRename(args []string) {
	o := parse(args)
	if len(o.pos) < 2 {
		dief("usage: dial rename <account> <new label> [--id]")
	}
	c := core.New()
	p, err := c.Vault.Resolve(o.pos[0], "")
	die(err)
	label := strings.Join(o.pos[1:], " ")
	p.Label = label
	die(c.Vault.Save(p))
	if o.has("id") {
		oldRef := p.Ref()
		die(c.Vault.Rename(p.Provider, p.ID, label))
		cache := usage.LoadCache()
		cache.Delete(oldRef)
		_ = cache.Save()
	}
	if o.has("json") {
		printJSON(map[string]any{"ok": true, "profile": p})
		return
	}
	ui.OK(fmt.Sprintf("%s is now %q", p.Ref(), label))
}

func cmdEdit(args []string) {
	o := parse(args, "label", "note", "color")
	if len(o.pos) == 0 {
		dief("usage: dial edit <account> [--label x] [--note x] [--pin|--unpin] [--color c]")
	}
	c := core.New()
	p, err := c.Vault.Resolve(o.pos[0], "")
	die(err)
	if v, ok := o.flags["label"]; ok {
		p.Label = strings.TrimSpace(v)
	}
	if v, ok := o.flags["note"]; ok {
		p.Note = strings.TrimSpace(v)
	}
	if v, ok := o.flags["color"]; ok {
		p.Color = strings.TrimSpace(v)
	}
	if o.has("pin") {
		p.Pinned = true
	}
	if o.has("unpin") {
		p.Pinned = false
	}
	die(c.Vault.Save(p))
	if o.has("json") {
		printJSON(map[string]any{"ok": true, "profile": p})
		return
	}
	ui.OK("Updated " + p.Ref())
}

func cmdCooldown(args []string) {
	o := parse(args)
	if len(o.pos) < 2 {
		dief("usage: dial cooldown <account> <1h|3h|5h|reset|clear>")
	}
	c := core.New()
	p, err := c.Vault.Resolve(o.pos[0], "")
	die(err)
	val := strings.ToLower(strings.TrimSpace(o.pos[1]))
	if val == "clear" || val == "off" || val == "none" {
		p.CooldownUntil = nil
	} else if val == "reset" {
		r, ok := usage.LoadCache().Get(p.Ref())
		// Pause until every exhausted window has reset; with none
		// exhausted, until the soonest reset.
		var soonest, blocked *time.Time
		if ok {
			for _, w := range r.Windows {
				if w.ResetsAt == nil || !w.ResetsAt.After(time.Now()) {
					continue
				}
				t := *w.ResetsAt
				if w.UsedPercent >= 100 && (blocked == nil || t.After(*blocked)) {
					blocked = &t
				}
				if soonest == nil || t.Before(*soonest) {
					soonest = &t
				}
			}
		}
		if blocked != nil {
			soonest = blocked
		}
		if soonest == nil {
			t := time.Now().UTC().Add(3 * time.Hour)
			soonest = &t
		}
		p.CooldownUntil = soonest
	} else {
		d, err := time.ParseDuration(val)
		if err != nil || d <= 0 {
			dief("invalid duration %q (use e.g. 1h, 3h, 5h, reset, clear)", val)
		}
		t := time.Now().UTC().Add(d)
		p.CooldownUntil = &t
	}
	die(c.Vault.Save(p))
	if o.has("json") {
		printJSON(map[string]any{"ok": true, "cooldown_until": p.CooldownUntil})
		return
	}
	if p.CooldownUntil == nil {
		ui.OK("Cleared pause on " + p.Display())
	} else {
		ui.OK(fmt.Sprintf("Paused %s for %s", p.Display(), ui.Until(*p.CooldownUntil)))
	}
}

func cmdReorder(args []string) {
	o := parse(args)
	if len(o.pos) < 2 {
		dief("usage: dial reorder <provider> <id1,id2,...>")
	}
	prov, ok := vault.ParseProvider(o.pos[0])
	if !ok {
		dief("unknown provider %q", o.pos[0])
	}
	c := core.New()
	ids := strings.Split(o.pos[1], ",")
	for i, id := range ids {
		id = strings.TrimSpace(id)
		if id == "" {
			continue
		}
		if p, err := c.Vault.Get(prov, id); err == nil {
			p.Order = i + 1
			_ = c.Vault.Save(p)
		}
	}
	if o.has("json") {
		printJSON(map[string]any{"ok": true})
		return
	}
	ui.OK("Updated account order for " + prov.DisplayName())
}

func cmdRemove(args []string) {
	o := parse(args)
	if len(o.pos) == 0 {
		dief("usage: dial rm <account> [-y]")
	}
	c := core.New()
	p, err := c.Vault.Resolve(o.pos[0], "")
	die(err)
	if !o.has("y", "yes", "json") {
		fmt.Printf("Remove %s (%s) from dial? The login itself is not revoked. [y/N] ", p.Ref(), p.Email)
		line, _ := bufio.NewReader(os.Stdin).ReadString('\n')
		if !strings.HasPrefix(strings.ToLower(strings.TrimSpace(line)), "y") {
			fmt.Println("Cancelled.")
			return
		}
	}
	die(c.DeleteProfile(p))
	if o.has("json") {
		printJSON(map[string]any{"ok": true, "removed": p.Ref()})
		return
	}
	ui.OK("Removed " + p.Ref())
}

func cmdPrune(args []string) {
	o := parse(args, "days")
	c := core.New()
	days := c.Config.PruneExpiredDays
	if v := o.get("days"); v != "" {
		n, err := strconv.Atoi(v)
		if err != nil || n < 0 {
			dief("invalid --days %q", v)
		}
		days = n
	}
	if days == 0 && o.get("days") == "" {
		days = 5
	}
	// --days 0 or --all removes all currently expired accounts immediately.
	if o.has("all") {
		days = 0
	}
	var pruned []core.PrunedProfile
	if o.has("all") && !o.has("dry-run") {
		cache := usage.LoadCache()
		all, _ := c.Vault.All()
		active := map[vault.Provider]string{}
		for _, prov := range vault.Providers {
			active[prov] = c.ActiveID(prov)
		}
		for _, p := range all {
			if p.ID == active[p.Provider] {
				continue
			}
			r, ok := cache.Get(p.Ref())
			if !c.ProfileHasLogin(p) || (ok && r.IsExpiredFor(c.ProfileTokenFP(p))) {
				es := time.Now().UTC()
				if p.ExpiredSince != nil {
					es = *p.ExpiredSince
				}
				if c.DeleteProfile(p) == nil {
					pruned = append(pruned, core.PrunedProfile{Provider: string(p.Provider), ID: p.ID, Label: p.Display(), Email: p.Email, ExpiredSince: es})
				}
			}
		}
	} else {
		pruned = c.PruneExpired(days, o.has("dry-run"))
	}
	if pruned == nil {
		pruned = []core.PrunedProfile{}
	}
	if o.has("json") {
		printJSON(map[string]any{"ok": true, "dry_run": o.has("dry-run"), "days": days, "pruned": pruned})
		return
	}
	if len(pruned) == 0 {
		fmt.Println(ui.Dim("No expired accounts to remove."))
		return
	}
	verb := "Removed"
	if o.has("dry-run") {
		verb = "Would remove"
	}
	for _, p := range pruned {
		ui.OK(fmt.Sprintf("%s %s:%s (%s)", verb, p.Provider, p.ID, p.Label))
	}
}
