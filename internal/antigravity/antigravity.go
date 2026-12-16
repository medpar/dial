// Package antigravity reads, writes and meters Google Antigravity logins
// shared by the `agy` CLI, Antigravity.app (2.x) and Antigravity IDE (2.6+).
//
// Storage follows agy's slottedTokenStorage protocol:
//   - Keyring hosts (macOS login keychain, Linux Secret Service via secret-tool):
//     service "gemini", user "antigravity-unified" when
//     ~/.gemini/antigravity-unified-session exists, else "antigravity".
//     On macOS, go-keyring stores "go-keyring-base64:<base64(json)>".
//   - File hosts (headless Linux, WSL, AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1,
//     DIAL_AGY_STORE=file, or isolated temp HOME):
//     ~/.gemini/antigravity-cli/antigravity-oauth-token (legacy) or
//     antigravity-oauth-token-unified + antigravity-oauth-token-unified-session.
//   - Updates are written in place (-U) and verified via read-back so macOS
//     Keychain ACLs stay intact. Existing jetski-standalone-oauth-token(-unified)
//     fallback files are updated only after primary write verification succeeds.
//   - Quota is fetched through the official unmodified `agy usage --json` CLI
//     (zero direct internal Google HTTP calls).
package antigravity

import (
	"bytes"
	"context"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io/fs"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"time"

	"github.com/medpar/dial/internal/fsutil"
	"github.com/medpar/dial/internal/jwt"
	"github.com/medpar/dial/internal/keychain"
	"github.com/medpar/dial/internal/paths"
	"github.com/medpar/dial/internal/usage"
)

const (
	KeyringService = "gemini"
	KeyringLegacy  = "antigravity"
	KeyringUnified = "antigravity-unified"

	goKeyringB64Prefix = "go-keyring-base64:"
	goKeyringHexPrefix = "go-keyring-encoded:"

	CredFile = "credential.json"
)

var (
	ErrNoLogin   = errors.New("no Antigravity login found")
	ErrSignedOut = errors.New("Antigravity session signed out or expired")
	ErrEnvAuth   = errors.New("Antigravity is configured via environment variable rather than a Google account")
)

var envAuthVars = []string{"GEMINI_API_KEY", "GOOGLE_API_KEY", "AGY_ADC_AUTH", "GOOGLE_GENAI_USE_VERTEXAI"}

// Credential is the decoded JSON payload stored by agy, preserving every
// unknown field losslessly so a switch never drops fields newer agy adds.
type Credential struct {
	Raw map[string]json.RawMessage
}

type Token struct {
	AccessToken  string `json:"access_token,omitempty"`
	RefreshToken string `json:"refresh_token,omitempty"`
	TokenType    string `json:"token_type,omitempty"`
	Expiry       string `json:"expiry,omitempty"`
	IDToken      string `json:"id_token,omitempty"`
}

// Parse decodes raw bytes (plain JSON, go-keyring-base64, go-keyring-encoded, or hex).
func Parse(raw []byte) (*Credential, error) {
	decoded := DecodeRaw(raw)
	if len(bytes.TrimSpace(decoded)) == 0 {
		return &Credential{Raw: map[string]json.RawMessage{}}, nil
	}
	c := &Credential{Raw: map[string]json.RawMessage{}}
	if err := json.Unmarshal(decoded, &c.Raw); err != nil {
		return nil, fmt.Errorf("parse antigravity credential: %w", err)
	}
	return c, nil
}

// Load reads a decoded credential JSON file from disk (e.g. from the vault).
func Load(path string) (*Credential, error) {
	data, err := os.ReadFile(path)
	if err != nil {
		return nil, err
	}
	return Parse(data)
}

func (c *Credential) Bytes() ([]byte, error) {
	if c == nil || c.Raw == nil {
		return []byte("{}"), nil
	}
	return json.Marshal(c.Raw)
}

