// Package stream emits structured NDJSON progress events for the macOS app
// and runs interactive login/install subprocesses in their own process group
// with clean cancellation, URL/device-code extraction, partial-prompt flushing,
// and smart stdin routing (including local OAuth loopback callback delivery).
package stream

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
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
	Event   string `json:"event"` // status | url | code | prompt | log | done
	Message string `json:"message,omitempty"`
	URL     string `json:"url,omitempty"`
	Code    string `json:"code,omitempty"`
	Text    string `json:"text,omitempty"`
	Secret  bool   `json:"secret,omitempty"`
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

func NewJSON(w io.Writer) *Emitter { return &Emitter{out: w} }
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
		if b, err := json.Marshal(ev); err == nil {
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
func (e *Emitter) Prompt(text string, sec bool) {
	e.Emit(Event{Event: "prompt", Text: text, Secret: sec})
}
func (e *Emitter) Log(text string) { e.Emit(Event{Event: "log", Text: text}) }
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
	ansiRe = regexp.MustCompile(`\x1b\[[0-9;?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[@-Z\\-_]`)
	urlRe  = regexp.MustCompile(`https?://[^\s"'<>)\]]+`)
	codeRe = regexp.MustCompile(`\b[A-Z0-9]{4,5}-[A-Z0-9]{4,5}\b`)
)

// StripANSI removes terminal escape sequences.
func StripANSI(s string) string {
	return ansiRe.ReplaceAllString(s, "")
}

// RunOptions configures a subprocess whose output is streamed.
type RunOptions struct {
	Path        string
	Args        []string
	Env         []string
	Dir         string
	UsePTY      bool // wraps in `/usr/bin/script -q /dev/null` on macOS so CLIs flush & prompt
	Interactive bool // when true and Emitter is nil, attach directly to os.Stdin/Stdout/Stderr
	Emitter     *Emitter
	Stdin       io.Reader
}

type submittedEntry struct {
	val string
	at  time.Time
}

type oauthState struct {
	mu           sync.Mutex
	redirectURI  string // loopback redirect_uri extracted from emitted OAuth URL, if any
	stateParam   string
	sawStdinAsk  bool
	isClaudeURL  bool
	lastErrLines []string
	submitted    []submittedEntry
}

func (o *oauthState) recordSubmitted(raw string) {
	s := strings.TrimSpace(raw)
	if len(s) < 3 {
		return
	}
	now := time.Now()
	o.mu.Lock()
	defer o.mu.Unlock()
	o.submitted = append(o.submitted, submittedEntry{val: s, at: now})
	if len(o.submitted) > 8 {
		o.submitted = o.submitted[len(o.submitted)-8:]
	}
}

func (o *oauthState) containsSubmitted(line string) bool {
	if line == "" {
		return false
	}
	now := time.Now()
	o.mu.Lock()
	defer o.mu.Unlock()
	for _, e := range o.submitted {
		if now.Sub(e.at) <= 10*time.Second && strings.Contains(line, e.val) {
			return true
		}
	}
	return false
}

func (o *oauthState) observeURL(raw string) {
	u, err := url.Parse(raw)
	if err != nil {
		return
	}
	o.mu.Lock()
	defer o.mu.Unlock()
	host := strings.ToLower(u.Host)
	if strings.Contains(host, "claude.ai") || strings.Contains(host, "claude.com") || strings.Contains(host, "anthropic.com") {
		o.isClaudeURL = true
	}
	q := u.Query()
	if ru := q.Get("redirect_uri"); ru != "" && isLoopbackURL(ru) {
		o.redirectURI = ru
	}
	if st := q.Get("state"); st != "" {
		o.stateParam = st
	}
}

