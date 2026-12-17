package tokens

import (
	"context"
	"encoding/csv"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/url"
	"os"
	"path/filepath"
	"regexp"
	"sort"
	"strconv"
	"strings"
	"time"

	"github.com/medpar/dial/internal/fsutil"
	"github.com/medpar/dial/internal/httpx"
	"github.com/medpar/dial/internal/keychain"
)

// Official data comes from the providers themselves rather than local logs:
//
//   - Anthropic Admin API (Console organizations): usage_report/messages and
//     cost_report, daily, with an Admin key (sk-ant-admin...);
//   - OpenAI Administration API: organization/usage/completions and
//     organization/costs, daily, with an Admin key;
//   - the spend report CSV a Claude Team or Enterprise owner downloads from
//     claude.ai (Analytics), imported as-is.
//
// Keys live in the macOS Keychain. Subscription logins (Claude Pro/Max/Team,
// ChatGPT) have no history API: that usage only exists in the local logs.

// Official is the official data shown in the dashboard.
type Official struct {
	Anthropic *OfficialSource `json:"anthropic,omitempty"`
	OpenAI    *OfficialSource `json:"openai,omitempty"`
	Imports   []CSVImport     `json:"imports,omitempty"`
}

// OfficialSource is one provider's API history.
type OfficialSource struct {
	Provider  string          `json:"provider"`
	Connected bool            `json:"connected"`
	Synced    time.Time       `json:"synced_at,omitempty"`
	Error     string          `json:"error,omitempty"`
	Org       string          `json:"org,omitempty"`
	FirstDay  string          `json:"first_day,omitempty"`
	LastDay   string          `json:"last_day,omitempty"`
	CostUSD   float64         `json:"cost_usd"`
	Usage     []OfficialUsage `json:"usage,omitempty"`
	Costs     []OfficialCost  `json:"costs,omitempty"`
}

// OfficialUsage is one day × model bucket.
type OfficialUsage struct {
	Day      string `json:"day"`
	Model    string `json:"model"`
	Input    int64  `json:"input"`
	CacheW5  int64  `json:"cache_write_5m,omitempty"`
	CacheW1  int64  `json:"cache_write_1h,omitempty"`
	CacheR   int64  `json:"cache_read"`
	Output   int64  `json:"output"`
	Requests int64  `json:"requests,omitempty"`
	Web      int64  `json:"web_searches,omitempty"`
}

// OfficialCost is one day's billed amount for one line item.
type OfficialCost struct {
	Day  string  `json:"day"`
	USD  float64 `json:"usd"`
	Item string  `json:"item,omitempty"`
}

// CSVImport is one imported Claude spend report.
type CSVImport struct {
	ID       string      `json:"id"`
	File     string      `json:"file"`
	Imported time.Time   `json:"imported_at"`
	From     string      `json:"from,omitempty"`
	To       string      `json:"to,omitempty"`
	Rows     []CSVRow    `json:"rows"`
	Totals   CSVRow      `json:"totals"`
	Columns  []string    `json:"columns,omitempty"`
	Warnings []string    `json:"warnings,omitempty"`
	Extra    interface{} `json:"-"`
}

// CSVRow is one user × product × model line of a spend report.
type CSVRow struct {
	Day      string  `json:"day,omitempty"`
	User     string  `json:"user,omitempty"`
	Product  string  `json:"product,omitempty"`
	Model    string  `json:"model,omitempty"`
	Requests int64   `json:"requests"`
	Input    int64   `json:"input"`
	Output   int64   `json:"output"`
	CacheR   int64   `json:"cache_read,omitempty"`
	CacheW   int64   `json:"cache_write,omitempty"`
	NetUSD   float64 `json:"net_usd"`
	GrossUSD float64 `json:"gross_usd"`
}

const (
	ProviderAnthropic = "anthropic"
	ProviderOpenAI    = "openai"
)

func officialDir() string { return filepath.Join(Dir(), "official") }

func keyService(provider string) string { return "dial-tokens-" + provider + "-admin" }

// SetAdminKey stores an admin key (Keychain on macOS, a 0600 file elsewhere).
func SetAdminKey(provider, key string) error {
	key = strings.TrimSpace(key)
	if key == "" {
		return errors.New("empty key")
	}
	if keychain.Available() {
		return keychain.Set(keyService(provider), "dial", []byte(key))
	}
	return fsutil.WriteFileAtomic(filepath.Join(officialDir(), provider+".key"), []byte(key), 0o600)
}