func (c *Credential) Save(path string) error {
	data, err := fsutil.MarshalIndent(c.Raw)
	if err != nil {
		return err
	}
	return fsutil.WriteFileAtomic(path, data, 0o600)
}

func (c *Credential) str(k string) string {
	if c == nil {
		return ""
	}
	var s string
	_ = json.Unmarshal(c.Raw[k], &s)
	return s
}

func (c *Credential) Unified() bool {
	if c == nil {
		return false
	}
	var b bool
	_ = json.Unmarshal(c.Raw["unified"], &b)
	return b
}

func (c *Credential) AuthMethod() string {
	m := strings.TrimSpace(c.str("auth_method"))
	if m == "" {
		return "oauth"
	}
	return m
}

func (c *Credential) Token() Token {
	var t Token
	if c != nil {
		_ = json.Unmarshal(c.Raw["token"], &t)
	}
	return t
}

func (c *Credential) Email() string {
	if e := strings.TrimSpace(c.str("id_token_email")); e != "" {
		return strings.ToLower(e)
	}
	if e := strings.TrimSpace(c.str("email")); e != "" {
		return strings.ToLower(e)
	}
	for _, tok := range []string{c.str("id_token"), c.Token().IDToken} {
		if tok == "" {
			continue
		}
		if claims, err := jwt.Claims(tok); err == nil {
			if e, ok := claims["email"].(string); ok && strings.TrimSpace(e) != "" {
				return strings.ToLower(strings.TrimSpace(e))
			}
		}
	}
	return ""
}

func (c *Credential) Name() string {
	for _, tok := range []string{c.str("id_token"), c.Token().IDToken} {
		if tok == "" {
			continue
		}
		if claims, err := jwt.Claims(tok); err == nil {
			if n, ok := claims["name"].(string); ok && strings.TrimSpace(n) != "" {
				return strings.TrimSpace(n)
			}
		}
	}
	return ""
}

func (c *Credential) HasLogin() bool {
	if c == nil {
		return false
	}
	t := c.Token()
	return t.RefreshToken != "" || t.AccessToken != ""
}

func (c *Credential) RefreshToken() string {
	t := c.Token()
	if t.RefreshToken != "" {
		return t.RefreshToken
	}
	return t.AccessToken
}

func (c *Credential) Expiry() time.Time {
	s := c.Token().Expiry
	if s == "" {
		return time.Time{}
	}
	t, err := time.Parse(time.RFC3339Nano, s)
	if err != nil {
		return time.Time{}
	}
	return t.UTC()
}

// Key matches vault.Profile.Key for antigravity profiles.
func (c *Credential) Key() string {
	e := c.Email()
	if e == "" {
		return ""
	}
	return "antigravity:" + e
}

func (c *Credential) Equal(o *Credential) bool {
	if c == nil || o == nil {
		return false
	}
	ct, ot := c.Token(), o.Token()
	return ct.RefreshToken == ot.RefreshToken && ct.AccessToken == ot.AccessToken && c.Unified() == o.Unified() && c.Email() == o.Email()
}

// Newer reports whether c has a fresher access token or refresh token than o.
func (c *Credential) Newer(o *Credential) bool {
	if o == nil || !o.HasLogin() {
		return c.HasLogin()
	}
	if !c.HasLogin() {
		return false
	}
	ce, oe := c.Expiry(), o.Expiry()
	if !ce.IsZero() && !oe.IsZero() {
		return ce.After(oe)
	}
	return c.Token().AccessToken != o.Token().AccessToken && !ce.IsZero()
}

