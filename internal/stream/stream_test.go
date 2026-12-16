package stream

import (
	"bytes"
	"context"
	"io"
	"net/http"
	"net/http/httptest"
	"net/url"
	"strings"
	"sync"
	"testing"
	"time"
)

func TestReadStreamingLinesPartialPromptFlush(t *testing.T) {
	pr, pw := io.Pipe()
	defer pr.Close()

	var (
		mu    sync.Mutex
		lines []string
		gotCh = make(chan string, 8)
	)
	done := make(chan struct{})
	go func() {
		defer close(done)
		readStreamingLines(pr, func(s string) {
			mu.Lock()
			lines = append(lines, s)
			mu.Unlock()
			gotCh <- s
		})
	}()

	_, _ = io.WriteString(pw, "first\nsecond\rEnter authorization code: ")

	waitLine := func(want string) {
		t.Helper()
		select {
		case got := <-gotCh:
			if got != want {
				t.Fatalf("got line %q, want %q", got, want)
			}
		case <-time.After(2 * time.Second):
			t.Fatalf("timed out waiting for %q", want)
		}
	}
	waitLine("first")
	waitLine("second")
	waitLine("Enter authorization code: ")

	_ = pw.Close()
	<-done
}

func TestTryDeliverOAuthInputLoopbackAndStdin(t *testing.T) {
	received := make(chan url.Values, 4)
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		received <- r.URL.Query()
		w.WriteHeader(http.StatusOK)
		_, _ = w.Write([]byte("ok"))
	}))
	defer srv.Close()

	callbackBase := srv.URL + "/auth/callback"
	ctx := context.Background()

	waitQuery := func(wantCode, wantState string) {
		t.Helper()
		select {
		case q := <-received:
			if q.Get("code") != wantCode || q.Get("state") != wantState {
				t.Fatalf("got query code=%q state=%q, want code=%q state=%q", q.Get("code"), q.Get("state"), wantCode, wantState)
			}
		case <-time.After(3 * time.Second):
			t.Fatalf("timed out waiting for loopback callback code=%q", wantCode)
		}
	}

	// (a) Direct loopback callback URL.
	st := &oauthState{}
	var buf bytes.Buffer
	if !tryDeliverOAuthInput(ctx, callbackBase+"?code=direct123&state=st1", st, &buf, nil) {
		t.Fatal("expected direct loopback URL to be handled")
	}
	waitQuery("direct123", "st1")
	if buf.Len() != 0 {
		t.Fatalf("expected nothing written to stdin, got %q", buf.String())
	}

	// (b) HTTPS callback URL routed to observed loopback redirect_uri.
	st = &oauthState{}
	st.observeURL("https://auth.openai.com/oauth/authorize?client_id=abc&redirect_uri=" + url.QueryEscape(callbackBase) + "&state=origstate")
	if !tryDeliverOAuthInput(ctx, "https://example.com/callback?code=https456", st, &buf, nil) {
		t.Fatal("expected https callback URL to be handled")
	}
	waitQuery("https456", "origstate")

	// (c) Bare code and code#state routed to observed loopback redirect_uri.
	if !tryDeliverOAuthInput(ctx, "bare789", st, &buf, nil) {
		t.Fatal("expected bare code to be handled")
	}
	waitQuery("bare789", "origstate")
	if !tryDeliverOAuthInput(ctx, "pair111#customst", st, &buf, nil) {
		t.Fatal("expected code#state to be handled")
	}
	waitQuery("pair111", "customst")

	// (d) Claude stdin prompt receives code#state on stdin instead of loopback.
	claudeSt := &oauthState{}
	claudeSt.observeURL("https://claude.ai/oauth/authorize?client_id=cl&redirect_uri=" + url.QueryEscape("https://platform.claude.com/oauth/code/callback") + "&state=cs")
	claudeSt.observeLine("Paste code here if prompted >")
	var claudeBuf bytes.Buffer
	if !tryDeliverOAuthInput(ctx, "https://platform.claude.com/oauth/code/callback?code=clcode&state=cs", claudeSt, &claudeBuf, nil) {
		t.Fatal("expected Claude https callback URL to be handled")
	}
	if claudeBuf.String() != "clcode#cs\n" {
		t.Fatalf("got Claude stdin %q, want %q", claudeBuf.String(), "clcode#cs\n")
	}
	if !claudeSt.containsSubmitted("clcode#cs") || !claudeSt.containsSubmitted("clcode") {
		t.Fatal("expected extracted Claude code and code#state to be tracked for redaction")
	}

	// (e) Pasting the initial authorize URL emits status and does NOT write to stdin.
	var statuses []string
	emit := NewFunc(func(ev Event) {
		if ev.Event == "status" {
			statuses = append(statuses, ev.Message)
		}
	})
	var authBuf bytes.Buffer
	authURL := "https://accounts.google.com/o/oauth2/auth?client_id=g&redirect_uri=" + url.QueryEscape(callbackBase) + "&state=gs"
	if !tryDeliverOAuthInput(ctx, authURL, st, &authBuf, emit) {
		t.Fatal("expected authorize URL to be intercepted")
	}
	if authBuf.Len() != 0 {
		t.Fatalf("expected nothing written to stdin for authorize URL, got %q", authBuf.String())
	}
	if len(statuses) == 0 || !strings.Contains(strings.ToLower(statuses[0]), "redirect") {
		t.Fatalf("expected helpful status for authorize URL, got %v", statuses)
	}

	// (f) Plain text / password returns false so caller writes verbatim to stdin.
	plainSt := &oauthState{}
	if tryDeliverOAuthInput(ctx, "my-secret-password", plainSt, &buf, nil) {
		t.Fatal("expected plain text without redirect_uri to return false")
	}

	// (g) isLoopbackURL rejects external hosts and non-http schemes.
	for _, bad := range []string{"https://example.com/cb", "http://127.0.0.1.evil.com/", "file:///etc/passwd", "not-a-url"} {
		if isLoopbackURL(bad) {
			t.Fatalf("isLoopbackURL(%q) = true, want false", bad)
		}
	}
	for _, good := range []string{"http://localhost:1455/cb", "http://127.0.0.1:8080/cb", "http://[::1]:9000/cb"} {
		if !isLoopbackURL(good) {
			t.Fatalf("isLoopbackURL(%q) = false, want true", good)
		}
	}
}

