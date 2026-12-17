package tokens

import (
	"bufio"
	"encoding/json"
	"encoding/xml"
	"errors"
	"io/fs"
	"net/http"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"sync"
	"time"

	"github.com/medpar/dial/internal/fsutil"
	"github.com/medpar/dial/internal/state"
	"github.com/medpar/dial/internal/vault"
)

// Settings are the user's choices for the token dashboard.
type Settings struct {
	// Currency is the display currency: "USD" (default) or "EUR".
	Currency string `json:"currency,omitempty"`
	// Accounts holds per-account labels and subscription history, by account key.
	Accounts map[string]AccountSettings `json:"accounts,omitempty"`
	// SkipRemotes leaves configured remotes out of syncs.
	SkipRemotes bool `json:"skip_remotes,omitempty"`
	// Assign maps "unknown:<platform>" to the account that unattributed
	// usage of that platform should count towards (older logs carry no account).
	Assign map[string]string `json:"assign,omitempty"`
}

// AccountSettings customizes one account.
type AccountSettings struct {
	Label string `json:"label,omitempty"`
	// Plans is the subscription history; an empty list means "use the default".
	Plans []Plan `json:"plans,omitempty"`
	// NoPlan marks an account the user pays nothing for (overrides defaults).
	NoPlan bool `json:"no_plan,omitempty"`
}

// Plan is one subscription period.
type Plan struct {
	Name     string  `json:"name"`
	Price    float64 `json:"price"`    // per month
	Currency string  `json:"currency"` // USD or EUR
	Since    string  `json:"since,omitempty"`
	Until    string  `json:"until,omitempty"`
}

func settingsPath() string { return filepath.Join(Dir(), "settings.json") }

// LoadSettings reads ~/.dial/tokens/settings.json.
func LoadSettings() Settings {
	var s Settings
	_ = fsutil.ReadJSON(settingsPath(), &s)
	if s.Accounts == nil {
		s.Accounts = map[string]AccountSettings{}
	}
	if s.Currency == "" {
		s.Currency = "USD"
	}
	return s
}

// SaveSettings writes the settings atomically.
func SaveSettings(s Settings) error {
	return fsutil.WriteJSON(settingsPath(), s, 0o600)
}

// DefaultPlan guesses a subscription from what the provider reports for a
// stored account. The price is the public monthly list price.
func DefaultPlan(provider, plan, tier string) (Plan, bool) {
	p := strings.ToLower(plan + " " + tier)
	usd := func(name string, price float64) (Plan, bool) {
		return Plan{Name: name, Price: price, Currency: "USD"}, true
	}
	switch provider {
	case "claude":
		switch {
		case strings.Contains(p, "enterprise"):
			return usd("Claude Enterprise", 20)
		case strings.Contains(p, "team") && (strings.Contains(p, "max") || strings.Contains(p, "premium")):
			return usd("Claude Team · Premium seat", 125)
		case strings.Contains(p, "team"):
			return usd("Claude Team · Standard seat", 25)
		case strings.Contains(p, "20x"), strings.Contains(p, "ultra"):
			return usd("Claude Ultra", 200)
		case strings.Contains(p, "max"):
			return usd("Claude Max 5x", 100)
		case strings.Contains(p, "pro"):
			return usd("Claude Pro", 20)
		case strings.Contains(p, "free"):
			return usd("Claude Free", 0)
		}
	case "codex":
		switch {
		case strings.Contains(p, "enterprise"), strings.Contains(p, "edu"):
			return usd("ChatGPT Enterprise", 0)
		case strings.Contains(p, "business"), strings.Contains(p, "team"):
			return usd("ChatGPT Business", 25)
		case strings.Contains(p, "pro"):
			return usd("ChatGPT Pro", 200)
		case strings.Contains(p, "plus"):
			return usd("ChatGPT Plus", 20)
		case strings.Contains(p, "go"):
			return usd("ChatGPT Go", 8)
		case strings.Contains(p, "free"):
			return usd("ChatGPT Free", 0)
		}
	case "antigravity":
		switch {
		case strings.Contains(p, "ultra"):
			return Plan{Name: "Google AI Ultra", Price: 219.99, Currency: "EUR"}, true
		case strings.Contains(p, "pro"):
			return Plan{Name: "Google AI Pro", Price: 21.99, Currency: "EUR"}, true
		case strings.Contains(p, "plus"):
			return Plan{Name: "Google AI Plus", Price: 4.99, Currency: "EUR"}, true
		}
	}
	return Plan{}, false
}

