package main

import (
	"context"
	"encoding/json"
	"fmt"
	"os/exec"
	"strconv"
	"strings"

	"github.com/medpar/dial/internal/antigravity"
	"github.com/medpar/dial/internal/claude"
	"github.com/medpar/dial/internal/core"
	"github.com/medpar/dial/internal/desktop"
	"github.com/medpar/dial/internal/keychain"
	"github.com/medpar/dial/internal/paths"
	"github.com/medpar/dial/internal/procs"
	"github.com/medpar/dial/internal/state"
	"github.com/medpar/dial/internal/tokens"
	"github.com/medpar/dial/internal/ui"
)

func cmdKeepAlive(args []string) {
	o := parse(args)
	c := core.New()
	c.SyncCodexWindows()
	c.FollowExternalChanges(context.Background())
	res := c.KeepAlive(context.Background())
	// Index new token usage while the apps' own transcripts still exist
	// (Claude Code, for one, deletes old ones); a busy index is left alone.
	_, _ = tokens.RefreshLocal(context.Background(), tokens.Options{Workers: 2}, 0)
	if o.has("json") {
		printJSON(res)
		return
	}
	if len(res.Refreshed) > 0 {
		ui.OK("Refreshed " + strings.Join(res.Refreshed, ", "))
	}
	if len(res.Expired) > 0 {
		ui.Warn("Expired (sign in again): " + strings.Join(res.Expired, ", "))
	}
	if len(res.Pruned) > 0 {
		var names []string
		for _, p := range res.Pruned {
			names = append(names, p.Provider+":"+p.ID)
		}
		ui.OK("Pruned expired accounts: " + strings.Join(names, ", "))
	}
	if len(res.Refreshed) == 0 && len(res.Expired) == 0 && len(res.Pruned) == 0 {
		fmt.Println(ui.Dim("All stored logins are fresh."))
	}
}

func cmdFollow(args []string) {
	o := parse(args)
	c := core.New()
	res := c.FollowExternalChanges(context.Background())
	if o.has("json") {
		if res == nil {
			res = []state.SyncResult{}
		}
		printJSON(map[string]any{"synced": res})
		return
	}
	if len(res) == 0 {
		fmt.Println(ui.Dim("No account changes to follow."))
	}
	for _, r := range res {
		if r.OK {
			ui.OK(r.Remote + ": " + r.Message)
		} else {
			fmt.Println(ui.Yellow("! ") + r.Remote + ": " + r.Message)
		}
	}
}

type doctorCheck struct {
	OK     bool   `json:"ok"`
	Label  string `json:"label"`
	Detail string `json:"detail"`
	Group  string `json:"group"`
}

func cmdDoctor(args []string) {
	o := parse(args)
	c := core.New()
	var checks []doctorCheck
	add := func(group string, ok bool, label, detail string) {
		checks = append(checks, doctorCheck{Group: group, OK: ok, Label: label, Detail: detail})
	}
	for _, pair := range [][2]string{{"claude", "Claude CLI"}, {"codex", "Codex CLI"}, {"agy", "Antigravity CLI (agy)"}} {
		p, err := core.FindBinary(pair[0])
		if err != nil {
			add("cli", false, pair[1], "not found")
			continue
		}
		out, _ := exec.Command(p, "--version").Output()
		add("cli", true, pair[1], strings.TrimSpace(string(out))+" · "+p)
	}
	if keychain.Available() {
		_, err := keychain.Get(claude.DefaultTarget().KeychainService(), "")
		add("auth", err == nil || err == keychain.ErrNotFound, "macOS Keychain (Claude)", "readable")
		_, err = antigravity.DefaultTarget().Read()
		add("auth", err == nil || err == antigravity.ErrNoLogin, "Antigravity Store", antigravity.DefaultTarget().Describe())
	} else {
		add("auth", true, "Antigravity Store", antigravity.DefaultTarget().Describe())
	}
	for _, cli := range procs.ClaudeCLIs(procs.List()) {
		if cli.Version != "" && procs.VersionLess(cli.Version, core.MinLiveSwapVersion) {
			add("cli", false, "Running Claude Code", fmt.Sprintf("pid %d is %s; update to ≥ %s for live session switching", cli.PID, cli.Version, core.MinLiveSwapVersion))
			break
		}
	}
	if paths.IsMac() {
		for _, app := range []desktop.App{desktop.Claude, desktop.Codex, desktop.Antigravity} {
			p, err := app.Path()
			if err != nil {
				add("desktop", false, app.Name+" App", "not installed")
				continue
			}
			add("desktop", true, app.Name+" App", p)
		}
	}
	all, _ := c.Vault.All()
	add("vault", len(all) > 0, "Stored accounts", strconv.Itoa(len(all))+" in "+paths.DialHome())
	if !o.has("local") {
		for _, r := range c.Config.Remotes {
			info, err := c.RemoteInfo(context.Background(), r)
			if err != nil {
				add("remote", false, "Remote "+r.Name, err.Error())
				continue
			}
			add("remote", true, "Remote "+r.Name, fmt.Sprintf("%s · dial %s · %d accounts", info.Host, info.Version, len(info.Profiles)))
		}
	}
	if o.has("json") {
		printJSON(map[string]any{"version": version, "home": paths.DialHome(), "checks": checks})
		return
	}
	fmt.Println(ui.Bold("dial " + version + "  ·  " + paths.DialHome()))
	for _, ch := range checks {
		mark := ui.Green("✓")
		if !ch.OK {
			mark = ui.Yellow("!")
		}
		fmt.Printf("%s %-24s %s\n", mark, ch.Label, ui.Dim(ch.Detail))
	}
}

