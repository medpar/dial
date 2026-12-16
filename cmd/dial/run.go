package main

import (
	"context"
	"fmt"
	"os"

	"github.com/medpar/dial/internal/core"
)

func cmdRun(args []string) {
	o := parse(args)
	if len(o.pos) == 0 {
		dief("usage: dial run <account> [-- claude/codex args]")
	}
	c := core.New()
	p, err := c.Vault.Resolve(o.pos[0], "")
	die(err)
	extra := append(o.pos[1:], o.rest...)
	code, err := c.Run(context.Background(), p, extra)
	die(err)
	os.Exit(code)
}

func cmdEnv(args []string) {
	o := parse(args)
	if len(o.pos) == 0 {
		dief("usage: eval \"$(dial env <account>)\"")
	}
	c := core.New()
	p, err := c.Vault.Resolve(o.pos[0], "")
	die(err)
	env, err := c.Env(context.Background(), p)
	die(err)
	for k, v := range env {
		fmt.Printf("export %s=%q\n", k, v)
	}
}