// AdminKey returns the stored admin key, if any.
func AdminKey(provider string) (string, bool) {
	if keychain.Available() {
		if b, err := keychain.Get(keyService(provider), "dial"); err == nil && len(b) > 0 {
			return strings.TrimSpace(string(b)), true
		}
		return "", false
	}
	b, err := os.ReadFile(filepath.Join(officialDir(), provider+".key"))
	if err != nil || len(b) == 0 {
		return "", false
	}
	return strings.TrimSpace(string(b)), true
}

// RemoveAdminKey deletes the key and the downloaded history.
func RemoveAdminKey(provider string) error {
	if keychain.Available() {
		if err := keychain.Delete(keyService(provider), "dial"); err != nil {
			return err
		}
	}
	_ = os.Remove(filepath.Join(officialDir(), provider+".key"))
	_ = os.Remove(filepath.Join(officialDir(), provider+".json"))
	return nil
}

func loadSource(provider string) *OfficialSource {
	var s OfficialSource
	if err := fsutil.ReadJSON(filepath.Join(officialDir(), provider+".json"), &s); err != nil {
		return nil
	}
	return &s
}

func saveSource(s *OfficialSource) error {
	return fsutil.WriteJSON(filepath.Join(officialDir(), s.Provider+".json"), s, 0o600)
}

// LoadOfficial gathers the stored official data (no network).
func LoadOfficial() *Official {
	o := &Official{}
	for _, p := range []string{ProviderAnthropic, ProviderOpenAI} {
		s := loadSource(p)
		_, hasKey := AdminKey(p)
		if s == nil && hasKey {
			s = &OfficialSource{Provider: p}
		}
		if s != nil {
			s.Connected = hasKey
			if p == ProviderAnthropic {
				o.Anthropic = s
			} else {
				o.OpenAI = s
			}
		}
	}
	o.Imports = loadImports()
	if o.Anthropic == nil && o.OpenAI == nil && len(o.Imports) == 0 {
		return nil
	}
	return o
}

// addToFacts feeds official API usage into the dashboard as its own app.
func (o *Official) addToFacts(add func(r Rec, plat, app, acct string)) {
	if o == nil {
		return
	}
	for _, s := range []*OfficialSource{o.Anthropic, o.OpenAI} {
		if s == nil {
			continue
		}
		plat, app := PlatClaude, "anthropic-api"
		if s.Provider == ProviderOpenAI {
			plat, app = PlatCodex, "openai-api"
		}
		acct := "org:" + nameOr(s.Org, map[string]string{ProviderAnthropic: "Anthropic API", ProviderOpenAI: "OpenAI API"}[s.Provider])
		for _, u := range s.Usage {
			t, err := time.ParseInLocation("2006-01-02", u.Day, time.Local)
			if err != nil {
				continue
			}
			r := Rec{TS: t.Add(12 * time.Hour).Unix(), Model: u.Model, In: u.Input, CW5: u.CacheW5, CW1: u.CacheW1,
				CR: u.CacheR, Out: u.Output, Web: int32(u.Web), Flags: FlagAPI, N: int32(max(u.Requests, 1))}
			if r.Total() == 0 {
				continue
			}
			add(r, plat, app, acct)
		}
	}
}

// SyncOfficial downloads new history for every connected provider.
// SyncOfficial downloads the usage reports of the connected providers. A
// provider that synced without error less than minAge ago is skipped, so
// frequent background syncs don't call the APIs every time.
func SyncOfficial(ctx context.Context, progress func(string), minAge time.Duration) []error {
	var errs []error
	for _, p := range []string{ProviderAnthropic, ProviderOpenAI} {
		key, ok := AdminKey(p)
		if !ok {
			continue
		}
		if minAge > 0 {
			if s := loadSource(p); s != nil && s.Error == "" && time.Since(s.Synced) < minAge {
				continue
			}
		}
		if progress != nil {
			progress("Downloading " + map[string]string{ProviderAnthropic: "Anthropic", ProviderOpenAI: "OpenAI"}[p] + " usage history")
		}
		if err := syncProvider(ctx, p, key); err != nil {
			errs = append(errs, fmt.Errorf("%s: %w", p, err))
		}
	}
	return errs
}