// MergeRefreshed updates only token.access_token and token.expiry from fresh
// if fresh belongs to the same email and has a newer expiry.
func (c *Credential) MergeRefreshed(fresh *Credential) bool {
	if c == nil || fresh == nil || !fresh.HasLogin() {
		return false
	}
	if c.Email() != "" && fresh.Email() != "" && c.Email() != fresh.Email() {
		return false
	}
	ft := fresh.Token()
	ct := c.Token()
	if ft.AccessToken == "" || ft.AccessToken == ct.AccessToken {
		return false
	}
	if fe, ce := fresh.Expiry(), c.Expiry(); fe.IsZero() || (!ce.IsZero() && !fe.After(ce)) {
		return false
	}
	tokMap := map[string]any{}
	_ = json.Unmarshal(c.Raw["token"], &tokMap)
	tokMap["access_token"] = ft.AccessToken
	if ft.Expiry != "" {
		tokMap["expiry"] = ft.Expiry
	}
	if ft.RefreshToken != "" {
		tokMap["refresh_token"] = ft.RefreshToken
	}
	b, err := json.Marshal(tokMap)
	if err != nil {
		return false
	}
	c.Raw["token"] = b
	return true
}

// DecodeRaw unwraps hex / go-keyring-base64 / go-keyring-encoded envelopes.
func DecodeRaw(raw []byte) []byte {
	s := strings.TrimSpace(string(raw))
	if strings.HasPrefix(s, "0x") || strings.HasPrefix(s, "0X") {
		if b, err := hex.DecodeString(s[2:]); err == nil {
			s = strings.TrimSpace(string(b))
		}
	}
	switch {
	case strings.HasPrefix(s, goKeyringB64Prefix):
		if b, err := base64.StdEncoding.DecodeString(strings.TrimPrefix(s, goKeyringB64Prefix)); err == nil {
			return b
		}
	case strings.HasPrefix(s, goKeyringHexPrefix):
		if b, err := hex.DecodeString(strings.TrimPrefix(s, goKeyringHexPrefix)); err == nil {
			return b
		}
	}
	return []byte(s)
}

// EncodeKeyring wraps raw JSON in go-keyring-base64 for macOS Keychain storage.
func EncodeKeyring(jsonBytes []byte) []byte {
	return []byte(goKeyringB64Prefix + base64.StdEncoding.EncodeToString(jsonBytes))
}

// ActiveEnvAuth returns the name of any env var overriding Google account auth.
func ActiveEnvAuth() string {
	for _, k := range envAuthVars {
		if os.Getenv(k) != "" {
			return k
		}
	}
	return ""
}

// Store abstracts reading/writing one agy slot (legacy or unified).
type slot interface {
	read() ([]byte, error)
	write(jsonBytes []byte) error
}

// Target represents one slottedTokenStorage (legacy + unified + flag file).
type Target struct {
	legacy         slot
	unified        slot
	flag           string
	standalone     string // optional ~/.gemini/jetski-standalone-oauth-token
	standaloneUnif string // optional ~/.gemini/jetski-standalone-oauth-token-unified
	useFile        bool
	describe       string
}

func (t Target) Describe() string { return t.describe }

func (t Target) onUnified() bool {
	_, err := os.Stat(t.flag)
	return err == nil
}

// Read returns the active credential (preferring the active track, falling back
// to the other track if the preferred one is absent).
func (t Target) Read() (*Credential, error) {
	first, second := t.legacy, t.unified
	if t.onUnified() {
		first, second = t.unified, t.legacy
	}
	raw, err := first.read()
	if errors.Is(err, ErrNoLogin) {
		raw, err = second.read()
	}
	if err != nil {
		return nil, err
	}
	return Parse(raw)
}

// ReadBoth returns all non-empty credentials across unified and legacy slots
// (for import when both exist and differ).
func (t Target) ReadBoth() []*Credential {
	var out []*Credential
	seen := map[string]bool{}
	for _, sl := range []slot{t.unified, t.legacy} {
		raw, err := sl.read()
		if err != nil {
			continue
		}
		c, err := Parse(raw)
		if err != nil || !c.HasLogin() || c.Email() == "" || seen[c.Email()] {
			continue
		}
		seen[c.Email()] = true
		out = append(out, c)
	}
	return out
}