func cmdConfig(args []string) {
	o := parse(args)
	cfg := state.LoadConfig()
	if len(o.pos) == 0 {
		printJSON(cfg)
		return
	}
	key := o.pos[0]
	var m map[string]any
	b, _ := json.Marshal(cfg)
	_ = json.Unmarshal(b, &m)
	if len(o.pos) == 1 {
		v, ok := m[key]
		if !ok {
			dief("unknown key %q", key)
		}
		printJSON(v)
		return
	}
	// Accept any config field defined in state.Config.
	var defaults map[string]any
	db, _ := json.Marshal(state.DefaultConfig())
	_ = json.Unmarshal(db, &defaults)
	if _, ok := defaults[key]; !ok {
		dief("unknown key %q", key)
	}
	var val any
	if err := json.Unmarshal([]byte(o.pos[1]), &val); err != nil {
		val = o.pos[1]
	}
	m[key] = val
	b, _ = json.Marshal(m)
	var next state.Config
	die(json.Unmarshal(b, &next))
	die(state.SaveConfig(next))
	if o.has("json") {
		printJSON(next)
		return
	}
	ui.OK(fmt.Sprintf("%s = %s", key, o.pos[1]))
}

func cmdCompletion(args []string) {
	shell := "zsh"
	if len(args) > 0 {
		shell = args[0]
	}
	cmds := "status use claude codex agy antigravity next best reload add login import ls rename edit cooldown reorder rm prune run env open show desktop remote usage tokens watch waybar keepalive follow doctor config completion version help"
	switch shell {
	case "bash":
		fmt.Printf(`_dial() {
  local cur="${COMP_WORDS[COMP_CWORD]}"
  if [ "$COMP_CWORD" -eq 1 ]; then
    COMPREPLY=( $(compgen -W "%s" -- "$cur") )
    return
  fi
  case "${COMP_WORDS[1]}" in
    use|switch|u|login|rename|edit|rm|run|env|open|show|cooldown)
      local accs=$(dial ls 2>/dev/null | awk '{print $NF ~ /@/ ? $(NF-1) : $1}' | sed 's/^●//')
      COMPREPLY=( $(compgen -W "$accs" -- "$cur") )
      ;;
    next|best|add)
      COMPREPLY=( $(compgen -W "claude codex antigravity" -- "$cur") )
      ;;
  esac
}
complete -F _dial dial
`, cmds)
	case "fish":
		fmt.Printf(`complete -c dial -f -n "__fish_use_subcommand" -a "%s"
complete -c dial -f -n "__fish_seen_subcommand_from next best add" -a "claude codex antigravity"
complete -c dial -f -n "__fish_seen_subcommand_from use login rename edit rm run env open show cooldown" -a "(dial ls --json 2>/dev/null | string match -r '\"id\": \"[^\"]+\"' | string replace -r '\"id\": \"([^\"]+)\"' '$1')"
`, cmds)
	default:
		fmt.Printf(`#compdef dial
_dial() {
  local -a cmds
  cmds=(
    'status:Show status and usage'
    'use:Switch active account'
    'claude:Switch Claude account'
    'codex:Switch Codex account'
    'agy:Switch Antigravity account'
    'next:Switch to next healthy account'
    'best:Switch to account with most headroom'
    'reload:Restart Antigravity or Codex app'
    'add:Sign in a new account'
    'login:Renew an account login'
    'import:Import active CLI logins'
    'ls:List saved accounts'
    'rename:Rename an account'
    'edit:Edit label, note, pin or color'
    'cooldown:Pause an account temporarily'
    'rm:Remove an account'
    'prune:Remove accounts expired for N+ days'
    'run:Run CLI in isolated session'
    'env:Print shell exports for an account'
    'open:Open side-by-side desktop window'
    'show:Focus or open desktop window'
    'desktop:Manage desktop app sign-ins'
    'remote:Manage VPS remotes'
    'usage:Fetch usage limits'
    'tokens:Token and cost history'
    'watch:Live terminal dashboard'
    'keepalive:Refresh idle logins and prune expired'
    'follow:Sync external login changes'
    'doctor:Check installation health'
    'config:Read or update settings'
    'version:Print version'
  )
  _arguments '1:command:->cmd' '*::arg:->args'
  case $state in
    cmd) _describe 'command' cmds ;;
    args)
      case $words[1] in
        next|best|add) compadd claude codex antigravity ;;
        reload) compadd antigravity codex ;;
        remote) compadd add rm ls discover status install seed use rm-account sync ;;
        desktop) compadd status add login use where show close ;;
        tokens) compadd sync daily models accounts apps projects machines sessions export prices plan label settings connect disconnect import-csv imports ;;
      esac
      ;;
  esac
}
compdef _dial dial
`)
	}
}