func syncProvider(ctx context.Context, provider, key string) error {
	s := loadSource(provider)
	if s == nil {
		s = &OfficialSource{Provider: provider}
	}
	now := time.Now().UTC()
	var err error
	switch provider {
	case ProviderAnthropic:
		err = syncAnthropic(ctx, s, key, now)
	case ProviderOpenAI:
		err = syncOpenAI(ctx, s, key, now)
	}
	s.Synced = now
	s.Error = ""
	if err != nil {
		s.Error = err.Error()
	}
	s.finish()
	if serr := saveSource(s); serr != nil && err == nil {
		err = serr
	}
	return err
}

func (s *OfficialSource) finish() {
	sort.Slice(s.Usage, func(i, j int) bool {
		if s.Usage[i].Day != s.Usage[j].Day {
			return s.Usage[i].Day < s.Usage[j].Day
		}
		return s.Usage[i].Model < s.Usage[j].Model
	})
	sort.Slice(s.Costs, func(i, j int) bool {
		if s.Costs[i].Day != s.Costs[j].Day {
			return s.Costs[i].Day < s.Costs[j].Day
		}
		return s.Costs[i].Item < s.Costs[j].Item
	})
	s.CostUSD, s.FirstDay, s.LastDay = 0, "", ""
	for _, c := range s.Costs {
		s.CostUSD += c.USD
	}
	for _, u := range s.Usage {
		if s.FirstDay == "" || u.Day < s.FirstDay {
			s.FirstDay = u.Day
		}
		if u.Day > s.LastDay {
			s.LastDay = u.Day
		}
	}
}

// replaceDays drops stored rows from day `from` on before new rows are added.
func (s *OfficialSource) replaceFrom(from string) {
	u := s.Usage[:0]
	for _, r := range s.Usage {
		if r.Day < from {
			u = append(u, r)
		}
	}
	s.Usage = u
	c := s.Costs[:0]
	for _, r := range s.Costs {
		if r.Day < from {
			c = append(c, r)
		}
	}
	s.Costs = c
}

// window yields [start, end) day windows of n days, newest first, from `until` back to `since`.
func syncStart(s *OfficialSource, now time.Time) (time.Time, bool) {
	if s.LastDay != "" {
		if t, err := time.Parse("2006-01-02", s.LastDay); err == nil {
			return t.AddDate(0, 0, -3), true
		}
	}
	// First sync: walk back to the start of the API era.
	return time.Date(2023, 1, 1, 0, 0, 0, 0, time.UTC), false
}

type anthropicUsagePage struct {
	Data []struct {
		StartingAt string `json:"starting_at"`
		Results    []struct {
			Uncached      int64 `json:"uncached_input_tokens"`
			CacheCreation struct {
				H1 int64 `json:"ephemeral_1h_input_tokens"`
				M5 int64 `json:"ephemeral_5m_input_tokens"`
			} `json:"cache_creation"`
			CacheRead     int64  `json:"cache_read_input_tokens"`
			Output        int64  `json:"output_tokens"`
			Model         string `json:"model"`
			ServerToolUse struct {
				WebSearch int64 `json:"web_search_requests"`
			} `json:"server_tool_use"`
		} `json:"results"`
	} `json:"data"`
	HasMore  bool   `json:"has_more"`
	NextPage string `json:"next_page"`
}

type anthropicCostPage struct {
	Data []struct {
		StartingAt string `json:"starting_at"`
		Results    []struct {
			Amount      string `json:"amount"`
			Currency    string `json:"currency"`
			Description string `json:"description"`
			Model       string `json:"model"`
		} `json:"results"`
	} `json:"data"`
	HasMore  bool   `json:"has_more"`
	NextPage string `json:"next_page"`
}

