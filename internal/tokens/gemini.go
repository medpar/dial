package tokens

import (
	"encoding/json"
	"os"
	"path/filepath"
	"regexp"
	"strings"
)

// Gemini CLI saves chats under ~/.gemini/tmp/<project>/chats as one JSON
// document per session (older) or JSONL whose lines replace the message list
// with {"$set":{"messages":[...]}} (newer). Each model reply carries tokens
// {input (cached included), output, cached, thoughts, tool}.

type gmMsg struct {
	ID        string `json:"id"`
	Timestamp string `json:"timestamp"`
	Type      string `json:"type"`
	Model     string `json:"model"`
	Tokens    *struct {
		Input    int64 `json:"input"`
		Output   int64 `json:"output"`
		Cached   int64 `json:"cached"`
		Thoughts int64 `json:"thoughts"`
		Tool     int64 `json:"tool"`
	} `json:"tokens"`
}

type gmDoc struct {
	SessionID string  `json:"sessionId"`
	Messages  []gmMsg `json:"messages"`
	Set       *struct {
		Messages []gmMsg `json:"messages"`
	} `json:"$set"`
}

var hexDirRe = regexp.MustCompile(`^[0-9a-f]{40,64}$`)

func parseGemini(fe *FileEntry) error {
	data, err := os.ReadFile(fe.Path)
	if err != nil {
		return err
	}
	fe.App = "gemini-cli"
	if dir := filepath.Base(filepath.Dir(filepath.Dir(fe.Path))); !hexDirRe.MatchString(dir) {
		fe.CWD = "gemini:" + dir
	}
	msgs := map[string]gmMsg{}
	var order []string
	add := func(list []gmMsg) {
		for _, m := range list {
			k := m.ID
			if k == "" {
				k = m.Timestamp
			}
			if _, ok := msgs[k]; !ok {
				order = append(order, k)
			}
			msgs[k] = m
		}
	}
	take := func(b []byte) {
		var d gmDoc
		if json.Unmarshal(b, &d) != nil {
			return
		}
		if d.SessionID != "" && fe.Session == "" {
			fe.Session = d.SessionID
		}
		add(d.Messages)
		if d.Set != nil {
			add(d.Set.Messages)
		}
	}
	if strings.HasSuffix(fe.Path, ".jsonl") {
		for _, line := range strings.Split(string(data), "\n") {
			if strings.TrimSpace(line) != "" {
				take([]byte(line))
			}
		}
	} else {
		take(data)
	}
	if fe.Session == "" {
		fe.Session = strings.TrimSuffix(filepath.Base(fe.Path), filepath.Ext(fe.Path))
	}
	fe.Recs = fe.Recs[:0]
	for _, k := range order {
		m := msgs[k]
		if m.Type != "gemini" || m.Tokens == nil {
			continue
		}
		t := m.Tokens
		r := Rec{
			TS:    parseTS(m.Timestamp),
			Model: m.Model,
			In:    max(t.Input-t.Cached, 0) + t.Tool,
			CR:    t.Cached,
			Out:   t.Output + t.Thoughts,
			Rs:    t.Thoughts,
		}
		if r.Model == "" {
			r.Model = "gemini-unknown"
		}
		if r.Total() == 0 {
			continue
		}
		r.ID = hashKey("gm", fe.Session, k)
		fe.Recs = append(fe.Recs, r)
	}
	return nil
}
