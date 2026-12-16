// Package stream emits structured NDJSON progress events for the macOS app
// (and runs interactive login/install subprocesses in their own process group
// with clean cancellation and URL/device-code extraction — zero Terminal popup).
package stream

import (
	"bufio"
	"context"
	"encoding/json"
	"io"
	"os"
	"os/exec"
	"regexp"
	"runtime"
	"strings"
	"sync"
	"syscall"
	"time"
)

// Event is one line of NDJSON emitted when --stream-json is active.
type Event struct {
	Event   string `json:"event"` // status | url | code | log | done
	Message string `json:"message,omitempty"`
	URL     string `json:"url,omitempty"`
	Code    string `json:"code,omitempty"`
	Text    string `json:"text,omitempty"`
	OK      bool   `json:"ok,omitempty"`
	Error   string `json:"error,omitempty"`
	Data    any    `json:"data,omitempty"`
}

// Emitter receives progress events during a long-running operation.
// A nil Emitter is safe to call (no-op).
type Emitter struct {
	mu  sync.Mutex
	out io.Writer
	fn  func(Event)
}

// NewJSON writes each Event as a single JSON line to w.
func NewJSON(w io.Writer) *Emitter {
	return &Emitter{out: w}
}

// NewFunc invokes fn for each Event.
func NewFunc(fn func(Event)) *Emitter {
	return &Emitter{fn: fn}
}

func (e *Emitter) Emit(ev Event) {
	if e == nil {
		return
	}
	e.mu.Lock()
	defer e.mu.Unlock()
	if e.out != nil {
		b, err := json.Marshal(ev)
		if err == nil {
			_, _ = e.out.Write(append(b, '\n'))
		}
	}
	if e.fn != nil {
		e.fn(ev)
	}
}

func (e *Emitter) Status(msg string) { e.Emit(Event{Event: "status", Message: msg}) }
func (e *Emitter) URL(u string)      { e.Emit(Event{Event: "url", URL: u}) }
func (e *Emitter) Code(c string)     { e.Emit(Event{Event: "code", Code: c}) }
func (e *Emitter) Log(text string)   { e.Emit(Event{Event: "log", Text: text}) }
func (e *Emitter) DoneOK(msg string, d any) {
	e.Emit(Event{Event: "done", OK: true, Message: msg, Data: d})
}
func (e *Emitter) DoneErr(err error) {
	msg := ""
	if err != nil {
		msg = err.Error()
	}
	e.Emit(Event{Event: "done", OK: false, Error: msg})
}

var (
	ansiRe = regexp.MustCompile(`\x1b\[[0-9;?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[@-Z\\-_]|\r`)
	urlRe  = regexp.MustCompile(`https?://[^\s"'<>)\]]+`)
	// Matches OAuth device codes like "ABCD-1234" or "WXYZ-9876".
	codeRe = regexp.MustCompile(`\b[A-Z0-9]{4,5}-[A-Z0-9]{4,5}\b`)
)

// StripANSI removes terminal escape sequences and carriage returns.
func StripANSI(s string) string {
	return ansiRe.ReplaceAllString(s, "")
}

// RunOptions configures a subprocess whose output is streamed.
type RunOptions struct {
	Path        string
	Args        []string
	Env         []string
	Dir         string
	UsePTY      bool // wraps in `/usr/bin/script -q /dev/null` on macOS so CLIs flush & prompt properly
	Interactive bool // when true and Emitter is nil, attach directly to os.Stdin/Stdout/Stderr
	Emitter     *Emitter
	Stdin       io.Reader
}

// Run executes the command in its own process group. If ctx is cancelled, the
// entire process group receives SIGTERM followed shortly by SIGKILL.
func Run(ctx context.Context, opt RunOptions) error {
	if opt.Interactive && opt.Emitter == nil {
		cmd := exec.CommandContext(ctx, opt.Path, opt.Args...)
		cmd.Env = opt.Env
		cmd.Dir = opt.Dir
		cmd.Stdin, cmd.Stdout, cmd.Stderr = os.Stdin, os.Stdout, os.Stderr
		return cmd.Run()
	}

	path, args := opt.Path, opt.Args
	if opt.UsePTY && runtime.GOOS == "darwin" {
		if scriptBin, err := exec.LookPath("script"); err == nil {
			args = append([]string{"-q", "/dev/null", path}, args...)
			path = scriptBin
		}
	}

	cmd := exec.Command(path, args...)
	cmd.Env = opt.Env
	cmd.Dir = opt.Dir
	cmd.SysProcAttr = &syscall.SysProcAttr{Setpgid: true}
	if opt.Stdin != nil {
		cmd.Stdin = opt.Stdin
	} else {
		cmd.Stdin = os.Stdin
	}

	stdout, err := cmd.StdoutPipe()
	if err != nil {
		return err
	}
	stderr, err := cmd.StderrPipe()
	if err != nil {
		return err
	}

	if err := cmd.Start(); err != nil {
		return err
	}

	done := make(chan struct{})
	go func() {
		select {
		case <-ctx.Done():
			pgid := cmd.Process.Pid
			_ = syscall.Kill(-pgid, syscall.SIGTERM)
			select {
			case <-done:
			case <-time.After(1500 * time.Millisecond):
				_ = syscall.Kill(-pgid, syscall.SIGKILL)
			}
		case <-done:
		}
	}()

	seenURLs := map[string]bool{}
	seenCodes := map[string]bool{}
	var seenMu sync.Mutex

	handleLine := func(raw string) {
		clean := strings.TrimSpace(StripANSI(raw))
		if clean == "" {
			return
		}
		if opt.Emitter != nil {
			opt.Emitter.Log(clean)
		}
		for _, u := range urlRe.FindAllString(clean, -1) {
			u = strings.TrimRight(u, ".,;:")
			if strings.HasPrefix(u, "http://127.0.0.1") || strings.HasPrefix(u, "http://localhost") {
				continue
			}
			seenMu.Lock()
			if !seenURLs[u] {
				seenURLs[u] = true
				if opt.Emitter != nil {
					opt.Emitter.URL(u)
				}
			}
			seenMu.Unlock()
		}
		if m := codeRe.FindString(clean); m != "" && strings.Contains(strings.ToLower(clean), "code") || (m != "" && len(clean) <= 24) {
			seenMu.Lock()
			if !seenCodes[m] {
				seenCodes[m] = true
				if opt.Emitter != nil {
					opt.Emitter.Code(m)
				}
			}
			seenMu.Unlock()
		}
	}

	var wg sync.WaitGroup
	scan := func(r io.Reader) {
		defer wg.Done()
		sc := bufio.NewScanner(r)
		sc.Buffer(make([]byte, 16*1024), 512*1024)
		for sc.Scan() {
			handleLine(sc.Text())
		}
	}
	wg.Add(2)
	go scan(stdout)
	go scan(stderr)
	wg.Wait()

	waitErr := cmd.Wait()
	close(done)
	if ctx.Err() != nil {
		return ctx.Err()
	}
	return waitErr
}
