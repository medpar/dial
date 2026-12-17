package tokens

import (
	"bytes"
	"encoding/json"
	"fmt"
	"strings"
)

// Codex (CLI, IDE extension, desktop app, exec, SDK) writes one rollout per
// thread under ~/.codex/sessions/YYYY/MM/DD, zstd-compressed once a thread
// goes idle. Usage appears as:
//
//   - token_usage_record (late 2026+): the usage of one response, keyed by
//     response_id, plus the thread's running total;
//   - event_msg/token_count (2025-10+): the thread's running total after each
//     response, sometimes repeated.
//
// Records come from token_usage_record when present and otherwise from the
// increase of the running total, so repeated token_count events never count
// twice.

type cxUsage struct {
	Input      int64 `json:"input_tokens"`
	Cached     int64 `json:"cached_input_tokens"`
	CacheWrite int64 `json:"cache_write_input_tokens"`
	Output     int64 `json:"output_tokens"`
	Reasoning  int64 `json:"reasoning_output_tokens"`
	Total      int64 `json:"total_tokens"`
}

func (u cxUsage) arr() [5]int64 {
	return [5]int64{u.Input, u.Cached, u.CacheWrite, u.Output, u.Reasoning}
}

type cxLine struct {
	Timestamp string          `json:"timestamp"`
	Type      string          `json:"type"`
	Payload   json.RawMessage `json:"payload"`
}

type cxMeta struct {
	ID               string `json:"id"`
	Timestamp        string `json:"timestamp"`
	CWD              string `json:"cwd"`
	Originator       string `json:"originator"`
	Source           any    `json:"source"`
	ModelProvider    string `json:"model_provider"`
	CreatorUserID    string `json:"creator_user_id"`
	CreatorAccountID string `json:"creator_account_id"`
}

type cxEvent struct {
	Type string `json:"type"`
	Info *struct {
		Total *cxUsage `json:"total_token_usage"`
		Last  *cxUsage `json:"last_token_usage"`
	} `json:"info"`
	ThreadSettings *struct {
		Model       string `json:"model"`
		ServiceTier string `json:"service_tier"`
	} `json:"thread_settings"`
}

type cxRecord struct {
	ResponseID string   `json:"response_id"`
	Usage      *cxUsage `json:"usage"`
	Thread     *cxUsage `json:"thread_token_usage"`
}

type cxTurn struct {
	Model       string `json:"model"`
	ServiceTier string `json:"service_tier"`
}

var cxMarkers = [][]byte{
	[]byte(`"type":"session_meta"`), []byte(`"type":"turn_context"`), []byte(`"type":"token_usage_record"`),
	[]byte(`"token_count"`), []byte(`"thread_settings_applied"`),
}

type cxParser struct{ fe *FileEntry }

func (p *cxParser) line(b []byte) {
	head := b
	if len(head) > 240 {
		head = head[:240]
	}
	hit := false
	for _, m := range cxMarkers {
		if bytes.Contains(head, m) {
			hit = true
			break
		}
	}
	if !hit {
		return
	}
	var l cxLine
	if json.Unmarshal(b, &l) != nil {
		return
	}
	fe := p.fe
	switch l.Type {
	case "session_meta":
		var m cxMeta
		if json.Unmarshal(l.Payload, &m) != nil {
			return
		}
		if fe.Session == "" {
			fe.Session = m.ID
		}
		if fe.CWD == "" {
			fe.CWD = m.CWD
		}
		if fe.Entry == "" {
			fe.Entry = m.Originator
			fe.App = cxApp(m.Originator, fmt.Sprint(m.Source))
		}
		if m.CreatorAccountID != "" && fe.Account == "" {
			fe.Account = "codex:" + m.CreatorUserID + "/" + m.CreatorAccountID
		}
	case "turn_context":
		var t cxTurn
		if json.Unmarshal(l.Payload, &t) == nil {
			if t.Model != "" {
				fe.CxModel = t.Model
			}
			if t.ServiceTier != "" {
				fe.CxTier = t.ServiceTier
			}
		}
	case "token_usage_record":
		var r cxRecord
		if json.Unmarshal(l.Payload, &r) != nil || r.Usage == nil {
			return
		}
		id := uint64(0)
		if r.ResponseID != "" {
			id = hashKey("cx-resp", r.ResponseID)
		} else {
			id = hashKey("cx-rec", l.Timestamp, fmt.Sprint(r.Usage.arr()))
		}
		fe.CxRec = true
		p.emit(id, l.Timestamp, r.Usage.arr())
	case "event_msg":
		var e cxEvent
		if json.Unmarshal(l.Payload, &e) != nil {
			return
		}
		switch e.Type {
		case "thread_settings_applied":
			if s := e.ThreadSettings; s != nil {
				if s.Model != "" {
					fe.CxModel = s.Model
				}
				if s.ServiceTier != "" {
					fe.CxTier = s.ServiceTier
				}
			}
		case "token_count":
			// Threads with per-response records keep a second running total
			// that drifts from this one; never mix the two.
			if fe.CxRec || e.Info == nil || e.Info.Total == nil {
				return
			}
			cur := e.Info.Total.arr()
			prev := fe.CxPrev
			fe.CxPrev = cur
			if cur[0]+cur[3] < prev[0]+prev[3] {
				// The total went backwards: take it as the new baseline
				// rather than count the whole thread again.
				return
			}
			var d [5]int64
			for i := range d {
				d[i] = max(cur[i]-prev[i], 0)
			}
			if d[0]+d[3] <= 0 {
				return
			}
			p.emit(hashKey("cx-total", l.Timestamp, fmt.Sprint(cur)), l.Timestamp, d)
		}
	}
}

// emit turns a Codex usage vector (input incl. cached, cached, cache write,
// output incl. reasoning, reasoning) into a record.
func (p *cxParser) emit(id uint64, ts string, u [5]int64) {
	fe := p.fe
	in := u[0] - u[1] - u[2]
	if in < 0 {
		in = max(u[0]-u[1], 0)
	}
	r := Rec{
		ID:    id,
		TS:    parseTS(ts),
		Model: fe.CxModel,
		In:    in,
		CW5:   u[2],
		CR:    u[1],
		Out:   u[3],
		Rs:    u[4],
	}
	if r.Model == "" {
		r.Model = "codex-unknown"
	}
	switch strings.ToLower(fe.CxTier) {
	case "priority", "fast":
		r.Flags |= FlagFast
	}
	if r.Total() == 0 {
		return
	}
	fe.Recs = append(fe.Recs, r)
}

// cxApp maps Codex's originator to a dashboard app id.
func cxApp(originator, source string) string {
	o := strings.ToLower(originator)
	switch {
	case strings.Contains(o, "desktop"):
		return "codex-desktop"
	case strings.Contains(o, "vscode"), strings.Contains(o, "jetbrains"), strings.Contains(o, "ide"):
		return "codex-ide"
	case strings.Contains(o, "exec"):
		return "codex-exec"
	case strings.Contains(o, "sdk"):
		return "codex-sdk"
	case strings.Contains(o, "chrome"):
		return "codex-chrome"
	case strings.Contains(o, "cli"), strings.Contains(o, "tui"):
		return "codex-cli"
	case o == "" && strings.Contains(strings.ToLower(source), "vscode"):
		return "codex-ide"
	case o == "":
		return "codex-cli"
	}
	return "codex-other"
}
