package tokens

import (
	"bytes"
	"encoding/json"
	"path/filepath"
	"strings"
)

// Claude Code (CLI, IDE and the Claude Desktop Code tab) writes one JSONL
// transcript per session under ~/.claude/projects. Every assistant line
// carries the API usage of its message; a streamed message is written once
// per content block with the same message id, and resumed sessions copy
// earlier messages into a new file, so records are keyed by message id +
// request id and merged with max().

type ccUsage struct {
	InputTokens              int64 `json:"input_tokens"`
	CacheCreationInputTokens int64 `json:"cache_creation_input_tokens"`
	CacheReadInputTokens     int64 `json:"cache_read_input_tokens"`
	OutputTokens             int64 `json:"output_tokens"`
	CacheCreation            *struct {
		Ephemeral5m int64 `json:"ephemeral_5m_input_tokens"`
		Ephemeral1h int64 `json:"ephemeral_1h_input_tokens"`
	} `json:"cache_creation"`
	OutputTokensDetails *struct {
		ThinkingTokens int64 `json:"thinking_tokens"`
	} `json:"output_tokens_details"`
	ServerToolUse *struct {
		WebSearchRequests int64 `json:"web_search_requests"`
	} `json:"server_tool_use"`
	Speed        string `json:"speed"`
	InferenceGeo string `json:"inference_geo"`
}

type ccLine struct {
	Type        string `json:"type"`
	SessionID   string `json:"sessionId"`
	CWD         string `json:"cwd"`
	Entrypoint  string `json:"entrypoint"`
	IsSidechain bool   `json:"isSidechain"`
	Timestamp   string `json:"timestamp"`
	RequestID   string `json:"requestId"`
	UUID        string `json:"uuid"`
	Message     *struct {
		ID    string   `json:"id"`
		Model string   `json:"model"`
		Usage *ccUsage `json:"usage"`
	} `json:"message"`
	OwnerAccountUUID      string `json:"ownerAccountUuid"`
	OwnerOrganizationUUID string `json:"ownerOrganizationUuid"`
	Credential            string `json:"credential"`
	CustomTitle           string `json:"customTitle"`
	AgentName             string `json:"agentName"`
	Summary               string `json:"summary"`
}

var (
	bUsageKey  = []byte(`"usage"`)
	bTypeFirst = []byte(`{"type":"`)
	ccMetaTags = [][]byte{
		[]byte(`bridge-session"`), []byte(`api-request-route"`), []byte(`custom-title"`),
		[]byte(`agent-name"`), []byte(`summary"`),
	}
)

type ccParser struct {
	fe   *FileEntry
	byID map[uint64]int
}

func newCCParser(fe *FileEntry) *ccParser {
	p := &ccParser{fe: fe, byID: make(map[uint64]int, len(fe.Recs))}
	for i, r := range fe.Recs {
		if r.ID != 0 {
			p.byID[r.ID] = i
		}
	}
	if fe.Session == "" {
		fe.Session = ccSessionFromPath(fe.Path)
	}
	if fe.SSHHost == "" && strings.HasPrefix(filepath.Base(ccProjectDir(fe.Path)), "ssh-") {
		fe.SSHHost = "?"
	}
	return p
}

// ccProjectDir is the ~/.claude/projects/<dir> that holds path.
func ccProjectDir(path string) string {
	dir := filepath.Dir(path)
	if filepath.Base(dir) == "subagents" {
		dir = filepath.Dir(filepath.Dir(dir))
	}
	return dir
}

// ccSessionFromPath: <dir>/<session>.jsonl or <dir>/<session>/subagents/<agent>.jsonl.
func ccSessionFromPath(path string) string {
	dir := filepath.Dir(path)
	if filepath.Base(dir) == "subagents" {
		return filepath.Base(filepath.Dir(dir))
	}
	return strings.TrimSuffix(filepath.Base(path), ".jsonl")
}