// Write stores c on its matching track (unified vs legacy), toggles the
// unified-session flag file, and verifies read-back. The other slot is left
// untouched as a safety backup.
func (t Target) Write(c *Credential) error {
	if c == nil || !c.HasLogin() {
		return errors.New("cannot write empty Antigravity credential")
	}
	jsonBytes, err := c.Bytes()
	if err != nil {
		return err
	}
	if c.Unified() {
		if err := t.unified.write(jsonBytes); err != nil {
			return err
		}
		if err := touchFlag(t.flag); err != nil {
			return fmt.Errorf("create unified session flag: %w", err)
		}
		syncStandalone(t.standaloneUnif, jsonBytes)
	} else {
		if err := t.legacy.write(jsonBytes); err != nil {
			return err
		}
		if err := os.Remove(t.flag); err != nil && !errors.Is(err, fs.ErrNotExist) {
			return fmt.Errorf("remove unified session flag: %w", err)
		}
		syncStandalone(t.standalone, jsonBytes)
	}
	// Verify read-back.
	got, err := t.Read()
	if err != nil {
		return fmt.Errorf("verify Antigravity write: %w", err)
	}
	if !got.Equal(c) {
		return errors.New("verify Antigravity write: stored credential did not match")
	}
	return nil
}

func touchFlag(path string) error {
	if err := os.MkdirAll(filepath.Dir(path), 0o700); err != nil {
		return err
	}
	f, err := os.OpenFile(path, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0o600)
	if errors.Is(err, fs.ErrExist) {
		return nil
	}
	if err != nil {
		return err
	}
	return f.Close()
}

func syncStandalone(path string, jsonBytes []byte) {
	if path == "" || !fsutil.Exists(path) {
		return
	}
	_ = fsutil.WriteFileAtomic(path, jsonBytes, 0o600)
}

func forceFileStorage() bool {
	for _, k := range []string{"DIAL_AGY_STORE", "AGY_CLI_FORCE_FILE_TOKEN_STORAGE"} {
		v := strings.ToLower(strings.TrimSpace(os.Getenv(k)))
		if v == "file" || v == "1" || v == "true" {
			return true
		}
	}
	return false
}

func isWSL() bool {
	if os.Getenv("WSL_DISTRO_NAME") != "" || os.Getenv("WSL_INTEROP") != "" {
		return true
	}
	_, err := os.Stat("/proc/sys/fs/binfmt_misc/WSLInterop")
	return err == nil
}

// DefaultTarget returns the live agy / Antigravity credential target.
func DefaultTarget() Target {
	gem := paths.GeminiDir()
	standalone := filepath.Join(gem, "jetski-standalone-oauth-token")
	standaloneUnif := filepath.Join(gem, "jetski-standalone-oauth-token-unified")

	if !forceFileStorage() {
		if runtime.GOOS == "darwin" {
			return Target{
				legacy:         macSlot{user: KeyringLegacy},
				unified:        macSlot{user: KeyringUnified},
				flag:           paths.AntigravityUnifiedFlag(),
				standalone:     standalone,
				standaloneUnif: standaloneUnif,
				describe:       "macOS Keychain (gemini)",
			}
		}
		if runtime.GOOS == "linux" && !isWSL() && keychain.SecretToolAvailable() {
			return Target{
				legacy:         linuxSlot{user: KeyringLegacy},
				unified:        linuxSlot{user: KeyringUnified},
				flag:           paths.AntigravityUnifiedFlag(),
				standalone:     standalone,
				standaloneUnif: standaloneUnif,
				describe:       "Linux Secret Service (gemini)",
			}
		}
	}
	t := FileTarget(paths.Home())
	t.standalone = standalone
	t.standaloneUnif = standaloneUnif
	return t
}

// FileTarget returns the file-backed slotted storage rooted at home.
func FileTarget(home string) Target {
	base := paths.AntigravityTokenFile(home)
	return Target{
		legacy:   fileSlot{path: base},
		unified:  fileSlot{path: base + "-unified"},
		flag:     base + "-unified-session",
		useFile:  true,
		describe: base,
	}
}

type macSlot struct{ user string }