// VerifyAdminKey checks a key against the provider before it is stored, so a
// wrong key never shows up as a connection.
func VerifyAdminKey(ctx context.Context, provider, key string) error {
	var err error
	switch provider {
	case ProviderAnthropic:
		headers := map[string]string{"x-api-key": key, "anthropic-version": "2023-06-01", "User-Agent": "dial"}
		var org struct {
			Name string `json:"name"`
		}
		err = httpx.Do(ctx, "GET", "https://api.anthropic.com/v1/organizations/me", headers, nil, &org)
	case ProviderOpenAI:
		headers := map[string]string{"Authorization": "Bearer " + key, "User-Agent": "dial"}
		q := url.Values{}
		q.Set("start_time", strconv.FormatInt(time.Now().Add(-24*time.Hour).Unix(), 10))
		q.Set("limit", "1")
		var resp json.RawMessage
		err = httpx.Do(ctx, "GET", "https://api.openai.com/v1/organization/costs?"+q.Encode(), headers, nil, &resp)
	default:
		return fmt.Errorf("unknown provider %q", provider)
	}
	if err == nil {
		return nil
	}
	var se *httpx.StatusError
	if errors.As(err, &se) && (se.Status == 401 || se.Status == 403) {
		if provider == ProviderAnthropic {
			return fmt.Errorf("Anthropic rejected the key; usage reports need an Admin key (sk-ant-admin…) from Console → Settings → Admin keys")
		}
		return fmt.Errorf("OpenAI rejected the key; usage reports need an Admin key from platform.openai.com → Organization → Admin keys")
	}
	return fmt.Errorf("couldn't check the key: %w", err)
}

func syncAnthropic(ctx context.Context, s *OfficialSource, key string, now time.Time) error {
	headers := map[string]string{"x-api-key": key, "anthropic-version": "2023-06-01", "User-Agent": "dial"}
	var org struct {
		Name string `json:"name"`
	}
	if err := httpx.Do(ctx, "GET", "https://api.anthropic.com/v1/organizations/me", headers, nil, &org); err == nil && org.Name != "" {
		s.Org = org.Name
	} else if err != nil {
		var se *httpx.StatusError
		if errors.As(err, &se) && (se.Status == 401 || se.Status == 403) {
			return fmt.Errorf("the Admin API rejected the key (%v); it needs an Admin key (sk-ant-admin…) from a Console organization", err)
		}
	}
	start, incremental := syncStart(s, now)
	end := time.Date(now.Year(), now.Month(), now.Day(), 0, 0, 0, 0, time.UTC).AddDate(0, 0, 1)
	if incremental {
		s.replaceFrom(start.Format("2006-01-02"))
	} else {
		s.Usage, s.Costs = nil, nil
	}
	// 31-day windows, newest first; on a first sync stop after a year of silence.
	empty := 0
	for wEnd := end; wEnd.After(start); wEnd = wEnd.AddDate(0, 0, -31) {
		wStart := wEnd.AddDate(0, 0, -31)
		if wStart.Before(start) {
			wStart = start
		}
		n, err := anthropicWindow(ctx, s, headers, wStart, wEnd)
		if err != nil {
			return err
		}
		if n == 0 {
			empty++
			if !incremental && empty >= 12 && len(s.Usage) > 0 {
				break
			}
			if !incremental && empty >= 24 {
				break
			}
		} else {
			empty = 0
		}
	}
	return nil
}

func anthropicWindow(ctx context.Context, s *OfficialSource, headers map[string]string, from, to time.Time) (int, error) {
	n := 0
	page := ""
	for {
		q := url.Values{}
		q.Set("starting_at", from.Format(time.RFC3339))
		q.Set("ending_at", to.Format(time.RFC3339))
		q.Set("bucket_width", "1d")
		q.Add("group_by[]", "model")
		q.Set("limit", "31")
		if page != "" {
			q.Set("page", page)
		}
		var resp anthropicUsagePage
		if err := httpx.Do(ctx, "GET", "https://api.anthropic.com/v1/organizations/usage_report/messages?"+q.Encode(), headers, nil, &resp); err != nil {
			return n, err
		}
		for _, b := range resp.Data {
			day := dayOf(b.StartingAt)
			for _, r := range b.Results {
				u := OfficialUsage{Day: day, Model: r.Model, Input: r.Uncached, CacheW5: r.CacheCreation.M5, CacheW1: r.CacheCreation.H1,
					CacheR: r.CacheRead, Output: r.Output, Web: r.ServerToolUse.WebSearch}
				if u.Input+u.CacheW5+u.CacheW1+u.CacheR+u.Output > 0 {
					s.Usage = append(s.Usage, u)
					n++
				}
			}
		}
		if !resp.HasMore || resp.NextPage == "" {
			break
		}
		page = resp.NextPage
	}
	page = ""
	for {
		q := url.Values{}
		q.Set("starting_at", from.Format(time.RFC3339))
		q.Set("ending_at", to.Format(time.RFC3339))
		q.Add("group_by[]", "description")
		q.Set("limit", "31")
		if page != "" {
			q.Set("page", page)
		}
		var resp anthropicCostPage
		if err := httpx.Do(ctx, "GET", "https://api.anthropic.com/v1/organizations/cost_report?"+q.Encode(), headers, nil, &resp); err != nil {
			return n, err
		}
		for _, b := range resp.Data {
			day := dayOf(b.StartingAt)
			for _, r := range b.Results {
				cents, _ := strconv.ParseFloat(r.Amount, 64)
				if cents != 0 {
					s.Costs = append(s.Costs, OfficialCost{Day: day, USD: cents / 100, Item: nameOr(r.Description, r.Model)})
					n++
				}
			}
		}
		if !resp.HasMore || resp.NextPage == "" {
			break
		}
		page = resp.NextPage
	}
	return n, nil
}