func (o *oauthState) observeLine(clean string) {
	low := strings.ToLower(clean)
	o.mu.Lock()
	defer o.mu.Unlock()
	if strings.Contains(low, "paste code") ||
		strings.Contains(low, "enter code") ||
		strings.Contains(low, "authorization code") ||
		strings.Contains(low, "password") ||
		strings.Contains(low, "passphrase") ||
		strings.Contains(low, "if prompted") {
		o.sawStdinAsk = true
	}
	if strings.Contains(low, "couldn't") ||
		strings.Contains(low, "could not") ||
		strings.Contains(low, "failed") ||
		strings.Contains(low, "error:") ||
		strings.Contains(low, "invalid") ||
		strings.Contains(low, "expired") ||
		strings.Contains(low, "denied") {
		o.lastErrLines = append(o.lastErrLines, clean)
		if len(o.lastErrLines) > 3 {
			o.lastErrLines = o.lastErrLines[len(o.lastErrLines)-3:]
		}
	}
}

func (o *oauthState) lastError() string {
	o.mu.Lock()
	defer o.mu.Unlock()
	if len(o.lastErrLines) == 0 {
		return ""
	}
	return o.lastErrLines[len(o.lastErrLines)-1]
}

func isLoopbackURL(raw string) bool {
	u, err := url.Parse(strings.TrimSpace(raw))
	if err != nil {
		return false
	}
	if u.Scheme != "http" && u.Scheme != "https" {
		return false
	}
	h := strings.ToLower(u.Hostname())
	return h == "localhost" || h == "127.0.0.1" || h == "::1"
}

// Run executes the command in its own process group. If ctx is cancelled, the
// entire process group receives SIGTERM followed shortly by SIGKILL.
// When Emitter is non-nil, Run also inspects pasted stdin lines so users can
// paste full OAuth redirect URLs (delivered directly to a local loopback login
// server when the CLI doesn't read stdin), bare auth codes, or passwords.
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

	childStdin, err := cmd.StdinPipe()
	if err != nil {
		return err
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

	state := &oauthState{}
	seenURLs := map[string]bool{}
	seenCodes := map[string]bool{}
	var seenMu sync.Mutex

	handleLine := func(raw string) {
		clean := strings.TrimSpace(StripANSI(raw))
		if clean == "" {
			return
		}
		// Never echo back recently submitted codes, callback URLs, or passwords.
		if state.containsSubmitted(clean) {
			return
		}
		state.observeLine(clean)
		if opt.Emitter != nil {
			opt.Emitter.Log(clean)
		}
		for _, u := range urlRe.FindAllString(clean, -1) {
			u = strings.TrimRight(u, ".,;:")
			if isLoopbackURL(u) {
				// Also record a printed local server URL if redirect_uri wasn't seen.
				continue
			}
			state.observeURL(u)
			seenMu.Lock()
			if !seenURLs[u] {
				seenURLs[u] = true
				if opt.Emitter != nil {
					opt.Emitter.URL(u)
				}
			}
			seenMu.Unlock()
		}
		low := strings.ToLower(clean)
		if m := codeRe.FindString(clean); m != "" && (strings.Contains(low, "code") || len(clean) <= 24) {
			seenMu.Lock()
			if !seenCodes[m] {
				seenCodes[m] = true
				if opt.Emitter != nil {
					opt.Emitter.Code(m)
				}
			}
			seenMu.Unlock()
		}
		if opt.Emitter != nil {
			if strings.Contains(low, "password") || strings.Contains(low, "passphrase") {
				opt.Emitter.Prompt(clean, true)
			} else if strings.Contains(low, "paste code") || strings.Contains(low, "authorization code") || strings.Contains(low, "enter code") {
				opt.Emitter.Prompt(clean, false)
			}
		}
	}

	// Route incoming stdin lines (from GUI Paste/Submit or piped stdin).
	handleInput := func(rawLine string) {
		select {
		case <-done:
			return
		case <-ctx.Done():
			return
		default:
		}
		rawLine = strings.TrimRight(rawLine, "\r\n")
		trimmed := strings.TrimSpace(rawLine)
		if trimmed == "" {
			return
		}
		state.recordSubmitted(trimmed)
		if tryDeliverOAuthInput(ctx, trimmed, state, childStdin, opt.Emitter) {
			return
		}
		// Default: write verbatim to child stdin (auth code, code#state, password).
		_, _ = io.WriteString(childStdin, rawLine+"\n")
	}
	var unregisterStdin func()
	if opt.Stdin != nil {
		go routeReader(ctx, opt.Stdin, handleInput, done)
	} else {
		unregisterStdin = registerOSStdin(handleInput)
	}

	var wg sync.WaitGroup
	wg.Add(2)
	go func() { defer wg.Done(); readStreamingLines(stdout, handleLine) }()
	go func() { defer wg.Done(); readStreamingLines(stderr, handleLine) }()
	wg.Wait()

	if unregisterStdin != nil {
		unregisterStdin()
	}

	_ = childStdin.Close()
	waitErr := cmd.Wait()
	close(done)
	if ctx.Err() != nil {
		return ctx.Err()
	}
	if waitErr != nil {
		if msg := state.lastError(); msg != "" {
			return errors.New(msg)
		}
	}
	return waitErr
}