func (m macSlot) read() ([]byte, error) {
	b, err := keychain.Get(KeyringService, m.user)
	if errors.Is(err, keychain.ErrNotFound) {
		return nil, ErrNoLogin
	}
	return b, err
}

func (m macSlot) write(jsonBytes []byte) error {
	return keychain.Set(KeyringService, m.user, EncodeKeyring(jsonBytes))
}

type linuxSlot struct{ user string }

func (l linuxSlot) read() ([]byte, error) {
	b, err := keychain.LinuxGet(KeyringService, l.user)
	if errors.Is(err, keychain.ErrNotFound) {
		return nil, ErrNoLogin
	}
	return b, err
}

func (l linuxSlot) write(jsonBytes []byte) error {
	return keychain.LinuxSet(KeyringService, l.user, "antigravity", jsonBytes)
}

type fileSlot struct{ path string }

func (f fileSlot) read() ([]byte, error) {
	b, err := os.ReadFile(f.path)
	if errors.Is(err, fs.ErrNotExist) {
		return nil, ErrNoLogin
	}
	return b, err
}

func (f fileSlot) write(jsonBytes []byte) error {
	return fsutil.WriteFileAtomic(f.path, jsonBytes, 0o600)
}

// UsageEnvelope mirrors `agy usage --json`.
type usageEnvelope struct {
	Status  string `json:"status"`
	Command struct {
		Name string `json:"name"`
		Data struct {
			Groups []struct {
				Name    string `json:"name"`
				Buckets []struct {
					ID                string   `json:"id"`
					Name              string   `json:"name"`
					Window            string   `json:"window"`
					RemainingFraction *float64 `json:"remaining_fraction"`
					ResetTime         string   `json:"reset_time"`
				} `json:"buckets"`
			} `json:"groups"`
		} `json:"data"`
	} `json:"command"`
}

// FetchUsage calls the official `agy usage --json` binary.
// When cred is non-nil (inactive profile), it stages cred in a private 0700
// temp HOME with AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1 and returns any refreshed
// credential written back by agy (without ever touching the live keychain).
func FetchUsage(ctx context.Context, agyBin string, cred *Credential) (usage.Report, *Credential, error) {
	ctx, cancel := context.WithTimeout(ctx, 25*time.Second)
	defer cancel()

	var cmd *exec.Cmd
	var stagedTarget Target
	var scratch string

	if cred != nil {
		var err error
		scratch, err = os.MkdirTemp("", "dial-agy-usage-*")
		if err != nil {
			return usage.Report{}, nil, err
		}
		defer os.RemoveAll(scratch)
		_ = os.Chmod(scratch, 0o700)
		stagedTarget = FileTarget(scratch)
		if err := stagedTarget.Write(cred); err != nil {
			return usage.Report{}, nil, err
		}
		env := []string{
			"PATH=/usr/bin:/bin",
			"HOME=" + scratch,
			"TMPDIR=" + scratch,
			"XDG_CONFIG_HOME=" + filepath.Join(scratch, ".config"),
			"XDG_CACHE_HOME=" + filepath.Join(scratch, ".cache"),
			"AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1",
			"AGY_CLI_DISABLE_AUTO_UPDATE=1",
			"SSH_CONNECTION=1 2 3 4",
		}
		for _, k := range []string{"http_proxy", "https_proxy", "all_proxy", "no_proxy", "HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NO_PROXY"} {
			if v := os.Getenv(k); v != "" {
				env = append(env, k+"="+v)
			}
		}
		cmd = exec.CommandContext(ctx, agyBin, "usage", "--json")
		cmd.Env = env
		cmd.Dir = scratch
	} else {
		var env []string
		for _, kv := range os.Environ() {
			k, _, _ := strings.Cut(kv, "=")
			if k == "ELECTRON_RUN_AS_NODE" {
				continue
			}
			env = append(env, kv)
		}
		if forceFileStorage() {
			env = append(env, "AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1")
		}
		env = append(env, "AGY_CLI_DISABLE_AUTO_UPDATE=1")
		cmd = exec.CommandContext(ctx, agyBin, "usage", "--json")
		cmd.Env = env
	}

	var stdout, stderr bytes.Buffer
	cmd.Stdout, cmd.Stderr = &stdout, &stderr
	err := cmd.Run()

	var refreshed *Credential
	if scratch != "" {
		if got, rerr := stagedTarget.Read(); rerr == nil && got.HasLogin() {
			refreshed = got
		}
	}

	if err != nil {
		msg := strings.TrimSpace(stderr.String())
		low := strings.ToLower(msg)
		for _, needle := range []string{"please sign in", "not signed in", "not logged in", "unauthenticated", "invalid_grant", "token has been expired or revoked"} {
			if strings.Contains(low, needle) {
				return usage.Report{}, refreshed, ErrSignedOut
			}
		}
		if ctx.Err() == context.DeadlineExceeded {
			return usage.Report{}, refreshed, errors.New("agy usage timed out")
		}
		if msg == "" {
			msg = err.Error()
		}
		if len(msg) > 200 {
			msg = msg[:200] + "…"
		}
		return usage.Report{}, refreshed, fmt.Errorf("agy usage: %s", msg)
	}

	rep, perr := ParseUsageJSON(stdout.Bytes())
	return rep, refreshed, perr
}

