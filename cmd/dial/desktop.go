package main

import (
	"fmt"
	"os"

	"github.com/medpar/dial/internal/core"
	"github.com/medpar/dial/internal/desktop"
	"github.com/medpar/dial/internal/ui"
	"github.com/medpar/dial/internal/vault"
)

func cmdOpen(args []string) {
	o := parse(args)
	if len(o.pos) == 0 {
		dief("usage: dial open <account>")
	}
	c := core.New()
	p, err := c.Vault.Resolve(o.pos[0], "")
	die(err)
	switch p.Provider {
	case vault.Claude:
		err = c.OpenClaudeWindow(p)
	case vault.Codex:
		err = c.OpenCodexWindow(p)
	case vault.Antigravity:
		_, err = c.ShowDesktop(p)
	}
	if o.has("json") {
		msg := "ok"
		if err != nil {
			msg = err.Error()
		}
		printJSON(map[string]any{"ok": err == nil, "message": msg})
		return
	}
	die(err)
	ui.OK(fmt.Sprintf("Opened %s window as %s", p.Provider.DisplayName(), ui.Bold(p.Display())))
}

func cmdDesktop(args []string) {
	o := parse(args)
	emit := makeEmitter(o)
	c := core.New()
	sub := ""
	if len(o.pos) > 0 {
		sub = o.pos[0]
	}
	switch sub {
	case "", "status":
		cs, xs, as := c.ClaudeDesktopStatus(), c.CodexDesktopStatus(), c.AntigravityDesktopStatus()
		if o.has("json") {
			printJSON(DesktopInfo{Claude: cs, Codex: xs, Antigravity: as})
			return
		}
		fmtState := func(installed, running bool) string {
			if !installed {
				return ui.Dim("not installed")
			}
			if running {
				return ui.Green("running")
			}
			return ui.Dim("closed")
		}
		fmt.Printf("%s %s\n", ui.Bold(providerTitle("claude")+" Desktop"), fmtState(cs.Installed, cs.Running))
		for _, a := range cs.Accounts {
			tag := ui.Dim("saved")
			if a.Live {
				tag = ui.Green("main window")
			} else if a.Window {
				tag = ui.Cyan("own window")
			}
			fmt.Printf("   %-36s %s\n", a.Label, tag)
		}
		fmt.Printf("%s %s %s\n", ui.Bold(providerTitle("codex")+" Desktop"), fmtState(xs.Installed, xs.Running), ui.Dim("(shares CLI login)"))
		for _, w := range xs.Windows {
			fmt.Printf("   %-36s %s\n", w, ui.Cyan("own window"))
		}
		fmt.Printf("%s %s %s\n", ui.Bold(providerTitle("antigravity")), fmtState(as.Installed, as.Running), ui.Dim("(shares unified session)"))

	case "add", "login":
		prov := vault.Claude
		var expect vault.Profile
		if len(o.pos) > 1 {
			if p, ok := vault.ParseProvider(o.pos[1]); ok {
				prov = p
			} else if sub == "login" {
				p, err := c.Vault.Resolve(o.pos[1], vault.Claude)
				if err != nil {
					if emit != nil {
						emit.DoneErr(err)
						os.Exit(1)
					}
					die(err)
				}
				expect = p
			}
		}
		if prov != vault.Claude {
			err := fmt.Errorf("%s Desktop shares the CLI login; use `dial add %s`", prov.DisplayName(), prov)
			if emit != nil {
				emit.DoneErr(err)
				os.Exit(1)
			}
			die(err)
		}
		ctx, cancel := signalContext()
		defer cancel()
		opt := core.SigninOptions{
			Ctx:      ctx,
			Expect:   expect.AccountID,
			NoWindow: o.has("no-window"),
			Progress: func(s string) {
				if emit != nil {
					emit.Status(s)
				} else if !o.has("json") {
					fmt.Println(ui.Cyan("→ ") + s)
				}
			},
		}
		acct, err := c.AddClaudeDesktop(opt)
		if emit != nil {
			if err != nil {
				emit.DoneErr(err)
				os.Exit(1)
			}
			emit.DoneOK("Saved Claude Desktop sign-in for "+acct.Label, acct)
			return
		}
		if o.has("json") {
			msg := "ok"
			if err != nil {
				msg = err.Error()
			}
			printJSON(map[string]any{"ok": err == nil, "message": msg, "account": acct})
			return
		}
		die(err)
		ui.OK(fmt.Sprintf("Saved Claude Desktop login for %s", ui.Bold(acct.Label)))

	case "use", "switch":
		if len(o.pos) < 2 {
			dief("usage: dial desktop use <account>")
		}
		p, err := c.Vault.Resolve(o.pos[1], "")
		die(err)
		res := switchTo(c, p, parse([]string{"--desktop", "--no-remote"}))
		if o.has("json") {
			printJSON(res)
			return
		}
		reportUse(res)

	case "where":
		if len(o.pos) < 2 {
			dief("usage: dial desktop where <account> [--json]")
		}
		p, err := c.Vault.Resolve(o.pos[1], "")
		die(err)
		w := c.WhereDesktop(p)
		if o.has("json") {
			printJSON(w)
			return
		}
		fmt.Printf("%s %s", p.Ref(), w.Kind)
		if w.Running {
			fmt.Printf(" (pid %d)", w.PID)
		}
		fmt.Println()

	case "show":
		if len(o.pos) < 2 {
			dief("usage: dial desktop show <account>")
		}
		p, err := c.Vault.Resolve(o.pos[1], "")
		die(err)
		w, err := c.ShowDesktop(p)
		if o.has("json") {
			msg := "ok"
			if err != nil {
				msg = err.Error()
			}
			printJSON(map[string]any{"ok": err == nil, "message": msg, "where": w})
			return
		}
		die(err)

	case "close":
		if len(o.pos) < 2 {
			dief("usage: dial desktop close <account>")
		}
		p, err := c.Vault.Resolve(o.pos[1], "")
		die(err)
		err = c.CloseDesktop(p)
		if o.has("json") {
			msg := "ok"
			if err != nil {
				msg = err.Error()
			}
			printJSON(map[string]any{"ok": err == nil, "message": msg})
			return
		}
		die(err)
		ui.OK("Closed " + p.Display() + " window")

	case "accounts":
		printJSON(desktop.ParkedClaude())

	default:
		dief("unknown desktop command %q", sub)
	}
}