// PlanCatalog lists common plans for the settings picker.
func PlanCatalog() []Plan {
	return []Plan{
		{Name: "Claude Pro", Price: 20, Currency: "USD"},
		{Name: "Claude Max 5x", Price: 100, Currency: "USD"},
		{Name: "Claude Ultra", Price: 200, Currency: "USD"},
		{Name: "Claude Team · Standard seat", Price: 25, Currency: "USD"},
		{Name: "Claude Team · Premium seat", Price: 125, Currency: "USD"},
		{Name: "Claude Enterprise", Price: 20, Currency: "USD"},
		{Name: "ChatGPT Go", Price: 8, Currency: "USD"},
		{Name: "ChatGPT Plus", Price: 20, Currency: "USD"},
		{Name: "ChatGPT Pro", Price: 200, Currency: "USD"},
		{Name: "ChatGPT Business", Price: 25, Currency: "USD"},
		{Name: "Google AI Plus", Price: 4.99, Currency: "EUR"},
		{Name: "Google AI Pro", Price: 21.99, Currency: "EUR"},
		{Name: "Google AI Ultra", Price: 219.99, Currency: "EUR"},
	}
}

// ---- Account timeline -------------------------------------------------------

// TimelineEntry records which account a target (claude, claude-desktop,
// codex, antigravity) used from At on. dial appends one on every switch so
// usage without an account in its logs can still be attributed.
type TimelineEntry struct {
	At     time.Time `json:"at"`
	Target string    `json:"target"`
	Key    string    `json:"key"`
}

var timelineMu sync.Mutex

func timelinePath() string { return filepath.Join(Dir(), "timeline.jsonl") }

// RecordSwitch appends to the account timeline. Errors are ignored: the
// timeline only improves attribution.
func RecordSwitch(target, key string, at time.Time) {
	if target == "" || key == "" {
		return
	}
	timelineMu.Lock()
	defer timelineMu.Unlock()
	ensureTimelineLocked()
	if last, ok := lastTimelineLocked(target); ok && last.Key == key {
		return
	}
	appendTimelineLocked(TimelineEntry{At: at.UTC(), Target: target, Key: key})
}

func appendTimelineLocked(e TimelineEntry) {
	if err := os.MkdirAll(Dir(), 0o700); err != nil {
		return
	}
	f, err := os.OpenFile(timelinePath(), os.O_CREATE|os.O_APPEND|os.O_WRONLY, 0o600)
	if err != nil {
		return
	}
	defer f.Close()
	b, _ := json.Marshal(e)
	_, _ = f.Write(append(b, '\n'))
}

func lastTimelineLocked(target string) (TimelineEntry, bool) {
	var last TimelineEntry
	found := false
	for _, e := range readTimeline() {
		if e.Target == target {
			last, found = e, true
		}
	}
	return last, found
}

func readTimeline() []TimelineEntry {
	f, err := os.Open(timelinePath())
	if err != nil {
		return nil
	}
	defer f.Close()
	var out []TimelineEntry
	sc := bufio.NewScanner(f)
	sc.Buffer(make([]byte, 64<<10), 1<<20)
	for sc.Scan() {
		var e TimelineEntry
		if json.Unmarshal(sc.Bytes(), &e) == nil && e.Key != "" {
			out = append(out, e)
		}
	}
	sort.SliceStable(out, func(i, j int) bool { return out[i].At.Before(out[j].At) })
	return out
}