// ParseUsageJSON converts `agy usage --json` output into a dial usage.Report.
func ParseUsageJSON(data []byte) (usage.Report, error) {
	var env usageEnvelope
	if err := json.Unmarshal(data, &env); err != nil {
		return usage.Report{}, fmt.Errorf("parse agy usage: %w", err)
	}
	if env.Status != "SUCCESS" || env.Command.Name != "usage" {
		return usage.Report{}, errors.New("agy usage returned non-success response")
	}
	rep := usage.Report{
		Provider:  "antigravity",
		AuthState: usage.AuthOK,
		FetchedAt: time.Now().UTC(),
		Windows:   []usage.Window{},
	}
	for _, g := range env.Command.Data.Groups {
		shortGroup := shortGroupName(g.Name)
		// Emit 5h before weekly within each group.
		for _, wantWin := range []string{"5h", "weekly", ""} {
			for _, b := range g.Buckets {
				if wantWin != "" && b.Window != wantWin {
					continue
				}
				if wantWin == "" && (b.Window == "5h" || b.Window == "weekly") {
					continue
				}
				if b.RemainingFraction == nil {
					continue
				}
				rem := *b.RemainingFraction
				if rem < 0 {
					rem = 0
				}
				if rem > 1 {
					rem = 1
				}
				used := (1.0 - rem) * 100.0
				winLabel := "Window"
				var winSec int64
				switch b.Window {
				case "5h":
					winLabel = "5h"
					winSec = 5 * 3600
				case "weekly":
					winLabel = "Weekly"
					winSec = 7 * 86400
				default:
					if b.Name != "" {
						winLabel = b.Name
					}
				}
				label := shortGroup + " · " + winLabel
				var resetsAt *time.Time
				if b.ResetTime != "" {
					if ts, err := time.Parse(time.RFC3339Nano, b.ResetTime); err == nil && ts.Unix() > 0 {
						u := ts.UTC()
						resetsAt = &u
					}
				}
				if used >= 99.9 {
					used = 100
					rep.LimitReached = true
				}
				rep.Windows = append(rep.Windows, usage.Window{
					Key:           b.ID,
					Label:         label,
					Group:         g.Name,
					UsedPercent:   used,
					ResetsAt:      resetsAt,
					WindowSeconds: winSec,
				})
			}
		}
	}
	return rep, nil
}

func shortGroupName(name string) string {
	low := strings.ToLower(name)
	switch {
	case strings.Contains(low, "gemini"):
		return "Gemini"
	case strings.Contains(low, "claude") || strings.Contains(low, "gpt"):
		return "Claude/GPT"
	default:
		return strings.TrimSpace(name)
	}
}
