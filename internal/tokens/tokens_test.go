package tokens

import (
	"context"
	"encoding/binary"
	"fmt"
	"math"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"testing"
	"time"
)

func approx(a, b float64) bool { return math.Abs(a-b) < 1e-9 }

func TestNormalizeModel(t *testing.T) {
	cases := map[string]string{
		"claude-opus-4-5-20251101":                     "claude-opus-4-5",
		"Claude-Sonnet-4-5[1m]":                        "claude-sonnet-4-5",
		"us.anthropic.claude-sonnet-4-5-v1:0":          "claude-sonnet-4-5",
		"anthropic/claude-haiku-4-5":                   "claude-haiku-4-5",
		"models/gemini-2.5-pro":                        "gemini-2.5-pro",
		"chatgpt-web/extra-high":                       "chatgpt-web",
		"gpt-5.4":                                      "gpt-5.4",
		"global.anthropic.claude-opus-4-6-v1":          "claude-opus-4-6",
		"  CLAUDE-OPUS-5-5  ":                          "claude-opus-5-5",
		"openai/gpt-6.1-sol":                           "gpt-6.1-sol",
		"eu.anthropic.claude-3-5-sonnet-20241022-v2:0": "claude-3-5-sonnet",
	}
	for in, want := range cases {
		if got := NormalizeModel(in); got != want {
			t.Errorf("NormalizeModel(%q) = %q, want %q", in, got, want)
		}
	}
}

func TestPriceForVariants(t *testing.T) {
	for _, id := range []string{"gemini-3.8-flash-control", "gemini-3.8-flash-n", "gemini-4-hydrogen-tiered-high", "claude-opus-4-6-thinking", "sonnet"} {
		if _, ok := PriceFor(id); !ok {
			t.Errorf("PriceFor(%q) found nothing", id)
		}
	}
	if _, ok := PriceFor("gpt-reserve"); ok {
		t.Errorf("gpt-reserve has no public price")
	}
	if p, _ := PriceFor("gemini-4-neon-h"); p.ID != "gemini-4-neon" {
		t.Errorf("gemini-4-neon-h priced as %q", p.ID)
	}
}

func TestCost(t *testing.T) {
	p, ok := PriceFor("claude-opus-5-5")
	if !ok {
		t.Fatal("no price for claude-opus-5-5")
	}
	// 1M of each kind: 4 in + 5 cw5 + 8 cw1 + 0.20 cr + 20 out.
	r := Rec{In: 1e6, CW5: 1e6, CW1: 1e6, CR: 1e6, Out: 1e6}
	if got := p.Cost(r); !approx(got, 4+5+8+0.20+20) {
		t.Errorf("opus 5.5 cost = %v", got)
	}
	r.Flags = FlagFast
	if got := p.Cost(r); !approx(got, 2*(4+5+8+0.20+20)) {
		t.Errorf("fast cost = %v", got)
	}
	// Long context: a >200K prompt on Sonnet 4.5 uses the higher rates.
	s, _ := PriceFor("claude-sonnet-4-5")
	long := Rec{In: 300_000, Out: 1000}
	if got, want := s.Cost(long), 0.3*6+0.001*22.5; !approx(got, want) {
		t.Errorf("long-context cost = %v, want %v", got, want)
	}
	// Web searches are billed per thousand.
	if got := p.Cost(Rec{Web: 10}); !approx(got, 0.10) {
		t.Errorf("web search cost = %v", got)
	}
}

func TestDatedPrice(t *testing.T) {
	p, _ := PriceFor("gemini-3.8-flash")
	before := Rec{TS: time.Date(2026, 12, 31, 12, 0, 0, 0, time.UTC).Unix(), In: 1e6, Out: 1e6}
	after := before
	after.TS = time.Date(2027, 1, 2, 0, 0, 0, 0, time.UTC).Unix()
	if got := p.Cost(before); !approx(got, 0.75+3.75) {
		t.Errorf("intro price = %v", got)
	}
	if got := p.Cost(after); !approx(got, 1.50+7.50) {
		t.Errorf("2027 price = %v", got)
	}
}

func TestCanonicalAGModel(t *testing.T) {
	cases := map[string]string{
		"gemini-3.8-flash-control":      "gemini-3.8-flash",
		"gemini-4-neon-h":               "gemini-4-neon",
		"gemini-4-hydrogen-tiered-high": "gemini-4-hydrogen",
		"gemini-3-flash-a":              "gemini-3-flash",
		"claude-opus-4-6-thinking":      "claude-opus-4-6",
		"gemini-2.5-flash-lite":         "gemini-2.5-flash-lite",
		"gemini-pro-default":            "gemini-pro-default",
	}
	for in, want := range cases {
		if got := canonicalAGModel(in); got != want {
			t.Errorf("canonicalAGModel(%q) = %q, want %q", in, got, want)
		}
	}
}

