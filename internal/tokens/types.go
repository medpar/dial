// Package tokens counts every LLM token dial can find on this machine (and on
// remotes over SSH): Claude Code and Claude Desktop transcripts, Codex
// rollouts, Antigravity conversations and Gemini CLI chats. Records are kept
// in an incremental index under ~/.dial/tokens so a refresh only reads what
// changed, then aggregated into the dashboard the macOS app renders.
package tokens

import (
	"crypto/rand"
	"encoding/hex"
	"hash/fnv"
	"time"
)

func randomID() string {
	var b [8]byte
	_, _ = rand.Read(b[:])
	return hex.EncodeToString(b[:])
}

// Source names a log format dial understands.
const (
	SrcClaudeCode  = "claude-code"
	SrcCodex       = "codex"
	SrcAntigravity = "antigravity"
	SrcGemini      = "gemini-cli"
)

// Platform (Dial provider) ids used in the dashboard.
const (
	PlatClaude      = "claude"
	PlatCodex       = "codex"
	PlatAntigravity = "antigravity"
	PlatGemini      = "gemini"
)

// Record flags.
const (
	FlagFast uint8 = 1 << iota // fast mode / priority tier (premium price)
	FlagSide                   // subagent / sidechain request
	FlagEst                    // only a total was logged; the split is estimated
	FlagUS                     // US-only inference (1.1x)
	FlagAPI                    // billed through an API key rather than a plan
)

// Rec is one model call (or, for logs that only keep running totals, the
// increment since the previous total).
type Rec struct {
	ID    uint64 // dedupe key; 0 means always unique
	TS    int64  // unix seconds, UTC
	Model string
	In    int64 // uncached input tokens
	CW5   int64 // cache writes at the 5-minute rate (or the only rate)
	CW1   int64 // cache writes at the 1-hour rate
	CR    int64 // cache reads
	Out   int64 // output tokens, reasoning included
	Rs    int64 // reasoning/thinking tokens (subset of Out)
	Web   int32 // server-side web searches
	Flags uint8
	N     int32 // requests this record stands for (0 means 1)
}

// Requests is how many model calls r stands for.
func (r Rec) Requests() int64 {
	if r.N > 1 {
		return int64(r.N)
	}
	return 1
}

// Total is every token the call moved through the model.
func (r Rec) Total() int64 { return r.In + r.CW5 + r.CW1 + r.CR + r.Out }

// FileEntry is the index's view of one log file (or one conversation DB).
type FileEntry struct {
	Path    string
	Source  string
	Size    int64
	MTime   int64 // unix nanoseconds
	Offset  int64 // bytes already parsed (append-only text logs)
	Gen     uint64
	App     string // claude-desktop, claude-cli, codex-desktop, ...
	Session string
	CWD     string
	Title   string
	Account string // account key resolved from the file itself
	Entry   string // entrypoint / originator as logged
	SSHHost string // set when the session ran on another machine over SSH
	Cred    string // "login" (plan) or "api" when known
	Profile string // "<provider>:<dial profile id>" when the file lives in a dial-managed home
	Gone    bool   // the file was deleted by its app; its records are kept
	// Codex resume state.
	CxModel string
	CxTier  string
	CxPrev  [5]int64
	CxRec   bool // the thread logs per-response records; running totals are ignored
	Recs    []Rec
	Err     string
}

// Index is the persisted scan state of one machine.
type Index struct {
	Version  int
	ID       string // random id; changes when the index is rebuilt
	Gen      uint64
	Files    map[string]*FileEntry
	AGModels map[uint64]string // Antigravity model enum -> model id
	// Meta holds session titles, accounts and hosts from the apps' indexes.
	Meta        map[string]SessMeta
	MetaStamp   map[string]string // meta source path -> size/mtime stamp
	MetaVersion int
	Updated     time.Time
}

const indexVersion = 5

// metaVersion changes when session metadata is read differently; a new
// value re-reads the metadata sources without re-parsing any log.
const metaVersion = 2

func newIndex() *Index {
	return &Index{Version: indexVersion, ID: randomID(), Files: map[string]*FileEntry{}, AGModels: map[uint64]string{},
		Meta: map[string]SessMeta{}, MetaStamp: map[string]string{}, MetaVersion: metaVersion}
}

// hashKey turns a dedupe key into a non-zero 64-bit id.
func hashKey(parts ...string) uint64 {
	h := fnv.New64a()
	for _, p := range parts {
		_, _ = h.Write([]byte(p))
		_, _ = h.Write([]byte{0})
	}
	v := h.Sum64()
	if v == 0 {
		v = 1
	}
	return v
}

func parseTS(s string) int64 {
	if s == "" {
		return 0
	}
	if t, err := time.Parse(time.RFC3339Nano, s); err == nil {
		return t.Unix()
	}
	return 0
}
