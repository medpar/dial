package tokens

import (
	"bufio"
	"context"
	"encoding/gob"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"os"
	"path/filepath"
	"runtime"
	"sort"
	"strings"
	"sync"
	"time"

	"github.com/klauspost/compress/zstd"
	"github.com/medpar/dial/internal/lock"
	"github.com/medpar/dial/internal/paths"
)

// Dir is where dial keeps its token index and settings: ~/.dial/tokens.
func Dir() string { return filepath.Join(paths.DialHome(), "tokens") }

func indexPath() string { return filepath.Join(Dir(), "index.gob") }

// Lock serializes index writers (the app's refreshes, CLI syncs, remote pulls).
func Lock(timeout time.Duration) (*lock.Lock, error) {
	return lock.Acquire(filepath.Join(Dir(), ".lock"), timeout)
}

// LoadIndex reads the persisted index (an empty one when missing or stale).
func LoadIndex() *Index { return loadIndexFrom(indexPath()) }

func loadIndexFrom(path string) *Index {
	f, err := os.Open(path)
	if err != nil {
		return newIndex()
	}
	defer f.Close()
	var idx Index
	if err := gob.NewDecoder(bufio.NewReaderSize(f, 1<<20)).Decode(&idx); err != nil || idx.Version != indexVersion {
		return newIndex()
	}
	if idx.Files == nil {
		idx.Files = map[string]*FileEntry{}
	}
	if idx.AGModels == nil {
		idx.AGModels = map[uint64]string{}
	}
	if idx.Meta == nil || idx.MetaVersion != metaVersion {
		idx.Meta = map[string]SessMeta{}
		idx.MetaStamp = map[string]string{}
		idx.MetaVersion = metaVersion
	}
	if idx.MetaStamp == nil {
		idx.MetaStamp = map[string]string{}
	}
	return &idx
}

// Save writes the index atomically.
func (idx *Index) Save() error { return saveIndexTo(idx, indexPath()) }

func saveIndexTo(idx *Index, path string) error {
	if err := os.MkdirAll(filepath.Dir(path), 0o700); err != nil {
		return err
	}
	tmp, err := os.CreateTemp(filepath.Dir(path), ".index-*")
	if err != nil {
		return err
	}
	name := tmp.Name()
	defer os.Remove(name)
	w := bufio.NewWriterSize(tmp, 1<<20)
	if err := gob.NewEncoder(w).Encode(idx); err != nil {
		tmp.Close()
		return err
	}
	if err := w.Flush(); err != nil {
		tmp.Close()
		return err
	}
	if err := tmp.Chmod(0o600); err != nil {
		tmp.Close()
		return err
	}
	if err := tmp.Close(); err != nil {
		return err
	}
	return os.Rename(name, path)
}

// Progress reports a refresh's advance.
type Progress struct {
	Phase      string `json:"phase"`
	Done       int    `json:"done"`
	Total      int    `json:"total"`
	Bytes      int64  `json:"bytes"`
	TotalBytes int64  `json:"total_bytes"`
}

// Options tunes a refresh.
type Options struct {
	Full     bool // drop the index and parse everything again
	Workers  int
	Progress func(Progress)
	// Lazy skips writing the index when it was saved less than lazySave
	// ago: the next pass re-reads only the lines appended since, so the
	// live dashboard doesn't rewrite the whole file every few seconds.
	Lazy bool
}

const lazySave = 5 * time.Minute

type cand struct {
	path, source, profile string
	size, mtime           int64
}

// Roots lists the directories dial reads, by source.
type Roots struct {
	Claude      []string
	Codex       []codexHome
	Antigravity []string
	Gemini      string
}

type codexHome struct{ dir, profile string }

// DiscoverRoots finds every log directory on this machine.
func DiscoverRoots() Roots {
	var r Roots
	seen := map[string]bool{}
	addClaude := func(p string) {
		real, err := filepath.EvalSymlinks(p)
		if err != nil || seen[real] {
			return
		}
		seen[real] = true
		r.Claude = append(r.Claude, real)
	}
	addClaude(filepath.Join(paths.ClaudeConfigDir(), "projects"))
	addClaude(filepath.Join(paths.Home(), ".claude", "projects"))
	addClaude(filepath.Join(paths.Home(), ".config", "claude", "projects"))
	if runs, _ := filepath.Glob(filepath.Join(paths.DialHome(), "run", "claude", "*", "projects")); len(runs) > 0 {
		for _, p := range runs {
			addClaude(p)
		}
	}

	addCodex := func(dir, profile string) {
		real, err := filepath.EvalSymlinks(dir)
		if err != nil || seen[real] {
			return
		}
		seen[real] = true
		r.Codex = append(r.Codex, codexHome{dir: real, profile: profile})
	}
	addCodex(paths.CodexHome(), "")
	addCodex(filepath.Join(paths.Home(), ".codex"), "")
	for _, pattern := range []string{
		filepath.Join(paths.DialHome(), "desktop", "codex", "*", "home"),
		filepath.Join(paths.DialHome(), "run", "codex", "*"),
	} {
		homes, _ := filepath.Glob(pattern)
		for _, h := range homes {
			id := filepath.Base(h)
			if id == "home" {
				id = filepath.Base(filepath.Dir(h))
			}
			addCodex(h, "codex:"+id)
		}
	}

	ag, _ := filepath.Glob(filepath.Join(paths.GeminiDir(), "antigravity*", "conversations"))
	sort.Strings(ag)
	r.Antigravity = ag
	if fileExists(filepath.Join(paths.GeminiDir(), "tmp")) {
		r.Gemini = filepath.Join(paths.GeminiDir(), "tmp")
	}
	return r
}