// ensureTimelineLocked seeds the timeline from dial's state the first time:
// the recent switch events and the accounts active now.
func ensureTimelineLocked() {
	if _, err := os.Stat(timelinePath()); !errors.Is(err, fs.ErrNotExist) {
		return
	}
	st := state.Load()
	v := vault.Open()
	keyOf := func(provider, id string) string {
		if provider == "claude-desktop" {
			if looksUUID(id) {
				for _, p := range mustList(v, vault.Claude) {
					if p.AccountID == id {
						return p.Key()
					}
				}
				return "claude:" + id + "/"
			}
			provider = "claude"
		}
		prov, ok := vault.ParseProvider(provider)
		if !ok {
			return ""
		}
		if p, err := v.Get(prov, id); err == nil {
			return p.Key()
		}
		return ""
	}
	var seed []TimelineEntry
	for i := len(st.Events) - 1; i >= 0; i-- {
		e := st.Events[i]
		if e.Kind != "switch" || !e.OK || e.Profile == "" {
			continue
		}
		if k := keyOf(e.Provider, e.Profile); k != "" {
			seed = append(seed, TimelineEntry{At: e.At, Target: e.Provider, Key: k})
		}
	}
	for target, id := range st.Active {
		if k := keyOf(target, id); k != "" {
			at := st.Switched[target]
			if at.IsZero() {
				at = time.Now().UTC()
			}
			seed = append(seed, TimelineEntry{At: at, Target: target, Key: k})
		}
	}
	sort.SliceStable(seed, func(i, j int) bool { return seed[i].At.Before(seed[j].At) })
	if err := os.MkdirAll(Dir(), 0o700); err != nil {
		return
	}
	f, err := os.OpenFile(timelinePath(), os.O_CREATE|os.O_EXCL|os.O_WRONLY, 0o600)
	if err != nil {
		return
	}
	defer f.Close()
	for _, e := range seed {
		b, _ := json.Marshal(e)
		_, _ = f.Write(append(b, '\n'))
	}
}

// Timeline returns the account timeline, seeding it if needed.
func Timeline() []TimelineEntry {
	timelineMu.Lock()
	ensureTimelineLocked()
	timelineMu.Unlock()
	return readTimeline()
}

func mustList(v *vault.Vault, p vault.Provider) []vault.Profile {
	l, _ := v.List(p)
	return l
}

// ---- Exchange rate ----------------------------------------------------------

// FX is the euro reference rate published by the European Central Bank.
type FX struct {
	Date      string    `json:"date"`
	USDPerEUR float64   `json:"usd_per_eur"`
	Fetched   time.Time `json:"fetched_at"`
	Tried     time.Time `json:"tried_at,omitempty"`
}

func fxPath() string { return filepath.Join(Dir(), "fx.json") }

// LoadFX returns the cached ECB rate, refreshing it at most every 12 hours
// when allowed to use the network.
func LoadFX(network bool) (FX, bool) {
	var fx FX
	_ = fsutil.ReadJSON(fxPath(), &fx)
	// Offline, a failed download waits an hour before the next try instead
	// of holding up every dashboard load.
	if network && time.Since(fx.Fetched) > 12*time.Hour && time.Since(fx.Tried) > time.Hour {
		if fresh, err := fetchECB(); err == nil {
			fx = fresh
		} else {
			fx.Tried = time.Now().UTC()
		}
		_ = fsutil.WriteJSON(fxPath(), fx, 0o600)
	}
	return fx, fx.USDPerEUR > 0
}

func fetchECB() (FX, error) {
	client := &http.Client{Timeout: 6 * time.Second}
	resp, err := client.Get("https://www.ecb.europa.eu/stats/eurofxref/eurofxref-daily.xml")
	if err != nil {
		return FX{}, err
	}
	defer resp.Body.Close()
	if resp.StatusCode != 200 {
		return FX{}, errors.New(resp.Status)
	}
	var doc struct {
		Cube struct {
			Cube struct {
				Time  string `xml:"time,attr"`
				Rates []struct {
					Currency string  `xml:"currency,attr"`
					Rate     float64 `xml:"rate,attr"`
				} `xml:"Cube"`
			} `xml:"Cube"`
		} `xml:"Cube"`
	}
	if err := xml.NewDecoder(resp.Body).Decode(&doc); err != nil {
		return FX{}, err
	}
	for _, r := range doc.Cube.Cube.Rates {
		if r.Currency == "USD" && r.Rate > 0 {
			return FX{Date: doc.Cube.Cube.Time, USDPerEUR: r.Rate, Fetched: time.Now().UTC()}, nil
		}
	}
	return FX{}, errors.New("no USD rate in ECB feed")
}