func feedLines(fn func([]byte), lines ...string) {
	for _, l := range lines {
		fn([]byte(l))
	}
}

func TestClaudeCodeParser(t *testing.T) {
	fe := &FileEntry{Path: "/Users/x/.claude/projects/-Users-x-dial/abc.jsonl", Source: SrcClaudeCode}
	p := newCCParser(fe)
	feedLines(p.line,
		`{"type":"bridge-session","sessionId":"s1","ownerAccountUuid":"acct-1","ownerOrganizationUuid":"org-1"}`,
		`{"type":"custom-title","customTitle":"Token dashboard"}`,
		`{"type":"user","message":{"role":"user","content":"hi"},"timestamp":"2026-12-01T10:00:00Z"}`,
		`{"type":"assistant","sessionId":"s1","cwd":"/Users/x/dial","entrypoint":"claude-desktop","timestamp":"2026-12-01T10:00:01Z","requestId":"req_1","message":{"id":"msg_1","model":"claude-opus-5-5","usage":{"input_tokens":10,"cache_creation_input_tokens":300,"cache_creation":{"ephemeral_5m_input_tokens":100,"ephemeral_1h_input_tokens":200},"cache_read_input_tokens":1000,"output_tokens":5}}}`,
		// The same response streamed again with a larger output count: merged, not added.
		`{"type":"assistant","sessionId":"s1","cwd":"/Users/x/dial","entrypoint":"claude-desktop","timestamp":"2026-12-01T10:00:02Z","requestId":"req_1","message":{"id":"msg_1","model":"claude-opus-5-5","usage":{"input_tokens":10,"cache_creation_input_tokens":300,"cache_creation":{"ephemeral_5m_input_tokens":100,"ephemeral_1h_input_tokens":200},"cache_read_input_tokens":1000,"output_tokens":50}}}`,
		`{"type":"assistant","sessionId":"s1","timestamp":"2026-12-01T10:00:03Z","message":{"id":"msg_2","model":"<synthetic>","usage":{"input_tokens":0,"output_tokens":0}}}`,
	)
	if len(fe.Recs) != 1 {
		t.Fatalf("got %d records, want 1", len(fe.Recs))
	}
	r := fe.Recs[0]
	if r.In != 10 || r.CW5 != 100 || r.CW1 != 200 || r.CR != 1000 || r.Out != 50 {
		t.Errorf("record = %+v", r)
	}
	if fe.Account != "claude:acct-1/org-1" || fe.Title != "Token dashboard" || fe.App != "claude-desktop" || fe.Session != "abc" {
		t.Errorf("file meta = account %q title %q app %q session %q", fe.Account, fe.Title, fe.App, fe.Session)
	}
}

func TestCodexParserRecordsWin(t *testing.T) {
	fe := &FileEntry{Source: SrcCodex}
	p := &cxParser{fe: fe}
	feedLines(p.line,
		`{"timestamp":"2026-12-01T10:00:00Z","type":"session_meta","payload":{"id":"t1","cwd":"/Users/x/dial","originator":"Codex Desktop","creator_user_id":"user-1","creator_account_id":"acc-1"}}`,
		`{"timestamp":"2026-12-01T10:00:00Z","type":"turn_context","payload":{"model":"gpt-5.4"}}`,
		`{"timestamp":"2026-12-01T10:00:05Z","type":"token_usage_record","payload":{"response_id":"resp_1","usage":{"input_tokens":1000,"cached_input_tokens":800,"cache_write_input_tokens":0,"output_tokens":20,"reasoning_output_tokens":5,"total_tokens":1020}}}`,
		// Running totals are ignored once per-response records exist.
		`{"timestamp":"2026-12-01T10:00:06Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":5000,"cached_input_tokens":800,"output_tokens":20,"reasoning_output_tokens":5,"total_tokens":5020}}}}`,
	)
	if len(fe.Recs) != 1 {
		t.Fatalf("got %d records, want 1", len(fe.Recs))
	}
	r := fe.Recs[0]
	if r.In != 200 || r.CR != 800 || r.Out != 20 || r.Rs != 5 || r.Model != "gpt-5.4" {
		t.Errorf("record = %+v", r)
	}
	if fe.Account != "codex:user-1/acc-1" || fe.App != "codex-desktop" {
		t.Errorf("account %q app %q", fe.Account, fe.App)
	}
}

