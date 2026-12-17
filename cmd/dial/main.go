// dial switches Claude, Codex and Antigravity accounts across CLIs, desktop
// apps and remote machines, and shows every account's live usage limits.
package main

import (
	"context"
	"encoding/json"
	"fmt"
	"os"
	"os/signal"
	"strings"
	"syscall"

	"github.com/medpar/dial/internal/stream"
	"github.com/medpar/dial/internal/ui"
	"github.com/medpar/dial/internal/vault"
)

var version = "1.0.0"

const usageText = `dial — fast account switcher for Claude, Codex & Antigravity

USAGE
  dial                                status of every account (cached usage)
  dial status [--refresh|--force]     refresh stale (or all) usage first
  dial use <account>                  switch CLI + desktop app (+ remotes)
  dial claude|codex|agy <account>     shorthand for use
  dial next claude|codex|agy          switch to the next healthy account
  dial best claude|codex|agy          switch to the account with most headroom
  dial reload antigravity [--cli]     restart Antigravity.app & recycle agy acp

ACCOUNTS
  dial add claude|codex|agy [--label name] [--email you@x] [--sso] [--device]
  dial login <account>                renew a profile's login in the browser
  dial import [live|codex-auth|cps|all]
  dial ls                             list accounts
  dial rename <account> <label> [--id]
  dial edit <account> [--label x] [--note x] [--pin|--unpin] [--color c]
  dial cooldown <account> <1h|3h|5h|reset|clear>
  dial reorder <provider> <id1,id2,...>
  dial rm <account> [-y]
  dial prune [--days 5] [--dry-run]   remove accounts expired for N+ days

SIDE BY SIDE & DESKTOP
  dial run <account> [-- args]        run claude/codex as <account> in this shell
  dial env <account>                  print exports (eval "$(dial env x)")
  dial open <account>                 open a desktop window signed in as <account>
  dial show <account>                 focus an account's window (opens if closed)
  dial desktop                        desktop app status
  dial desktop add claude             sign another account into Claude Desktop
  dial desktop login <account>        renew an account's Claude Desktop sign-in
  dial desktop use <account>          make <account> the main Claude window
  dial desktop close <account>        gracefully close one account's window

REMOTES (VPS)
  dial remote add <name> <ssh> [--providers claude,codex,agy] [--manual]
  dial remote ls | rm <name> | discover
  dial remote status [name]
  dial remote install <name> [--local-dir dist]
  dial remote seed <name> <account|--all> [--share] [--activate]
  dial remote use <name> <account>
  dial remote rm-account <name> <provider> <key>
  dial remote sync [name]

TOKENS & COST
  dial tokens                         every token spent, by provider/model/account
  dial tokens sync                    re-read logs, remotes and connected APIs
  dial tokens daily|models|accounts|apps|projects|sessions|export
  dial tokens plan <account> --name X --price N   set a subscription
  dial tokens connect anthropic|openai            add official API history
  dial tokens import-csv <file>       import a Claude Team spend report

SYSTEM
  dial usage [account…] [--refresh]   usage only
  dial watch [--interval 60]          live terminal dashboard
  dial waybar                         JSON for waybar/polybar
  dial keepalive                      refresh idle logins & prune expired accounts
  dial follow                         sync external login changes to vault & remotes
  dial doctor                         check setup & health
  dial config [key [value]]           read or update ~/.dial/config.json
  dial completion zsh|bash|fish       print shell completions
  dial version

<account> is an id, label, email, list number (claude:2), or a unique prefix.
Add --json (or --stream-json for login/seed/install) for machine-readable output.
`