func statCand(path, source, profile string, d fs.DirEntry) (cand, bool) {
	info, err := d.Info()
	if err != nil || !info.Mode().IsRegular() {
		return cand{}, false
	}
	return cand{path: path, source: source, profile: profile, size: info.Size(), mtime: info.ModTime().UnixNano()}, true
}

func (r Roots) candidates() ([]cand, map[string]bool) {
	var out []cand
	live := map[string]bool{} // roots that exist right now
	for _, root := range r.Claude {
		live[root] = true
		_ = filepath.WalkDir(root, func(p string, d fs.DirEntry, err error) error {
			if err != nil {
				return nil
			}
			if d.IsDir() {
				if strings.Count(strings.TrimPrefix(p, root), string(filepath.Separator)) > 3 {
					return filepath.SkipDir
				}
				return nil
			}
			if strings.HasSuffix(p, ".jsonl") {
				if c, ok := statCand(p, SrcClaudeCode, "", d); ok {
					out = append(out, c)
				}
			}
			return nil
		})
	}
	for _, h := range r.Codex {
		for _, sub := range []string{"sessions", "archived_sessions"} {
			root := filepath.Join(h.dir, sub)
			if !fileExists(root) {
				continue
			}
			live[root] = true
			_ = filepath.WalkDir(root, func(p string, d fs.DirEntry, err error) error {
				if err != nil || d.IsDir() {
					return nil
				}
				base := filepath.Base(p)
				if strings.HasPrefix(base, "rollout-") && (strings.HasSuffix(base, ".jsonl") || strings.HasSuffix(base, ".jsonl.zst")) {
					if c, ok := statCand(p, SrcCodex, h.profile, d); ok {
						out = append(out, c)
					}
				}
				return nil
			})
		}
	}
	for _, root := range r.Antigravity {
		live[root] = true
		entries, _ := os.ReadDir(root)
		for _, e := range entries {
			if strings.HasSuffix(e.Name(), ".db") {
				p := filepath.Join(root, e.Name())
				if c, ok := statCand(p, SrcAntigravity, "", e); ok {
					// A live conversation writes to its -wal file first.
					if wi, err := os.Stat(p + "-wal"); err == nil {
						c.size += wi.Size()
						c.mtime = max(c.mtime, wi.ModTime().UnixNano())
					}
					out = append(out, c)
				}
			}
		}
	}
	if r.Gemini != "" {
		live[r.Gemini] = true
		chats, _ := filepath.Glob(filepath.Join(r.Gemini, "*", "chats", "*.json*"))
		for _, p := range chats {
			if info, err := os.Stat(p); err == nil && info.Mode().IsRegular() {
				out = append(out, cand{path: p, source: SrcGemini, size: info.Size(), mtime: info.ModTime().UnixNano()})
			}
		}
	}
	return out, live
}