// readStreamingLines emits lines split on \n or \r AND flushes any partial
// prompt line (like "Enter authorization code: ") after 150ms of inactivity
// so prompts without trailing newlines appear immediately in the UI.
func readStreamingLines(r io.Reader, emit func(string)) {
	type chunk struct {
		data []byte
		err  error
	}
	ch := make(chan chunk, 8)
	go func() {
		buf := make([]byte, 4096)
		for {
			n, err := r.Read(buf)
			if n > 0 {
				cp := make([]byte, n)
				copy(cp, buf[:n])
				ch <- chunk{data: cp}
			}
			if err != nil {
				ch <- chunk{err: err}
				return
			}
		}
	}()

	var pending bytes.Buffer
	timer := time.NewTimer(time.Hour)
	timer.Stop()
	defer timer.Stop()

	flush := func() {
		if pending.Len() == 0 {
			return
		}
		s := pending.String()
		pending.Reset()
		emit(s)
	}

	for {
		select {
		case c := <-ch:
			if len(c.data) > 0 {
				for _, b := range c.data {
					if b == '\n' || b == '\r' {
						flush()
					} else {
						pending.WriteByte(b)
					}
				}
				if pending.Len() > 0 {
					timer.Reset(150 * time.Millisecond)
				} else {
					timer.Stop()
				}
			}
			if c.err != nil {
				flush()
				return
			}
		case <-timer.C:
			flush()
		}
	}
}

// Single process-wide reader for os.Stdin so sequential Run calls (e.g.
// `dial remote seed --all`) never compete over os.Stdin or drop buffered lines.
var (
	osStdinOnce    sync.Once
	osStdinMu      sync.Mutex
	osStdinSeq     uint64
	osStdinHandler func(string)
)

func registerOSStdin(fn func(string)) func() {
	osStdinMu.Lock()
	osStdinSeq++
	id := osStdinSeq
	osStdinHandler = fn
	osStdinMu.Unlock()

	osStdinOnce.Do(func() {
		go func() {
			sc := bufio.NewScanner(os.Stdin)
			sc.Buffer(make([]byte, 4096), 256*1024)
			for sc.Scan() {
				line := sc.Text()
				osStdinMu.Lock()
				h := osStdinHandler
				osStdinMu.Unlock()
				if h != nil {
					h(line)
				}
			}
		}()
	})

	return func() {
		osStdinMu.Lock()
		if osStdinSeq == id {
			osStdinHandler = nil
		}
		osStdinMu.Unlock()
	}
}

func routeReader(ctx context.Context, src io.Reader, handle func(string), done <-chan struct{}) {
	sc := bufio.NewScanner(src)
	sc.Buffer(make([]byte, 4096), 256*1024)
	for sc.Scan() {
		select {
		case <-done:
			return
		case <-ctx.Done():
			return
		default:
		}
		handle(sc.Text())
	}
}

