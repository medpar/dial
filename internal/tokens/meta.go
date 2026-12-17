package tokens

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"time"
)

// SessMeta is what the apps' own session indexes know about a session:
// its title, the account that ran it, where it ran and, for Codex, the
// thread's own token total.
type SessMeta struct {
	Title   string
	Account string
	SSHHost string
	CWD     string
	Model   string
	Tokens  int64
	Created int64
	Updated int64
	Source  string
}

// Meta keys: "claude:<cli session id>", "codex:<thread id>", "ag:<conversation id>".

// readDesktopSession parses one Claude Desktop Code-tab session record:
// claude-code-sessions/<account uuid>/<org uuid>/local_<id>.json.
func readDesktopSession(path string) ([]string, SessMeta, bool) {
	data, err := os.ReadFile(path)
	if err != nil {
		return nil, SessMeta{}, false
	}
	var d struct {
		CLISessionID   string   `json:"cliSessionId"`
		LastCLISession string   `json:"lastAssistantCliSessionId"`
		Prior          []string `json:"priorCliSessionIds"`
		PriorRemote    []string `json:"priorRemoteCliSessionIds"`
		Title          string   `json:"title"`
		CWD            string   `json:"cwd"`
		Model          string   `json:"model"`
		CreatedAt      int64    `json:"createdAt"`
		LastActivityAt int64    `json:"lastActivityAt"`
		SSHConfig      *struct {
			SSHHost string `json:"sshHost"`
		} `json:"sshConfig"`
	}
	if json.Unmarshal(data, &d) != nil || d.CLISessionID == "" {
		return nil, SessMeta{}, false
	}
	org := filepath.Base(filepath.Dir(path))
	acct := filepath.Base(filepath.Dir(filepath.Dir(path)))
	m := SessMeta{
		Title:   d.Title,
		CWD:     d.CWD,
		Model:   d.Model,
		Created: d.CreatedAt / 1000,
		Updated: d.LastActivityAt / 1000,
		Source:  "claude-desktop",
	}
	if looksUUID(acct) {
		m.Account = "claude:" + acct + "/" + org
	}
	if d.SSHConfig != nil {
		m.SSHHost = d.SSHConfig.SSHHost
	}
	// A desktop session can span several CLI sessions (resumes, reconnects
	// to a server); every one of their transcripts belongs to it.
	keys := []string{"claude:" + d.CLISessionID}
	seen := map[string]bool{d.CLISessionID: true}
	for _, id := range append(append([]string{d.LastCLISession}, d.Prior...), d.PriorRemote...) {
		if id != "" && !seen[id] {
			seen[id] = true
			keys = append(keys, "claude:"+id)
		}
	}
	return keys, m, true
}

func looksUUID(s string) bool {
	return len(s) == 36 && strings.Count(s, "-") == 4
}

func sqliteJSON(ctx context.Context, db, sql string) ([]map[string]any, error) {
	bin := sqliteBin()
	if bin == "" {
		return nil, errNoSQLite
	}
	ctx, cancel := context.WithTimeout(ctx, 30*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, bin, "-readonly", "-batch", "-json", db, sql)
	var errb bytes.Buffer
	cmd.Stderr = &errb
	out, err := cmd.Output()
	if err != nil {
		return nil, fmt.Errorf("%s: %s", filepath.Base(db), strings.TrimSpace(errb.String()))
	}
	out = bytes.TrimSpace(out)
	if len(out) == 0 {
		return nil, nil
	}
	var rows []map[string]any
	err = json.Unmarshal(out, &rows)
	return rows, err
}

func str(v any) string {
	switch t := v.(type) {
	case string:
		return t
	case nil:
		return ""
	case float64:
		return fmt.Sprintf("%.0f", t)
	}
	return fmt.Sprint(v)
}

func num(v any) int64 {
	switch t := v.(type) {
	case float64:
		return int64(t)
	case string:
		var n int64
		fmt.Sscan(t, &n)
		return n
	}
	return 0
}

// readCodexThreads reads Codex's thread table (titles, creator account and
// the thread's own token total).
func readCodexThreads(ctx context.Context, db string) (map[string]SessMeta, error) {
	rows, err := sqliteJSON(ctx, db, `SELECT * FROM threads`)
	if err != nil {
		return nil, err
	}
	out := make(map[string]SessMeta, len(rows))
	for _, r := range rows {
		id := str(r["id"])
		if id == "" {
			continue
		}
		title := str(r["title"])
		if title == "" {
			title = str(r["name"])
		}
		if title == "" {
			title = firstLine(str(r["first_user_message"]), 80)
		}
		m := SessMeta{
			Title:   title,
			CWD:     str(r["cwd"]),
			Model:   str(r["model"]),
			Tokens:  num(r["tokens_used"]),
			Created: num(r["created_at"]),
			Updated: num(r["updated_at"]),
			Source:  str(r["source"]),
		}
		if a := str(r["creator_account_id"]); a != "" {
			m.Account = "codex:" + str(r["creator_user_id"]) + "/" + a
		}
		out["codex:"+id] = m
	}
	return out, nil
}

// readAGSummaries reads Antigravity's conversation index (titles, workspaces).
func readAGSummaries(ctx context.Context, db string) (map[string]SessMeta, error) {
	rows, err := sqliteJSON(ctx, db, `SELECT conversation_id, title, workspace_uris, source, agent_name FROM conversation_summaries`)
	if err != nil {
		return nil, err
	}
	out := make(map[string]SessMeta, len(rows))
	for _, r := range rows {
		id := str(r["conversation_id"])
		if id == "" {
			continue
		}
		m := SessMeta{Title: str(r["title"]), Source: str(r["source"])}
		ws := str(r["workspace_uris"])
		var list []string
		if json.Unmarshal([]byte(ws), &list) == nil && len(list) > 0 {
			ws = list[0]
		} else if i := strings.IndexAny(ws, ",\n"); i > 0 {
			ws = ws[:i]
		}
		m.CWD = fileURIPath(strings.TrimSpace(ws))
		out["ag:"+id] = m
	}
	return out, nil
}

func firstLine(s string, n int) string {
	s = strings.TrimSpace(s)
	if i := strings.IndexByte(s, '\n'); i >= 0 {
		s = s[:i]
	}
	if r := []rune(s); len(r) > n {
		s = string(r[:n-1]) + "…"
	}
	return s
}

func fileExists(p string) bool {
	_, err := os.Stat(p)
	return err == nil
}