func main() {
	args := os.Args[1:]
	if len(args) == 0 {
		cmdStatus(nil)
		return
	}
	cmd, rest := args[0], args[1:]
	switch cmd {
	case "status", "st", "s":
		cmdStatus(rest)
	case "use", "switch", "u":
		cmdUse(rest)
	case "claude", "codex", "antigravity", "agy", "cc", "cx", "ag":
		p, _ := vault.ParseProvider(cmd)
		if len(rest) == 0 {
			cmdStatus([]string{"--provider", string(p)})
			return
		}
		cmdUse(append([]string{string(p) + ":" + rest[0]}, rest[1:]...))
	case "next":
		cmdCycle(rest, false)
	case "best":
		cmdCycle(rest, true)
	case "reload":
		cmdReload(rest)
	case "add", "new":
		cmdAdd(rest)
	case "login", "relogin":
		cmdLogin(rest)
	case "import":
		cmdImport(rest)
	case "ls", "list":
		cmdList(rest)
	case "rename", "mv", "label":
		cmdRename(rest)
	case "edit":
		cmdEdit(rest)
	case "cooldown", "pause":
		cmdCooldown(rest)
	case "reorder":
		cmdReorder(rest)
	case "rm", "remove", "delete":
		cmdRemove(rest)
	case "prune":
		cmdPrune(rest)
	case "run", "exec":
		cmdRun(rest)
	case "env":
		cmdEnv(rest)
	case "open", "window":
		cmdOpen(rest)
	case "show", "focus":
		cmdDesktop(append([]string{"show"}, rest...))
	case "desktop", "app":
		cmdDesktop(rest)
	case "remote", "remotes":
		cmdRemote(rest)
	case "remote-agent":
		cmdRemoteAgent(rest)
	case "usage":
		cmdUsage(rest)
	case "tokens", "tok", "spend":
		cmdTokens(rest)
	case "watch", "top":
		cmdWatch(rest)
	case "waybar", "bar":
		cmdWaybar(rest)
	case "keepalive", "refresh":
		cmdKeepAlive(rest)
	case "follow":
		cmdFollow(rest)
	case "doctor":
		cmdDoctor(rest)
	case "config":
		cmdConfig(rest)
	case "completion":
		cmdCompletion(rest)
	case "version", "--version", "-v":
		fmt.Println("dial " + version)
	case "help", "--help", "-h":
		fmt.Print(usageText)
	default:
		fmt.Fprintf(os.Stderr, "unknown command %q\n\n", cmd)
		fmt.Print(usageText)
		os.Exit(2)
	}
}

func signalContext() (context.Context, context.CancelFunc) {
	return signal.NotifyContext(context.Background(), syscall.SIGINT, syscall.SIGTERM)
}

func makeEmitter(o opts) *stream.Emitter {
	if o.has("stream-json") {
		return stream.NewJSON(os.Stdout)
	}
	return nil
}

// opts is a lightweight flag parser that accepts flags anywhere.
type opts struct {
	pos   []string
	flags map[string]string
	rest  []string // after --
}

func parse(args []string, valued ...string) opts {
	o := opts{flags: map[string]string{}}
	isValued := map[string]bool{}
	for _, v := range valued {
		isValued[v] = true
	}
	for i := 0; i < len(args); i++ {
		a := args[i]
		if a == "--" {
			o.rest = args[i+1:]
			break
		}
		if strings.HasPrefix(a, "-") && len(a) > 1 {
			name := strings.TrimLeft(a, "-")
			if k, v, ok := strings.Cut(name, "="); ok {
				o.flags[k] = v
				continue
			}
			if isValued[name] && i+1 < len(args) {
				o.flags[name] = args[i+1]
				i++
				continue
			}
			o.flags[name] = "true"
			continue
		}
		o.pos = append(o.pos, a)
	}
	return o
}

func (o opts) has(names ...string) bool {
	for _, n := range names {
		if _, ok := o.flags[n]; ok {
			return true
		}
	}
	return false
}

func (o opts) get(name string) string { return o.flags[name] }

func printJSON(v any) {
	enc := json.NewEncoder(os.Stdout)
	enc.SetIndent("", "  ")
	enc.SetEscapeHTML(false)
	_ = enc.Encode(v)
}

func die(err error) {
	if err != nil {
		ui.Fatal(err)
	}
}

func dief(format string, a ...any) { ui.Fatal(fmt.Errorf(format, a...)) }