func (p *ccParser) line(b []byte) {
	if len(b) < 2 {
		return
	}
	if bytes.HasPrefix(b, bTypeFirst) {
		rest := b[len(bTypeFirst):]
		known := false
		for _, t := range ccMetaTags {
			if bytes.HasPrefix(rest, t) {
				known = true
				break
			}
		}
		if !known && !bytes.Contains(b, bUsageKey) {
			return
		}
	} else if !bytes.Contains(b, bUsageKey) {
		return
	}
	var l ccLine
	if json.Unmarshal(b, &l) != nil {
		return
	}
	fe := p.fe
	switch l.Type {
	case "bridge-session":
		if l.OwnerAccountUUID != "" && fe.Account == "" {
			fe.Account = "claude:" + l.OwnerAccountUUID + "/" + l.OwnerOrganizationUUID
		}
		return
	case "api-request-route":
		switch {
		case l.Credential == "login":
			if fe.Cred == "" {
				fe.Cred = "login"
			}
		case strings.Contains(strings.ToLower(l.Credential), "api"), strings.Contains(strings.ToLower(l.Credential), "key"):
			fe.Cred = "api"
		}
		return
	case "custom-title":
		if l.CustomTitle != "" {
			fe.Title = l.CustomTitle
		}
		return
	case "agent-name":
		if fe.Title == "" && l.AgentName != "" {
			fe.Title = l.AgentName
		}
		return
	case "summary":
		if fe.Title == "" && l.Summary != "" {
			fe.Title = l.Summary
		}
		return
	case "assistant":
	default:
		return
	}
	if l.SessionID != "" && fe.Session == "" {
		fe.Session = l.SessionID
	}
	if l.CWD != "" && fe.CWD == "" {
		fe.CWD = l.CWD
	}
	if l.Entrypoint != "" && fe.Entry == "" {
		fe.Entry = l.Entrypoint
		fe.App = ccApp(l.Entrypoint)
	}
	if l.Message == nil || l.Message.Usage == nil {
		return
	}
	model := l.Message.Model
	if model == "" || model == "<synthetic>" {
		return
	}
	u := l.Message.Usage
	cw5, cw1 := u.CacheCreationInputTokens, int64(0)
	if cc := u.CacheCreation; cc != nil && cc.Ephemeral5m+cc.Ephemeral1h > 0 {
		cw5, cw1 = cc.Ephemeral5m, cc.Ephemeral1h
		if rem := u.CacheCreationInputTokens - cw5 - cw1; rem > 0 {
			cw5 += rem
		}
	}
	r := Rec{
		TS:    parseTS(l.Timestamp),
		Model: model,
		In:    u.InputTokens,
		CW5:   cw5,
		CW1:   cw1,
		CR:    u.CacheReadInputTokens,
		Out:   u.OutputTokens,
	}
	if d := u.OutputTokensDetails; d != nil {
		r.Rs = d.ThinkingTokens
	}
	if s := u.ServerToolUse; s != nil {
		r.Web = int32(s.WebSearchRequests)
	}
	if u.Speed == "fast" {
		r.Flags |= FlagFast
	}
	if u.InferenceGeo == "us" {
		r.Flags |= FlagUS
	}
	if l.IsSidechain {
		r.Flags |= FlagSide
	}
	if r.Total() == 0 && r.Web == 0 {
		return
	}
	if l.Message.ID != "" {
		r.ID = hashKey("cc", l.Message.ID, l.RequestID)
	} else if l.UUID != "" {
		r.ID = hashKey("cc-line", l.UUID)
	}
	if r.ID != 0 {
		if i, ok := p.byID[r.ID]; ok {
			old := &fe.Recs[i]
			old.In = max(old.In, r.In)
			old.CW5 = max(old.CW5, r.CW5)
			old.CW1 = max(old.CW1, r.CW1)
			old.CR = max(old.CR, r.CR)
			old.Out = max(old.Out, r.Out)
			old.Rs = max(old.Rs, r.Rs)
			old.Web = max(old.Web, r.Web)
			return
		}
		p.byID[r.ID] = len(fe.Recs)
	}
	fe.Recs = append(fe.Recs, r)
}

// ccApp maps Claude Code's entrypoint to a dashboard app id.
func ccApp(entry string) string {
	switch entry {
	case "claude-desktop", "desktop":
		return "claude-desktop"
	case "cli", "":
		return "claude-cli"
	case "claude-vscode", "vscode", "jetbrains", "claude-jetbrains":
		return "claude-ide"
	case "sdk-ts", "sdk-py", "sdk-cli", "sdk":
		return "claude-sdk"
	case "remote", "claude-remote", "web":
		return "claude-web"
	}
	return "claude-" + strings.TrimPrefix(entry, "claude-")
}