type openaiUsagePage struct {
	Data []struct {
		StartTime int64 `json:"start_time"`
		Results   []struct {
			Input    int64  `json:"input_tokens"`
			Cached   int64  `json:"input_cached_tokens"`
			Output   int64  `json:"output_tokens"`
			Requests int64  `json:"num_model_requests"`
			Model    string `json:"model"`
		} `json:"results"`
	} `json:"data"`
	HasMore  bool   `json:"has_more"`
	NextPage string `json:"next_page"`
}

type openaiCostPage struct {
	Data []struct {
		StartTime int64 `json:"start_time"`
		Results   []struct {
			Amount struct {
				Value    float64 `json:"value"`
				Currency string  `json:"currency"`
			} `json:"amount"`
			LineItem string `json:"line_item"`
		} `json:"results"`
	} `json:"data"`
	HasMore  bool   `json:"has_more"`
	NextPage string `json:"next_page"`
}

func syncOpenAI(ctx context.Context, s *OfficialSource, key string, now time.Time) error {
	headers := map[string]string{"Authorization": "Bearer " + key, "User-Agent": "dial"}
	start, incremental := syncStart(s, now)
	end := time.Date(now.Year(), now.Month(), now.Day(), 0, 0, 0, 0, time.UTC).AddDate(0, 0, 1)
	if incremental {
		s.replaceFrom(start.Format("2006-01-02"))
	} else {
		s.Usage, s.Costs = nil, nil
	}
	empty := 0
	for wEnd := end; wEnd.After(start); wEnd = wEnd.AddDate(0, 0, -31) {
		wStart := wEnd.AddDate(0, 0, -31)
		if wStart.Before(start) {
			wStart = start
		}
		n, err := openaiWindow(ctx, s, headers, wStart, wEnd)
		if err != nil {
			var se *httpx.StatusError
			if errors.As(err, &se) && (se.Status == 401 || se.Status == 403) {
				return fmt.Errorf("the Administration API rejected the key (%v); it needs an Admin key from platform.openai.com", err)
			}
			return err
		}
		if n == 0 {
			empty++
			if !incremental && (empty >= 12 && len(s.Usage) > 0 || empty >= 24) {
				break
			}
		} else {
			empty = 0
		}
	}
	return nil
}