// Refresh brings the index up to date with the logs on disk and reports
// whether anything changed.
func (idx *Index) Refresh(ctx context.Context, opt Options) (bool, error) {
	if opt.Full {
		*idx = *newIndex()
	}
	roots := DiscoverRoots()
	cands, live := roots.candidates()
	report := func(p Progress) {
		if opt.Progress != nil {
			opt.Progress(p)
		}
	}
	report(Progress{Phase: "discover", Total: len(cands)})

	type job struct {
		c   cand
		old *FileEntry
	}
	var jobs []job
	present := make(map[string]bool, len(cands))
	var totalBytes int64
	for _, c := range cands {
		present[c.path] = true
		old := idx.Files[c.path]
		if old != nil && !old.Gone && old.Size == c.size && old.MTime == c.mtime && old.Source == c.source {
			continue
		}
		jobs = append(jobs, job{c: c, old: old})
		growth := c.size
		if old != nil && old.Offset > 0 && c.size >= old.Offset {
			growth = c.size - old.Offset
		}
		totalBytes += growth
	}
	changed := false
	// Files the apps deleted keep their records: the dashboard is a history.
	for path, fe := range idx.Files {
		if present[path] || fe.Gone {
			continue
		}
		underLive := false
		for root := range live {
			if strings.HasPrefix(path, root+string(filepath.Separator)) {
				underLive = true
				break
			}
		}
		if underLive {
			fe.Gone = true
			changed = true
		}
	}

	gen := idx.Gen + 1
	if len(jobs) > 0 {
		// Big files first so the pool stays busy to the end.
		sort.Slice(jobs, func(i, j int) bool { return jobs[i].c.size > jobs[j].c.size })
		workers := opt.Workers
		if workers <= 0 {
			workers = min(runtime.NumCPU(), 10)
		}
		type result struct {
			fe     *FileEntry
			models map[uint64]string
			bytes  int64
		}
		in := make(chan job)
		outc := make(chan result)
		var wg sync.WaitGroup
		for w := 0; w < workers; w++ {
			wg.Add(1)
			go func() {
				defer wg.Done()
				for j := range in {
					fe, models, n := processFile(ctx, j.c, j.old)
					select {
					case outc <- result{fe: fe, models: models, bytes: n}:
					case <-ctx.Done():
						return
					}
				}
			}()
		}
		go func() {
			defer close(in)
			for _, j := range jobs {
				select {
				case in <- j:
				case <-ctx.Done():
					return
				}
			}
		}()
		go func() { wg.Wait(); close(outc) }()
		done, doneBytes := 0, int64(0)
		last := time.Time{}
		for r := range outc {
			done++
			doneBytes += r.bytes
			if r.fe != nil {
				r.fe.Gen = gen
				idx.Files[r.fe.Path] = r.fe
				for k, v := range r.models {
					idx.AGModels[k] = preferModelName(idx.AGModels[k], v)
				}
				changed = true
			}
			if time.Since(last) > 150*time.Millisecond || done == len(jobs) {
				last = time.Now()
				report(Progress{Phase: "parse", Done: done, Total: len(jobs), Bytes: doneBytes, TotalBytes: totalBytes})
			}
		}
		if err := ctx.Err(); err != nil {
			return changed, err
		}
	}
	if idx.refreshMeta(ctx, roots) {
		changed = true
	}
	if changed {
		idx.Gen = gen
		idx.Updated = time.Now().UTC()
	}
	return changed, nil
}

// processFile parses one candidate, resuming append-only logs where the
// previous pass stopped. It returns the new entry and the bytes it read.
func processFile(ctx context.Context, c cand, old *FileEntry) (*FileEntry, map[uint64]string, int64) {
	fe := &FileEntry{Path: c.path, Source: c.source, Profile: c.profile}
	appendOnly := c.source == SrcClaudeCode || (c.source == SrcCodex && !strings.HasSuffix(c.path, ".zst"))
	if old != nil && appendOnly && !old.Gone && old.Source == c.source && old.Offset > 0 && c.size >= old.Offset && old.Err == "" {
		cp := *old
		cp.Recs = append([]Rec(nil), old.Recs...)
		fe = &cp
		fe.Profile = c.profile
	}
	fe.Size, fe.MTime, fe.Gone, fe.Err = c.size, c.mtime, false, ""
	var models map[uint64]string
	var err error
	var read int64
	switch c.source {
	case SrcClaudeCode:
		read, err = parseAppendOnly(fe, newCCParser(fe).line)
	case SrcCodex:
		p := &cxParser{fe: fe}
		if strings.HasSuffix(c.path, ".zst") {
			fe.Recs, fe.CxPrev, fe.CxModel, fe.CxTier = nil, [5]int64{}, "", ""
			read, err = parseZstd(fe, p.line)
		} else {
			read, err = parseAppendOnly(fe, p.line)
		}
	case SrcAntigravity:
		models = map[uint64]string{}
		err = parseAntigravity(ctx, fe, models)
		read = c.size
	case SrcGemini:
		err = parseGemini(fe)
		read = c.size
	}
	if err != nil {
		fe.Err = err.Error()
	}
	return fe, models, read
}

func parseAppendOnly(fe *FileEntry, fn func([]byte)) (int64, error) {
	f, err := os.Open(fe.Path)
	if err != nil {
		return 0, err
	}
	defer f.Close()
	if fe.Offset > 0 {
		if _, err := f.Seek(fe.Offset, io.SeekStart); err != nil {
			return 0, err
		}
	}
	n, err := scanLines(f, false, fn)
	fe.Offset += n
	return n, err
}

var zstdPool = sync.Pool{New: func() any {
	d, _ := zstd.NewReader(nil, zstd.WithDecoderConcurrency(1), zstd.WithDecoderLowmem(false))
	return d
}}