// tryDeliverOAuthInput handles pasted redirect URLs or bare OAuth codes when
// the provider CLI is waiting on a local loopback HTTP callback server
// (e.g. `codex login` on 127.0.0.1:1455 or default `agy login`).
func tryDeliverOAuthInput(ctx context.Context, line string, st *oauthState, dst io.Writer, emit *Emitter) bool {
	st.mu.Lock()
	redirectURI := st.redirectURI
	stateParam := st.stateParam
	sawStdinAsk := st.sawStdinAsk
	isClaude := st.isClaudeURL
	st.mu.Unlock()

	// Case 1: User pasted a loopback callback URL (e.g. http://localhost:1455/auth/callback?code=...&state=...).
	if isLoopbackURL(line) {
		if u, err := url.Parse(line); err == nil {
			st.recordSubmitted(u.Query().Get("code"))
		}
		go deliverLoopback(ctx, line, emit)
		return true
	}

	// Case 2: User pasted an https:// redirect URL containing ?code=...
	if strings.HasPrefix(line, "https://") || strings.HasPrefix(line, "http://") {
		if u, err := url.Parse(line); err == nil {
			code := u.Query().Get("code")
			gotState := u.Query().Get("state")
			if code != "" {
				st.recordSubmitted(code)
				if redirectURI != "" && !sawStdinAsk {
					target := buildCallbackURL(redirectURI, code, firstNonEmpty(gotState, stateParam))
					st.recordSubmitted(target)
					go deliverLoopback(ctx, target, emit)
					return true
				}
				// Send extracted code (or code#state for Claude) to stdin.
				payload := code
				if isClaude && gotState != "" {
					payload = code + "#" + gotState
				}
				st.recordSubmitted(payload)
				_, _ = io.WriteString(dst, payload+"\n")
				emit.Status("Submitted authorization code…")
				return true
			}
			// Guard against accidentally pasting the initial authorize URL back.
			if u.Query().Get("client_id") != "" && u.Query().Get("redirect_uri") != "" {
				emit.Status("That looks like the sign-in page URL — paste the redirect link or code shown after signing in.")
				return true
			}
		}
	}

	// Case 3: Bare code pasted while a loopback callback server is active and
	// the CLI never prompted on stdin (Codex / default agy).
	if redirectURI != "" && !sawStdinAsk && !strings.ContainsAny(line, " \t") {
		code, gotState := line, ""
		if c, s, ok := strings.Cut(line, "#"); ok {
			code, gotState = c, s
		}
		st.recordSubmitted(code)
		target := buildCallbackURL(redirectURI, code, firstNonEmpty(gotState, stateParam))
		st.recordSubmitted(target)
		go deliverLoopback(ctx, target, emit)
		return true
	}

	return false
}

func buildCallbackURL(base, code, state string) string {
	u, err := url.Parse(base)
	if err != nil {
		return base
	}
	q := u.Query()
	q.Set("code", code)
	if state != "" {
		q.Set("state", state)
	}
	u.RawQuery = q.Encode()
	return u.String()
}

func deliverLoopback(ctx context.Context, target string, emit *Emitter) {
	if !isLoopbackURL(target) {
		return
	}
	emit.Status("Delivering callback link to local sign-in server…")
	cctx, cancel := context.WithTimeout(ctx, 10*time.Second)
	defer cancel()
	req, err := http.NewRequestWithContext(cctx, http.MethodGet, target, nil)
	if err != nil {
		emit.Log("callback error: " + err.Error())
		return
	}
	client := &http.Client{
		Timeout: 10 * time.Second,
		CheckRedirect: func(*http.Request, []*http.Request) error {
			return http.ErrUseLastResponse
		},
	}
	resp, err := client.Do(req)
	if err != nil {
		// Strip query string from error so auth codes are never written to logs.
		msg := err.Error()
		if ue, ok := err.(*url.Error); ok && ue.Err != nil {
			msg = ue.Err.Error()
		}
		emit.Log("callback request failed: " + msg)
		emit.Status("Could not reach local callback server — try pasting a fresh link")
		return
	}
	defer resp.Body.Close()
	_, _ = io.Copy(io.Discard, io.LimitReader(resp.Body, 4096))
	emit.Log(fmt.Sprintf("Callback delivered to local server (HTTP %d)", resp.StatusCode))
	if resp.StatusCode >= 200 && resp.StatusCode < 400 {
		emit.Status("Callback received — finishing sign-in…")
	}
}

func firstNonEmpty(a, b string) string {
	if a != "" {
		return a
	}
	return b
}
