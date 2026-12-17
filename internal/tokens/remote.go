package tokens

import (
	"bufio"
	"bytes"
	"compress/gzip"
	"context"
	"encoding/gob"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"time"

	"github.com/medpar/dial/internal/remote"
	"github.com/medpar/dial/internal/state"
)

// Remotes (VPS hosts configured with `dial remote add`) keep their own index:
// `dial remote-agent tokens` refreshes it on the host and returns the files
// that changed since the generation this Mac already has, gzip+gob encoded.

// RemoteRequest is what the Mac sends to `dial remote-agent tokens`.
type RemoteRequest struct {
	ID    string `json:"id"`    // index id the Mac holds
	Since uint64 `json:"since"` // generation the Mac holds
}

// RemotePayload is the host's answer.
type RemotePayload struct {
	ID       string
	Gen      uint64
	Files    []*FileEntry
	Paths    []string
	Meta     map[string]SessMeta
	AGModels map[uint64]string
	Timeline []TimelineEntry
	Host     string
}

// ServeRemote answers a token pull on the host.
func ServeRemote(ctx context.Context, req RemoteRequest) ([]byte, error) {
	idx, err := RefreshLocal(ctx, Options{Workers: 4}, 3*time.Minute)
	if err != nil && idx == nil {
		return nil, err
	}
	host, _ := os.Hostname()
	p := RemotePayload{ID: idx.ID, Gen: idx.Gen, Meta: idx.Meta, AGModels: idx.AGModels, Timeline: Timeline(), Host: host}
	since := req.Since
	if req.ID != idx.ID {
		since = 0
	}
	for path, fe := range idx.Files {
		p.Paths = append(p.Paths, path)
		if fe.Gen > since {
			p.Files = append(p.Files, fe)
		}
	}
	var buf bytes.Buffer
	zw, _ := gzip.NewWriterLevel(&buf, gzip.BestSpeed)
	if err := gob.NewEncoder(zw).Encode(p); err != nil {
		return nil, err
	}
	if err := zw.Close(); err != nil {
		return nil, err
	}
	return buf.Bytes(), nil
}

// RemoteCache is the copy of a host's index kept on this Mac.
type RemoteCache struct {
	Name     string
	SSH      string
	Synced   time.Time
	OK       bool
	Message  string
	Gen      uint64
	Index    *Index
	Timeline []TimelineEntry
	Host     string
}

func remoteCachePath(name string) string {
	return filepath.Join(Dir(), "remotes", name+".gob")
}

// LoadRemoteCache returns the cached index of a remote (empty when never pulled).
func LoadRemoteCache(name string) *RemoteCache {
	rc := &RemoteCache{Name: name}
	f, err := os.Open(remoteCachePath(name))
	if err == nil {
		defer f.Close()
		if gob.NewDecoder(bufio.NewReaderSize(f, 1<<20)).Decode(rc) != nil {
			rc = &RemoteCache{Name: name}
		}
	}
	if rc.Index == nil || rc.Index.Version != indexVersion {
		rc.Index = newIndex()
		rc.Index.ID = ""
		rc.Gen = 0
	}
	return rc
}

func (rc *RemoteCache) save() error {
	path := remoteCachePath(rc.Name)
	if err := os.MkdirAll(filepath.Dir(path), 0o700); err != nil {
		return err
	}
	var buf bytes.Buffer
	if err := gob.NewEncoder(&buf).Encode(rc); err != nil {
		return err
	}
	tmp := path + ".tmp"
	if err := os.WriteFile(tmp, buf.Bytes(), 0o600); err != nil {
		return err
	}
	return os.Rename(tmp, path)
}

// LoadRemoteCaches returns the caches of every configured remote.
func LoadRemoteCaches() []*RemoteCache {
	var out []*RemoteCache
	for _, r := range state.LoadConfig().Remotes {
		out = append(out, LoadRemoteCache(r.Name))
	}
	return out
}

// PullRemote refreshes the cached index of one remote over SSH.
func PullRemote(ctx context.Context, r state.Remote, timeout time.Duration) (*RemoteCache, error) {
	rc := LoadRemoteCache(r.Name)
	rc.SSH = r.SSH
	req, _ := json.Marshal(RemoteRequest{ID: rc.Index.ID, Since: rc.Gen})
	out, err := remote.Run(ctx, r, []string{"remote-agent", "tokens"}, req, timeout)
	if err == nil && len(out) == 0 {
		err = fmt.Errorf("no answer")
	}
	var p RemotePayload
	if err == nil {
		zr, zerr := gzip.NewReader(bytes.NewReader(out))
		if zerr != nil {
			err = fmt.Errorf("dial on %s is too old for token sync; update it with `dial remote install %s`", r.Name, r.Name)
		} else if derr := gob.NewDecoder(zr).Decode(&p); derr != nil {
			err = fmt.Errorf("bad answer from %s: %v", r.Name, derr)
		}
	} else if strings.Contains(err.Error(), "exit status 2") {
		err = fmt.Errorf("dial on %s is too old for token sync; update it with `dial remote install %s`", r.Name, r.Name)
	}
	rc.Synced = time.Now().UTC()
	if err != nil {
		rc.OK, rc.Message = false, err.Error()
		_ = rc.save()
		return rc, err
	}
	if p.ID != rc.Index.ID {
		rc.Index = newIndex()
	}
	rc.Index.ID = p.ID
	for _, fe := range p.Files {
		rc.Index.Files[fe.Path] = fe
	}
	keep := make(map[string]bool, len(p.Paths))
	for _, path := range p.Paths {
		keep[path] = true
	}
	for path := range rc.Index.Files {
		if !keep[path] {
			delete(rc.Index.Files, path)
		}
	}
	if p.Meta != nil {
		rc.Index.Meta = p.Meta
	}
	if p.AGModels != nil {
		rc.Index.AGModels = p.AGModels
	}
	rc.Index.Gen = p.Gen
	rc.Gen = p.Gen
	rc.Timeline = p.Timeline
	rc.Host = p.Host
	rc.OK, rc.Message = true, fmt.Sprintf("%d files updated", len(p.Files))
	return rc, rc.save()
}