func openaiWindow(ctx context.Context, s *OfficialSource, headers map[string]string, from, to time.Time) (int, error) {
	n := 0
	page := ""
	for {
		q := url.Values{}
		q.Set("start_time", strconv.FormatInt(from.Unix(), 10))
		q.Set("end_time", strconv.FormatInt(to.Unix(), 10))
		q.Set("bucket_width", "1d")
		q.Add("group_by", "model")
		q.Set("limit", "31")
		if page != "" {
			q.Set("page", page)
		}
		var resp openaiUsagePage
		if err := httpx.Do(ctx, "GET", "https://api.openai.com/v1/organization/usage/completions?"+q.Encode(), headers, nil, &resp); err != nil {
			return n, err
		}
		for _, b := range resp.Data {
			day := time.Unix(b.StartTime, 0).UTC().Format("2006-01-02")
			for _, r := range b.Results {
				u := OfficialUsage{Day: day, Model: r.Model, Input: max(r.Input-r.Cached, 0), CacheR: r.Cached, Output: r.Output, Requests: r.Requests}
				if u.Input+u.CacheR+u.Output > 0 {
					s.Usage = append(s.Usage, u)
					n++
				}
			}
		}
		if !resp.HasMore || resp.NextPage == "" {
			break
		}
		page = resp.NextPage
	}
	page = ""
	for {
		q := url.Values{}
		q.Set("start_time", strconv.FormatInt(from.Unix(), 10))
		q.Set("end_time", strconv.FormatInt(to.Unix(), 10))
		q.Set("bucket_width", "1d")
		q.Add("group_by", "line_item")
		q.Set("limit", "31")
		if page != "" {
			q.Set("page", page)
		}
		var resp openaiCostPage
		if err := httpx.Do(ctx, "GET", "https://api.openai.com/v1/organization/costs?"+q.Encode(), headers, nil, &resp); err != nil {
			return n, err
		}
		for _, b := range resp.Data {
			day := time.Unix(b.StartTime, 0).UTC().Format("2006-01-02")
			for _, r := range b.Results {
				if r.Amount.Value != 0 {
					s.Costs = append(s.Costs, OfficialCost{Day: day, USD: r.Amount.Value, Item: r.LineItem})
					n++
				}
			}
		}
		if !resp.HasMore || resp.NextPage == "" {
			break
		}
		page = resp.NextPage
	}
	return n, nil
}

func dayOf(rfc string) string {
	if t, err := time.Parse(time.RFC3339, rfc); err == nil {
		return t.UTC().Format("2006-01-02")
	}
	if len(rfc) >= 10 {
		return rfc[:10]
	}
	return rfc
}

// ---- Claude spend report CSV ------------------------------------------------

func importsPath() string { return filepath.Join(officialDir(), "imports.json") }

func loadImports() []CSVImport {
	var l []CSVImport
	_ = fsutil.ReadJSON(importsPath(), &l)
	return l
}

// RemoveImport deletes one imported report.
func RemoveImport(id string) error {
	l := loadImports()
	out := l[:0]
	found := false
	for _, im := range l {
		if im.ID == id {
			found = true
			continue
		}
		out = append(out, im)
	}
	if !found {
		return fmt.Errorf("no import %q", id)
	}
	return fsutil.WriteJSON(importsPath(), out, 0o600)
}

// ImportCSV parses a spend report exported from claude.ai and stores it.
// from/to (YYYY-MM-DD) name the period when the file has no date column.
func ImportCSV(path, from, to string) (CSVImport, error) {
	f, err := os.Open(path)
	if err != nil {
		return CSVImport{}, err
	}
	defer f.Close()
	im, err := parseSpendCSV(f)
	if err != nil {
		return im, err
	}
	im.ID = randomID()[:8]
	im.File = filepath.Base(path)
	im.Imported = time.Now().UTC()
	if im.From == "" {
		im.From = from
	}
	if im.To == "" {
		im.To = to
	}
	if im.From == "" && im.To == "" {
		if m := dateInName.FindAllString(im.File, -1); len(m) >= 2 {
			im.From, im.To = normDate(m[0]), normDate(m[len(m)-1])
		}
	}
	l := append(loadImports(), im)
	return im, fsutil.WriteJSON(importsPath(), l, 0o600)
}

