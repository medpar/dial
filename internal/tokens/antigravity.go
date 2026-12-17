package tokens

import (
	"bytes"
	"context"
	"encoding/hex"
	"errors"
	"net/url"
	"os/exec"
	"path/filepath"
	"regexp"
	"strconv"
	"strings"
	"time"
)

// Antigravity (the app and the agy CLI) keeps one SQLite database per
// conversation. Each generated step stores a protobuf whose field 9 is the
// model call's usage (1 model enum, 2 uncached input, 3 output, 4 cache
// write, 5 cache read, 7 message id, 9 thinking, 11 response id);
// gen_metadata maps the model enum to its id ("gemini-4-neon"). dial reads
// the databases read-only through the system sqlite3 binary.

const agSQL = `SELECT 'S', idx, hex(metadata) FROM steps WHERE metadata IS NOT NULL;
SELECT 'G', idx, hex(data) FROM gen_metadata;
SELECT 'T', 0, hex(data) FROM trajectory_metadata_blob LIMIT 1;`

func sqliteBin() string {
	if p, err := exec.LookPath("sqlite3"); err == nil {
		return p
	}
	if fileExists("/usr/bin/sqlite3") {
		return "/usr/bin/sqlite3"
	}
	return ""
}

var errNoSQLite = errors.New("sqlite3 not found")

func sqliteQuery(ctx context.Context, db, sql string) ([]byte, error) {
	bin := sqliteBin()
	if bin == "" {
		return nil, errNoSQLite
	}
	ctx, cancel := context.WithTimeout(ctx, 60*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, bin, "-readonly", "-batch", "-noheader", "-separator", "|", db, sql)
	var errb bytes.Buffer
	cmd.Stderr = &errb
	out, err := cmd.Output()
	if err != nil {
		msg := strings.TrimSpace(errb.String())
		if msg == "" {
			msg = err.Error()
		}
		return out, errors.New(msg)
	}
	return out, nil
}

// parseAntigravity fills fe from one conversation database and records the
// model names it learns in models.
func parseAntigravity(ctx context.Context, fe *FileEntry, models map[uint64]string) error {
	out, err := sqliteQuery(ctx, fe.Path, agSQL)
	if err != nil && len(out) == 0 {
		return err
	}
	fe.Recs = fe.Recs[:0]
	fe.Session = strings.TrimSuffix(filepath.Base(fe.Path), ".db")
	if strings.Contains(fe.Path, "antigravity-cli") {
		fe.App = "antigravity-cli"
	} else {
		fe.App = "antigravity-app"
	}
	byKey := map[uint64]int{}
	for _, line := range bytes.Split(out, []byte{'\n'}) {
		parts := bytes.SplitN(line, []byte{'|'}, 3)
		if len(parts) != 3 || len(parts[2]) == 0 {
			continue
		}
		blob, err := hex.DecodeString(string(parts[2]))
		if err != nil {
			continue
		}
		switch string(parts[0]) {
		case "G":
			m, ok := pbParse(blob)
			if !ok {
				continue
			}
			if g, ok := m.sub(1); ok {
				if id, enum := g.str(19), uint64(g.int(3)); id != "" && enum != 0 {
					models[enum] = preferModelName(models[enum], id)
				}
			}
		case "T":
			m, ok := pbParse(blob)
			if !ok {
				continue
			}
			if t, ok := m.sub(1); ok && fe.CWD == "" {
				fe.CWD = fileURIPath(t.str(1))
			}
		case "S":
			m, ok := pbParse(blob)
			if !ok {
				continue
			}
			u, ok := m.sub(9)
			if !ok {
				continue
			}
			r := Rec{
				In:  u.int(2),
				Out: u.int(3),
				CW5: u.int(4),
				CR:  u.int(5),
				Rs:  u.int(9),
			}
			if r.Total() == 0 {
				continue
			}
			if ts, ok := m.sub(1); ok {
				r.TS = ts.int(1)
			}
			enum := uint64(u.int(1))
			if enum == 0 {
				enum = uint64(m.int(11))
			}
			r.Model = "ag-enum:" + strconv.FormatUint(enum, 10)
			// 9.7 is the model call's message id; field 12 is shared by
			// every call of a turn, so it cannot identify a call.
			key := u.str(7)
			if key == "" {
				key = u.str(11)
			}
			if key != "" {
				r.ID = hashKey("ag", key)
			} else {
				r.ID = hashKey("ag-step", fe.Session, string(parts[1]))
			}
			if i, ok := byKey[r.ID]; ok {
				old := &fe.Recs[i]
				old.In, old.Out = max(old.In, r.In), max(old.Out, r.Out)
				old.CW5, old.CR, old.Rs = max(old.CW5, r.CW5), max(old.CR, r.CR), max(old.Rs, r.Rs)
				if old.TS == 0 {
					old.TS = r.TS
				}
				continue
			}
			byKey[r.ID] = len(fe.Recs)
			fe.Recs = append(fe.Recs, r)
		}
	}
	return nil
}

// agModel resolves an "ag-enum:<n>" placeholder with the learned names.
func agModel(model string, models map[uint64]string) string {
	if !strings.HasPrefix(model, "ag-enum:") {
		return model
	}
	n, _ := strconv.ParseUint(strings.TrimPrefix(model, "ag-enum:"), 10, 64)
	if id, ok := models[n]; ok {
		return canonicalAGModel(id)
	}
	return "antigravity-model-" + strconv.FormatUint(n, 10)
}

// Antigravity logs serving variants of one model under their own ids
// ("gemini-3.8-flash-control", "gemini-4-neon-h", "gemini-4-hydrogen-tiered-high",
// "claude-opus-4-6-thinking"); they count as the model itself.
var (
	agVariantRe = regexp.MustCompile(`(-(control|tiered|thinking|high|low|medium))+$`)
	agLetterRe  = regexp.MustCompile(`^(gemini-.*\d.*?)(-[a-z])+$`)
)

func canonicalAGModel(id string) string {
	id = agVariantRe.ReplaceAllString(id, "")
	if m := agLetterRe.FindStringSubmatch(id); m != nil {
		id = m[1]
	}
	return id
}

func fileURIPath(u string) string {
	if !strings.HasPrefix(u, "file://") {
		return u
	}
	p, err := url.Parse(u)
	if err != nil {
		return strings.TrimPrefix(u, "file://")
	}
	return p.Path
}

// preferModelName picks the base name when one enum is logged under
// several serving variants ("gemini-3.8-flash" over "gemini-3.8-flash-control").
func preferModelName(cur, next string) string {
	if cur == "" || len(next) < len(cur) || (len(next) == len(cur) && next < cur) {
		return next
	}
	return cur
}