func TestCodexParserTotals(t *testing.T) {
	fe := &FileEntry{Source: SrcCodex}
	p := &cxParser{fe: fe}
	tc := func(ts string, in, cached, out int) string {
		return `{"timestamp":"` + ts + `","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":` +
			itoa(in) + `,"cached_input_tokens":` + itoa(cached) + `,"output_tokens":` + itoa(out) + `,"reasoning_output_tokens":0,"total_tokens":` + itoa(in+out) + `}}}}`
	}
	feedLines(p.line,
		`{"timestamp":"2026-12-01T10:00:00Z","type":"turn_context","payload":{"model":"gpt-5.3-codex"}}`,
		tc("2026-12-01T10:00:01Z", 100, 0, 10),
		tc("2026-12-01T10:00:02Z", 100, 0, 10), // repeated total: nothing new
		tc("2026-12-01T10:00:03Z", 300, 150, 30),
		tc("2026-12-01T10:00:04Z", 50, 0, 5), // reset: new baseline, nothing counted
		tc("2026-12-01T10:00:05Z", 80, 0, 9),
	)
	var in, cr, out int64
	for _, r := range fe.Recs {
		in += r.In
		cr += r.CR
		out += r.Out
	}
	if in != 100+50+30 || cr != 150 || out != 10+20+4 {
		t.Errorf("totals in=%d cr=%d out=%d over %d records", in, cr, out, len(fe.Recs))
	}
}

func itoa(n int) string { return strconv.Itoa(n) }

func TestGeminiParser(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "myproj", "chats", "session-1.json")
	if err := os.MkdirAll(filepath.Dir(path), 0o700); err != nil {
		t.Fatal(err)
	}
	data := `{"sessionId":"g1","messages":[
		{"id":"m1","type":"user","content":"hi","timestamp":"2026-12-01T10:00:00Z"},
		{"id":"m2","type":"gemini","model":"gemini-2.5-pro","timestamp":"2026-12-01T10:00:01Z","tokens":{"input":1000,"output":50,"cached":400,"thoughts":20,"tool":5}}
	]}`
	if err := os.WriteFile(path, []byte(data), 0o600); err != nil {
		t.Fatal(err)
	}
	fe := &FileEntry{Path: path, Source: SrcGemini}
	if err := parseGemini(fe); err != nil {
		t.Fatal(err)
	}
	if len(fe.Recs) != 1 {
		t.Fatalf("got %d records", len(fe.Recs))
	}
	r := fe.Recs[0]
	if r.In != 605 || r.CR != 400 || r.Out != 70 || r.Rs != 20 {
		t.Errorf("record = %+v", r)
	}
}

func TestProtowire(t *testing.T) {
	// message { 1: 150 (varint), 2: "hi", 3: { 1: 7 } }
	var b []byte
	b = append(b, 0x08)
	b = binary.AppendUvarint(b, 150)
	b = append(b, 0x12, 2, 'h', 'i')
	b = append(b, 0x1a, 2, 0x08, 7)
	m, ok := pbParse(b)
	if !ok {
		t.Fatal("parse failed")
	}
	if m.int(1) != 150 || m.str(2) != "hi" {
		t.Errorf("fields = %d %q", m.int(1), m.str(2))
	}
	sub, ok := m.sub(3)
	if !ok || sub.int(1) != 7 {
		t.Errorf("sub = %v %d", ok, sub.int(1))
	}
	if _, ok := pbParse([]byte{0x0a, 50, 1}); ok {
		t.Error("truncated message parsed")
	}
}

func TestProjectOf(t *testing.T) {
	cases := []struct{ cwd, id string }{
		{"/Users/x/Documents/dial", "dial"},
		{"/Users/x/Documents/dial/.claude/worktrees/feature-1", "dial"},
		{"/Users/x/.codex/worktrees/ab12/Dial/sub", "dial"},
		{"/private/tmp/claude-501/s/1/scratchpad", "scratch"},
		{"/tmp/build", "tmp"},
		{"gemini:myproj", "myproj"},
		{"", ""},
	}
	for _, c := range cases {
		if id, _, _ := projectOf(c.cwd); id != c.id {
			t.Errorf("projectOf(%q) = %q, want %q", c.cwd, id, c.id)
		}
	}
}

func TestSpendCSV(t *testing.T) {
	csv := "\ufeffUser Email,Product,Model,Requests,Prompt Tokens,Completion Tokens,Net Spend (USD),Gross Spend (USD)\n" +
		"a@x.com,Claude Code,claude-opus-5-5,10,\"1,000\",200,$1.50,2.00\n" +
		"b@x.com,Chat,claude-sonnet-5-5,5,500,100,0.25,0.30\n" +
		"Total,,,15,1500,300,1.75,2.30\n"
	im, err := parseSpendCSV(strings.NewReader(csv))
	if err != nil {
		t.Fatal(err)
	}
	if len(im.Rows) != 2 {
		t.Fatalf("rows = %d", len(im.Rows))
	}
	if im.Totals.Input != 1500 || im.Totals.Output != 300 || !approx(im.Totals.NetUSD, 1.75) || !approx(im.Totals.GrossUSD, 2.30) {
		t.Errorf("totals = %+v", im.Totals)
	}
	if im.Rows[0].User != "a@x.com" || im.Rows[0].Model != "claude-opus-5-5" || im.Rows[0].Requests != 10 {
		t.Errorf("row = %+v", im.Rows[0])
	}
}