func parseSpendCSV(r io.Reader) (CSVImport, error) {
	cr := csv.NewReader(r)
	cr.FieldsPerRecord = -1
	cr.LazyQuotes = true
	rows, err := cr.ReadAll()
	if err != nil {
		return CSVImport{}, err
	}
	if len(rows) < 2 {
		return CSVImport{}, errors.New("the file has no data rows")
	}
	head := rows[0]
	col := func(match func(h string) bool) int {
		for i, h := range head {
			if match(normHeader(h)) {
				return i
			}
		}
		return -1
	}
	has := func(words ...string) func(string) bool {
		return func(h string) bool {
			for _, w := range words {
				if !strings.Contains(h, w) {
					return false
				}
			}
			return true
		}
	}
	any := func(fs ...func(string) bool) func(string) bool {
		return func(h string) bool {
			for _, f := range fs {
				if f(h) {
					return true
				}
			}
			return false
		}
	}
	cDay := col(any(has("date"), has("day"), has("period"), has("month")))
	cUser := col(any(has("email"), has("user"), has("member"), has("name")))
	cProduct := col(any(has("product"), has("surface"), has("source")))
	cModel := col(has("model"))
	cReq := col(any(has("request"), has("messages")))
	cIn := col(any(has("prompt"), has("input")))
	cOut := col(any(has("completion"), has("output")))
	cCR := col(has("cache", "read"))
	cCW := col(any(has("cache", "write"), has("cache", "creation")))
	cNet := col(has("net"))
	cGross := col(has("gross"))
	if cGross < 0 {
		cGross = col(func(h string) bool {
			return !strings.Contains(h, "net") && (strings.Contains(h, "cost") || strings.Contains(h, "spend") || strings.Contains(h, "amount"))
		})
	}
	if cIn < 0 && cOut < 0 && cNet < 0 && cGross < 0 {
		return CSVImport{}, errors.New("no token or spend columns found (expected e.g. prompt_tokens, completion_tokens, net_spend_usd)")
	}
	im := CSVImport{Columns: head}
	get := func(row []string, i int) string {
		if i < 0 || i >= len(row) {
			return ""
		}
		return strings.TrimSpace(row[i])
	}
	for _, row := range rows[1:] {
		if len(row) == 0 || (len(row) == 1 && strings.TrimSpace(row[0]) == "") {
			continue
		}
		cr := CSVRow{
			Day:      normDate(get(row, cDay)),
			User:     get(row, cUser),
			Product:  get(row, cProduct),
			Model:    get(row, cModel),
			Requests: parseInt(get(row, cReq)),
			Input:    parseInt(get(row, cIn)),
			Output:   parseInt(get(row, cOut)),
			CacheR:   parseInt(get(row, cCR)),
			CacheW:   parseInt(get(row, cCW)),
			NetUSD:   parseMoney(get(row, cNet)),
			GrossUSD: parseMoney(get(row, cGross)),
		}
		if strings.EqualFold(cr.User, "total") || strings.EqualFold(cr.Model, "total") {
			continue
		}
		im.Rows = append(im.Rows, cr)
		t := &im.Totals
		t.Requests += cr.Requests
		t.Input += cr.Input
		t.Output += cr.Output
		t.CacheR += cr.CacheR
		t.CacheW += cr.CacheW
		t.NetUSD += cr.NetUSD
		t.GrossUSD += cr.GrossUSD
		if cr.Day != "" {
			if im.From == "" || cr.Day < im.From {
				im.From = cr.Day
			}
			if cr.Day > im.To {
				im.To = cr.Day
			}
		}
	}
	if len(im.Rows) == 0 {
		return im, errors.New("the file has no usable rows")
	}
	return im, nil
}

func normHeader(h string) string {
	h = strings.ToLower(strings.TrimSpace(strings.TrimPrefix(h, "\ufeff")))
	return strings.NewReplacer("_", " ", "-", " ", "(", " ", ")", " ").Replace(h)
}

func parseInt(s string) int64 {
	s = strings.NewReplacer(",", "", " ", "", "_", "").Replace(s)
	if s == "" {
		return 0
	}
	if f, err := strconv.ParseFloat(s, 64); err == nil {
		return int64(f)
	}
	return 0
}

func parseMoney(s string) float64 {
	s = strings.NewReplacer("$", "", "€", "", ",", "", " ", "", "USD", "", "usd", "").Replace(s)
	f, _ := strconv.ParseFloat(s, 64)
	return f
}

func normDate(s string) string {
	s = strings.TrimSpace(s)
	for _, layout := range []string{"2006-01-02", "2006/01/02", "01/02/2006", "2006-01-02T15:04:05Z07:00", "2006-01-02 15:04:05", "2006-01", "20060102"} {
		if t, err := time.Parse(layout, s); err == nil {
			return t.Format("2006-01-02")
		}
	}
	if len(s) >= 10 {
		if t, err := time.Parse("2006-01-02", s[:10]); err == nil {
			return t.Format("2006-01-02")
		}
	}
	return ""
}

var dateInName = regexp.MustCompile(`\d{4}-\d{2}-\d{2}`)