func parseZstd(fe *FileEntry, fn func([]byte)) (int64, error) {
	f, err := os.Open(fe.Path)
	if err != nil {
		return 0, err
	}
	defer f.Close()
	dec := zstdPool.Get().(*zstd.Decoder)
	defer zstdPool.Put(dec)
	if err := dec.Reset(bufio.NewReaderSize(f, 256<<10)); err != nil {
		return 0, err
	}
	_, err = scanLines(dec, true, fn)
	fe.Offset = fe.Size
	return fe.Size, err
}

// refreshMeta re-reads the apps' session indexes that changed.
func (idx *Index) refreshMeta(ctx context.Context, roots Roots) bool {
	changed := false
	stamp := func(p string) (string, bool) {
		info, err := os.Stat(p)
		if err != nil {
			return "", false
		}
		s := fmt.Sprintf("%d:%d", info.Size(), info.ModTime().UnixNano())
		if wi, err := os.Stat(p + "-wal"); err == nil {
			s += fmt.Sprintf(":%d:%d", wi.Size(), wi.ModTime().UnixNano())
		}
		return s, idx.MetaStamp[p] != s
	}
	// Claude Desktop Code-tab session records (main app and dial's windows).
	var desk []string
	for _, pattern := range []string{
		filepath.Join(paths.ClaudeDesktopData(), "claude-code-sessions", "*", "*", "*.json"),
		filepath.Join(paths.DialHome(), "desktop", "claude", "*", "claude-code-sessions", "*", "*", "*.json"),
	} {
		m, _ := filepath.Glob(pattern)
		desk = append(desk, m...)
	}
	for _, p := range desk {
		s, dirty := stamp(p)
		if !dirty {
			continue
		}
		if keys, m, ok := readDesktopSession(p); ok {
			for _, k := range keys {
				idx.Meta[k] = mergeMeta(idx.Meta[k], m)
			}
		}
		idx.MetaStamp[p] = s
		changed = true
	}
	// Codex thread tables.
	for _, h := range roots.Codex {
		dbs, _ := filepath.Glob(filepath.Join(h.dir, "state_*.sqlite"))
		for _, db := range dbs {
			s, dirty := stamp(db)
			if !dirty {
				continue
			}
			if rows, err := readCodexThreads(ctx, db); err == nil {
				for k, m := range rows {
					idx.Meta[k] = mergeMeta(idx.Meta[k], m)
				}
				idx.MetaStamp[db] = s
				changed = true
			}
		}
	}
	// Antigravity conversation summaries.
	sums, _ := filepath.Glob(filepath.Join(paths.GeminiDir(), "antigravity*", "conversation_summaries.db"))
	for _, db := range sums {
		s, dirty := stamp(db)
		if !dirty {
			continue
		}
		if rows, err := readAGSummaries(ctx, db); err == nil {
			for k, m := range rows {
				idx.Meta[k] = mergeMeta(idx.Meta[k], m)
			}
			idx.MetaStamp[db] = s
			changed = true
		}
	}
	return changed
}

// mergeMeta overlays non-empty fields of b on a.
func mergeMeta(a, b SessMeta) SessMeta {
	if b.Title != "" {
		a.Title = b.Title
	}
	if b.Account != "" {
		a.Account = b.Account
	}
	if b.SSHHost != "" {
		a.SSHHost = b.SSHHost
	}
	if b.CWD != "" {
		a.CWD = b.CWD
	}
	if b.Model != "" {
		a.Model = b.Model
	}
	if b.Tokens > a.Tokens {
		a.Tokens = b.Tokens
	}
	if b.Created != 0 && (a.Created == 0 || b.Created < a.Created) {
		a.Created = b.Created
	}
	if b.Updated > a.Updated {
		a.Updated = b.Updated
	}
	if b.Source != "" {
		a.Source = b.Source
	}
	return a
}

// RefreshLocal loads, refreshes and saves the local index under the lock.
// When another process holds the lock it returns the index as last saved.
func RefreshLocal(ctx context.Context, opt Options, wait time.Duration) (*Index, error) {
	l, err := Lock(wait)
	if err != nil {
		return LoadIndex(), nil
	}
	defer l.Release()
	idx := LoadIndex()
	changed, err := idx.Refresh(ctx, opt)
	if changed && opt.Lazy {
		if st, serr := os.Stat(indexPath()); serr == nil && time.Since(st.ModTime()) < lazySave {
			changed = false
		}
	}
	if changed {
		if serr := idx.Save(); serr != nil && err == nil {
			err = serr
		}
	}
	if err != nil && errors.Is(err, context.Canceled) {
		return idx, err
	}
	return idx, err
}