func TestRunPartialPromptRedactionAndLastError(t *testing.T) {
	inR, inW := io.Pipe()
	defer inR.Close()

	var (
		mu       sync.Mutex
		events   []Event
		promptCh = make(chan Event, 2)
	)
	emit := NewFunc(func(ev Event) {
		mu.Lock()
		events = append(events, ev)
		mu.Unlock()
		if ev.Event == "prompt" {
			promptCh <- ev
		}
	})

	go func() {
		select {
		case <-promptCh:
			_, _ = io.WriteString(inW, "SUPER_SECRET_CODE_999\n")
		case <-time.After(3 * time.Second):
		}
		_ = inW.Close()
	}()

	script := `
echo "Visit https://claude.ai/oauth/authorize?client_id=x"
printf "Enter authorization code: "
IFS= read -r line
echo "$line"
if [ "$line" = "SUPER_SECRET_CODE_999" ]; then
  echo "GOT_EXPECTED_CODE"
  exit 0
fi
echo "error: code mismatch" >&2
exit 1
`
	err := Run(context.Background(), RunOptions{
		Path:    "/bin/sh",
		Args:    []string{"-c", script},
		Emitter: emit,
		Stdin:   inR,
	})
	if err != nil {
		t.Fatalf("Run returned error: %v", err)
	}

	mu.Lock()
	defer mu.Unlock()
	sawURL := false
	sawPrompt := false
	sawExpected := false
	for _, ev := range events {
		if ev.Event == "url" && strings.Contains(ev.URL, "claude.ai") {
			sawURL = true
		}
		if ev.Event == "prompt" && !ev.Secret {
			sawPrompt = true
		}
		if ev.Event == "log" {
			if strings.Contains(ev.Text, "SUPER_SECRET_CODE_999") {
				t.Fatalf("submitted code leaked into log event: %q", ev.Text)
			}
			if ev.Text == "GOT_EXPECTED_CODE" {
				sawExpected = true
			}
		}
	}
	if !sawURL || !sawPrompt || !sawExpected {
		t.Fatalf("missing events: sawURL=%v sawPrompt=%v sawExpected=%v", sawURL, sawPrompt, sawExpected)
	}
}

func TestRunPasswordPromptAndErrorExtraction(t *testing.T) {
	inR, inW := io.Pipe()
	defer inR.Close()

	promptCh := make(chan bool, 2)
	emit := NewFunc(func(ev Event) {
		if ev.Event == "prompt" {
			promptCh <- ev.Secret
		}
	})
	go func() {
		select {
		case <-promptCh:
			_, _ = io.WriteString(inW, "pass with spaces\n")
		case <-time.After(3 * time.Second):
		}
		_ = inW.Close()
	}()

	err := Run(context.Background(), RunOptions{
		Path:    "/bin/sh",
		Args:    []string{"-c", `printf "Enter passphrase: "; IFS= read -r p; if [ "$p" != "pass with spaces" ]; then echo "error: wrong pass"; exit 1; fi; echo "Couldn't log in: rejected"; exit 1`},
		Emitter: emit,
		Stdin:   inR,
	})
	if err == nil || !strings.Contains(err.Error(), "Couldn't log in: rejected") {
		t.Fatalf("expected extracted error, got %v", err)
	}
}
