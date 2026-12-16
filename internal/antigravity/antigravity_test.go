package antigravity

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"os"
	"path/filepath"
	"testing"
	"time"
)

func TestDecodeEncodeAndParse(t *testing.T) {
	rawJSON := `{"id_token_email":"Alice@Example.com","auth_method":"consumer","unified":true,"token":{"access_token":"at1","refresh_token":"rt1","expiry":"2026-12-20T12:00:00Z"},"extra_keep":"yes"}`
	b64 := "go-keyring-base64:" + base64.StdEncoding.EncodeToString([]byte(rawJSON))

	c, err := Parse([]byte(b64))
	if err != nil {
		t.Fatal(err)
	}
	if c.Email() != "alice@example.com" {
		t.Fatalf("email = %q", c.Email())
	}
	if !c.Unified() {
		t.Fatal("expected unified=true")
	}
	if c.AuthMethod() != "consumer" || c.Key() != "antigravity:alice@example.com" {
		t.Fatalf("unexpected method=%q key=%q", c.AuthMethod(), c.Key())
	}
	// Unknown fields preserved.
	out, _ := c.Bytes()
	var m map[string]any
	_ = json.Unmarshal(out, &m)
	if m["extra_keep"] != "yes" {
		t.Fatalf("extra field lost: %s", out)
	}
}

func TestFileSlotsUnifiedToggleAndStandalone(t *testing.T) {
	home := t.TempDir()
	tgt := FileTarget(home)
	standalone := filepath.Join(home, ".gemini", "jetski-standalone-oauth-token")
	standaloneUnif := filepath.Join(home, ".gemini", "jetski-standalone-oauth-token-unified")
	tgt.standalone = standalone
	tgt.standaloneUnif = standaloneUnif

	// Create only standaloneUnif to verify existing-only sync.
	_ = os.MkdirAll(filepath.Dir(standaloneUnif), 0o700)
	_ = os.WriteFile(standaloneUnif, []byte("{}"), 0o600)

	unif, _ := Parse([]byte(`{"id_token_email":"u@example.com","unified":true,"token":{"access_token":"ua","refresh_token":"ur"}}`))
	if err := tgt.Write(unif); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(tgt.flag); err != nil {
		t.Fatal("expected unified flag to exist")
	}
	got, err := tgt.Read()
	if err != nil || got.Email() != "u@example.com" {
		t.Fatalf("read back failed: %v %+v", err, got)
	}
	if b, _ := os.ReadFile(standaloneUnif); len(b) < 20 {
		t.Fatal("expected standaloneUnif to be synced")
	}
	if _, err := os.Stat(standalone); !os.IsNotExist(err) {
		t.Fatal("standalone should not be created when absent")
	}

	// Switch to legacy credential: removes unified flag, writes legacy slot, preserves unified backup.
	leg, _ := Parse([]byte(`{"id_token_email":"l@example.com","unified":false,"token":{"access_token":"la","refresh_token":"lr"}}`))
	if err := tgt.Write(leg); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(tgt.flag); !os.IsNotExist(err) {
		t.Fatal("expected unified flag to be removed")
	}
	got, err = tgt.Read()
	if err != nil || got.Email() != "l@example.com" {
		t.Fatalf("read legacy failed: %v %+v", err, got)
	}
	if both := tgt.ReadBoth(); len(both) != 2 {
		t.Fatalf("expected 2 entries in ReadBoth, got %d", len(both))
	}
}