func TestBuildDedupesAcrossFiles(t *testing.T) {
	t.Setenv("DIAL_HOME", t.TempDir())
	ts := time.Date(2026, 12, 1, 10, 0, 0, 0, time.Local).Unix()
	rec := Rec{ID: 42, TS: ts, Model: "claude-opus-5-5", In: 100, Out: 10}
	idx := newIndex()
	idx.Files["/a.jsonl"] = &FileEntry{Path: "/a.jsonl", Source: SrcClaudeCode, Session: "s1", Account: "claude:acct/org", Recs: []Rec{rec}}
	idx.Files["/b.jsonl"] = &FileEntry{Path: "/b.jsonl", Source: SrcClaudeCode, Session: "s1", Recs: []Rec{rec, {ID: 43, TS: ts + 60, Model: "claude-opus-5-5", In: 1, Out: 1}}}
	d := Build(Input{Local: idx, Settings: Settings{Currency: "USD"}, Now: time.Unix(ts+3600, 0)})
	if d.Totals.Tokens != 112 || d.Totals.Requests != 2 {
		t.Errorf("totals = %+v", d.Totals)
	}
	if d.Totals.CostMicros == 0 {
		t.Error("no cost computed")
	}
	// The attributed copy wins: every token lands on the account from the log.
	for _, a := range d.Accounts {
		if a.Unknown {
			for _, f := range d.Facts {
				if d.Accounts[f[4]].Unknown && f[9]+f[12] > 2 {
					t.Errorf("duplicate counted as unattributed: %v", f)
				}
			}
		}
	}
}

func TestLazyRefreshDefersSave(t *testing.T) {
	home := t.TempDir()
	t.Setenv("HOME", home)
	t.Setenv("DIAL_HOME", filepath.Join(home, ".dial"))
	for _, k := range []string{"CLAUDE_CONFIG_DIR", "CODEX_HOME", "DIAL_GEMINI_DIR", "DIAL_CLAUDE_DESKTOP_DATA", "DIAL_CODEX_DESKTOP_DATA", "DIAL_ANTIGRAVITY_DESKTOP_DATA"} {
		t.Setenv(k, "")
	}
	dir := filepath.Join(home, ".claude", "projects", "-p")
	if err := os.MkdirAll(dir, 0o700); err != nil {
		t.Fatal(err)
	}
	log := filepath.Join(dir, "s.jsonl")
	line := func(n int) string {
		return fmt.Sprintf(`{"type":"assistant","sessionId":"s","timestamp":"2026-12-01T10:00:0%dZ","requestId":"req_%d","message":{"id":"msg_%d","model":"claude-opus-5-5","usage":{"input_tokens":10,"output_tokens":5}}}`+"\n", n, n, n)
	}
	appendLine := func(n int) {
		f, err := os.OpenFile(log, os.O_APPEND|os.O_CREATE|os.O_WRONLY, 0o600)
		if err != nil {
			t.Fatal(err)
		}
		_, _ = f.WriteString(line(n))
		f.Close()
	}
	records := func(idx *Index) (n int) {
		for _, fe := range idx.Files {
			n += len(fe.Recs)
		}
		return n
	}
	ctx := context.Background()
	appendLine(1)
	if _, err := RefreshLocal(ctx, Options{}, time.Second); err != nil {
		t.Fatal(err)
	}
	st1, err := os.Stat(indexPath())
	if err != nil {
		t.Fatal(err)
	}
	// A recent index isn't rewritten, but the new line is still read.
	appendLine(2)
	idx, _ := RefreshLocal(ctx, Options{Lazy: true}, time.Second)
	st2, _ := os.Stat(indexPath())
	if records(idx) != 2 || !st2.ModTime().Equal(st1.ModTime()) {
		t.Fatalf("lazy refresh: %d records, saved=%v; want 2 records, not saved", records(idx), !st2.ModTime().Equal(st1.ModTime()))
	}
	if n := records(LoadIndex()); n != 1 {
		t.Fatalf("saved index has %d records, want 1", n)
	}
	// Once the saved index is old enough, a lazy refresh writes it.
	old := time.Now().Add(-2 * lazySave)
	_ = os.Chtimes(indexPath(), old, old)
	idx, _ = RefreshLocal(ctx, Options{Lazy: true}, time.Second)
	if n := records(LoadIndex()); records(idx) != 2 || n != 2 {
		t.Fatalf("after %s: %d in memory, %d saved; want 2 and 2", lazySave, records(idx), n)
	}
}