func TestMergeRefreshed(t *testing.T) {
	old, _ := Parse([]byte(`{"id_token_email":"a@b.com","unified":true,"token":{"access_token":"old","refresh_token":"rt","expiry":"2026-12-16T08:00:00Z"},"keep":1}`))
	newer, _ := Parse([]byte(`{"id_token_email":"a@b.com","unified":true,"token":{"access_token":"new","refresh_token":"rt","expiry":"2026-12-16T10:00:00Z"}}`))
	other, _ := Parse([]byte(`{"id_token_email":"x@y.com","unified":true,"token":{"access_token":"bad","refresh_token":"rt","expiry":"2026-12-16T12:00:00Z"}}`))

	if old.MergeRefreshed(other) {
		t.Fatal("should not merge different email")
	}
	if !old.MergeRefreshed(newer) {
		t.Fatal("expected merge to succeed")
	}
	if old.Token().AccessToken != "new" {
		t.Fatalf("access token = %q", old.Token().AccessToken)
	}
	if old.Expiry().Hour() != 10 {
		t.Fatalf("expiry = %v", old.Expiry())
	}
}

func TestParseUsageJSON(t *testing.T) {
	sample := []byte(`{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[{"name":"Gemini Models","buckets":[{"id":"g-w","name":"Weekly","window":"weekly","remaining_fraction":0.7,"reset_time":"2026-12-20T20:00:00Z"},{"id":"g-5","name":"5h","window":"5h","remaining_fraction":0.95,"reset_time":"2026-12-16T14:00:00Z"}]},{"name":"Claude and GPT models","buckets":[{"id":"3p-5","name":"5h","window":"5h","remaining_fraction":0.0}]}]}}}`)
	rep, err := ParseUsageJSON(sample)
	if err != nil {
		t.Fatal(err)
	}
	if len(rep.Windows) != 3 {
		t.Fatalf("got %d windows", len(rep.Windows))
	}
	if rep.Windows[0].Label != "Gemini · 5h" || rep.Windows[0].UsedPercent < 4.9 || rep.Windows[0].UsedPercent > 5.1 {
		t.Fatalf("first window = %+v", rep.Windows[0])
	}
	if rep.Windows[1].Label != "Gemini · Weekly" || rep.Windows[1].UsedPercent < 29.9 || rep.Windows[1].UsedPercent > 30.1 {
		t.Fatalf("second window = %+v", rep.Windows[1])
	}
	if !rep.LimitReached {
		t.Fatal("expected LimitReached=true when 3p-5 remaining=0")
	}
}

func TestFetchUsageStagedInactive(t *testing.T) {
	dir := t.TempDir()
	fakeAgy := filepath.Join(dir, "agy")
	script := `#!/bin/sh
if [ "$1" = "usage" ] && [ "$2" = "--json" ]; then
  f="$HOME/.gemini/antigravity-cli/antigravity-oauth-token-unified"
  if [ ! -f "$f" ]; then echo "missing staged token" >&2; exit 1; fi
  # Simulate access token refresh inside staged file
  printf '{"id_token_email":"a@b.com","unified":true,"token":{"access_token":"refreshed-at","refresh_token":"rt","expiry":"2099-01-01T00:00:00Z"}}' > "$f"
  echo '{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[{"name":"Gemini Models","buckets":[{"id":"g-5","name":"5h","window":"5h","remaining_fraction":0.8}]}]}}}'
  exit 0
fi
exit 1
`
	if err := os.WriteFile(fakeAgy, []byte(script), 0o755); err != nil {
		t.Fatal(err)
	}
	cred, _ := Parse([]byte(`{"id_token_email":"a@b.com","unified":true,"token":{"access_token":"old-at","refresh_token":"rt","expiry":"2025-01-01T00:00:00Z"}}`))
	rep, refreshed, err := FetchUsage(context.Background(), fakeAgy, cred)
	if err != nil {
		t.Fatal(err)
	}
	if len(rep.Windows) != 1 || rep.Windows[0].UsedPercent < 19.9 || rep.Windows[0].UsedPercent > 20.1 {
		t.Fatalf("unexpected report: %+v", rep)
	}
	if refreshed == nil || refreshed.Token().AccessToken != "refreshed-at" {
		t.Fatalf("expected refreshed credential back, got %+v", refreshed)
	}
	_ = time.Second
}
