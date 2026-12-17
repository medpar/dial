package tokens

import (
	"encoding/json"
	"os"
	"path/filepath"
	"regexp"
	"sort"
	"strings"
	"sync"
	"time"
	"unicode"
)

// Price is a model's public API list price in USD per million tokens. It is
// what the same usage would have cost on the provider's pay-as-you-go API,
// which is how dial values usage covered by a subscription.
type Price struct {
	ID     string  `json:"id"`
	Name   string  `json:"name"`
	Vendor string  `json:"vendor"`
	In     float64 `json:"input"`
	Out    float64 `json:"output"`
	CW5    float64 `json:"cache_write_5m"`
	CW1    float64 `json:"cache_write_1h"`
	CR     float64 `json:"cache_read"`
	// Above LongAt prompt tokens (input + cache), the Long* rates apply.
	LongAt  int64   `json:"long_context_above,omitempty"`
	LongIn  float64 `json:"long_input,omitempty"`
	LongOut float64 `json:"long_output,omitempty"`
	LongCW5 float64 `json:"long_cache_write_5m,omitempty"`
	LongCW1 float64 `json:"long_cache_write_1h,omitempty"`
	LongCR  float64 `json:"long_cache_read,omitempty"`
	// Fast is the fast-mode / priority-tier multiplier (default 2).
	Fast float64 `json:"fast_multiplier,omitempty"`
	// WebPer1K is the server-side web search fee per 1,000 searches.
	WebPer1K float64 `json:"web_search_per_1k,omitempty"`
	// Credits is Codex's plan-credit rate per million tokens: input, cached, output.
	Credits []float64 `json:"codex_credits,omitempty"`
	// Legacy marks prices taken from an earlier edition of the official list.
	Legacy bool `json:"legacy,omitempty"`
	// Custom marks a price the user set in ~/.dial/tokens/pricing.json.
	Custom bool `json:"custom,omitempty"`
	// Next replaces this price for calls made on or after NextFrom (unix).
	Next     *Price `json:"next,omitempty"`
	NextFrom int64  `json:"next_from,omitempty"`
}

func claude(id, name string, in, out, cw5, cw1, cr float64) Price {
	return Price{ID: id, Name: name, Vendor: "anthropic", In: in, Out: out, CW5: cw5, CW1: cw1, CR: cr, WebPer1K: 10}
}

func openai(id, name string, in, cached, out float64) Price {
	return Price{ID: id, Name: name, Vendor: "openai", In: in, Out: out, CW5: in, CW1: in, CR: cached}
}

func gemini(id, name string, in, out, cached float64) Price {
	return Price{ID: id, Name: name, Vendor: "google", In: in, Out: out, CW5: in, CW1: in, CR: cached}
}

func geminiCache(in, out float64) Price {
	return Price{Vendor: "google", In: in, Out: out, CW5: in * 1.25, CW1: in * 1.25, CR: in * 0.05}
}

func withLong(p Price, at int64, in, out, cw5, cw1, cr float64) Price {
	p.LongAt, p.LongIn, p.LongOut, p.LongCW5, p.LongCW1, p.LongCR = at, in, out, cw5, cw1, cr
	return p
}

func withFast(p Price, m float64) Price { p.Fast = m; return p }

// from sets the price that applies from day (YYYY-MM-DD, UTC) on.
func from(p Price, day string, next Price) Price {
	t, err := time.Parse("2006-01-02", day)
	if err != nil {
		return p
	}
	next.ID, next.Name, next.Vendor = p.ID, p.Name, p.Vendor
	p.Next, p.NextFrom = &next, t.Unix()
	return p
}
func withCredits(p Price, c ...float64) Price { p.Credits = c; return p }
func legacy(p Price) Price                    { p.Legacy = true; return p }

// builtinPrices is the embedded list price table (Anthropic, OpenAI and Google
// developer pricing pages, December 2026).
var builtinPrices = func() map[string]Price {
	list := []Price{
		// Anthropic
		withFast(claude("claude-fable-5-2", "Claude Fable 5.2", 8, 40, 10, 16, 0.20), 2),
		withFast(claude("claude-mythos-5-2", "Claude Mythos 5.2", 8, 40, 10, 16, 0.20), 2),
		claude("claude-fable-5-1", "Claude Fable 5.1", 10, 50, 12.5, 20, 0.25),
		claude("claude-mythos-5-1", "Claude Mythos 5.1", 10, 50, 12.5, 20, 0.25),
		claude("claude-fable-5", "Claude Fable 5", 10, 50, 12.5, 20, 1),
		claude("claude-mythos-5", "Claude Mythos 5", 10, 50, 12.5, 20, 1),
		withFast(claude("claude-opus-5-5", "Claude Opus 5.5", 4, 20, 5, 8, 0.20), 2),
		withFast(claude("claude-opus-5", "Claude Opus 5", 5, 25, 6.25, 10, 0.50), 2),
		claude("claude-opus-4-8", "Claude Opus 4.8", 5, 25, 6.25, 10, 0.50),
		claude("claude-opus-4-7", "Claude Opus 4.7", 5, 25, 6.25, 10, 0.50),
		withFast(claude("claude-opus-4-6", "Claude Opus 4.6", 5, 25, 6.25, 10, 0.50), 6),
		claude("claude-opus-4-5", "Claude Opus 4.5", 5, 25, 6.25, 10, 0.50),
		claude("claude-opus-4-1", "Claude Opus 4.1", 15, 75, 18.75, 30, 1.50),
		claude("claude-opus-4", "Claude Opus 4", 15, 75, 18.75, 30, 1.50),
		legacy(claude("claude-3-opus", "Claude 3 Opus", 15, 75, 18.75, 30, 1.50)),
		claude("claude-sonnet-5-5", "Claude Sonnet 5.5", 2, 10, 2.5, 4, 0.10),
		claude("claude-sonnet-5", "Claude Sonnet 5", 2, 10, 2.5, 4, 0.20),
		claude("claude-sonnet-4-6", "Claude Sonnet 4.6", 3, 15, 3.75, 6, 0.30),
		withLong(claude("claude-sonnet-4-5", "Claude Sonnet 4.5", 3, 15, 3.75, 6, 0.30), 200_000, 6, 22.5, 7.5, 12, 0.60),
		withLong(claude("claude-sonnet-4", "Claude Sonnet 4", 3, 15, 3.75, 6, 0.30), 200_000, 6, 22.5, 7.5, 12, 0.60),
		legacy(claude("claude-3-7-sonnet", "Claude Sonnet 3.7", 3, 15, 3.75, 6, 0.30)),
		legacy(claude("claude-3-5-sonnet", "Claude Sonnet 3.5", 3, 15, 3.75, 6, 0.30)),
		withLong(claude("claude-haiku-5-5", "Claude Haiku 5.5", 0.10, 0.50, 0.125, 0.20, 0.01), 100_000, 0.50, 2.50, 0.625, 1, 0.05),
		claude("claude-haiku-4-5", "Claude Haiku 4.5", 1, 5, 1.25, 2, 0.10),
		legacy(claude("claude-3-5-haiku", "Claude Haiku 3.5", 0.80, 4, 1, 1.6, 0.08)),
		legacy(claude("claude-3-haiku", "Claude Haiku 3", 0.25, 1.25, 0.30, 0.50, 0.03)),

		// OpenAI
		withCredits(openai("gpt-6.3-astra", "GPT-6.3 Astra", 8, 0.40, 40), 200, 10, 1000),
		withCredits(openai("gpt-6.2-astra", "GPT-6.2 Astra", 8, 0.40, 40), 200, 10, 1000),
		withCredits(openai("gpt-6.2-sol", "GPT-6.2 Sol", 2, 0.10, 10), 50, 2.5, 250),
		withCredits(openai("gpt-6.1-sol", "GPT-6.1 Sol", 2, 0.10, 10), 50, 2.5, 250),
		withCredits(openai("gpt-6.1-terra", "GPT-6.1 Terra", 1, 0.05, 5), 25, 1.25, 125),
		openai("gpt-6-astra", "GPT-6 Astra", 10, 1, 50),
		openai("gpt-6-sol", "GPT-6 Sol", 2, 0.20, 10),
		withCredits(openai("gpt-6-luna", "GPT-6 Luna", 0.10, 0.01, 0.50), 2.5, 0.25, 12.5),
		withCredits(openai("gpt-5.6-sol", "GPT-5.6 Sol", 5, 0.50, 30), 125, 12.5, 750),
		withCredits(openai("gpt-5.6-terra", "GPT-5.6 Terra", 2, 0.20, 12), 50, 5, 300),
		withCredits(openai("gpt-5.6-luna", "GPT-5.6 Luna", 0.20, 0.02, 1.20), 5, 0.5, 30),
		withLong(openai("gpt-5.5", "GPT-5.5", 5, 0.50, 30), 272_000, 10, 45, 10, 10, 1),
		withLong(openai("gpt-5.4", "GPT-5.4", 2.50, 0.25, 15), 272_000, 5, 22.50, 5, 5, 0.50),
		openai("gpt-5.4-mini", "GPT-5.4 mini", 0.75, 0.075, 4.50),
		openai("gpt-5.3-codex", "GPT-5.3 Codex", 1.75, 0.175, 14),
		openai("gpt-5.2", "GPT-5.2", 1.75, 0.175, 14),
		legacy(openai("gpt-5.2-codex", "GPT-5.2 Codex", 1.75, 0.175, 14)),
		openai("gpt-5.1", "GPT-5.1", 1.25, 0.125, 10),
		legacy(openai("gpt-5.1-codex", "GPT-5.1 Codex", 1.25, 0.125, 10)),
		legacy(openai("gpt-5.1-codex-max", "GPT-5.1 Codex Max", 1.25, 0.125, 10)),
		legacy(openai("gpt-5.1-codex-mini", "GPT-5.1 Codex mini", 0.25, 0.025, 2)),
		legacy(openai("gpt-5", "GPT-5", 1.25, 0.125, 10)),
		legacy(openai("gpt-5-codex", "GPT-5 Codex", 1.25, 0.125, 10)),
		legacy(openai("gpt-5-mini", "GPT-5 mini", 0.25, 0.025, 2)),
		legacy(openai("gpt-5-nano", "GPT-5 nano", 0.05, 0.005, 0.40)),
		openai("gpt-4.1", "GPT-4.1", 2, 0.50, 8),
		legacy(openai("gpt-4.1-mini", "GPT-4.1 mini", 0.40, 0.10, 1.60)),
		legacy(openai("gpt-4o", "GPT-4o", 2.50, 1.25, 10)),
		legacy(openai("o3", "o3", 2, 0.50, 8)),
		legacy(openai("o4-mini", "o4-mini", 1.10, 0.275, 4.40)),
		legacy(openai("codex-mini-latest", "codex-mini", 1.50, 0.375, 6)),

		// Google
		// Gemini 4: from 12 Jan 2027 cache writes cost 1.25x input and reads 0.05x.
		from(gemini("gemini-4-carbon", "Gemini 4 Carbon", 4, 20, 0.20), "2027-01-12", geminiCache(4, 20)),
		from(gemini("gemini-4-neon", "Gemini 4 Neon", 3, 15, 0.15), "2027-01-12", geminiCache(3, 15)),
		from(gemini("gemini-4-hydrogen", "Gemini 4 Hydrogen", 1.5, 7.5, 0.075), "2027-01-12", geminiCache(1.5, 7.5)),
		// Introductory prices through 31 Dec 2026, doubling on 1 Jan 2027.
		from(gemini("gemini-3.8-flash", "Gemini 3.8 Flash", 0.75, 3.75, 0.075), "2027-01-01", gemini("", "", 1.50, 7.50, 0.15)),
		from(gemini("gemini-3.6-flash", "Gemini 3.6 Flash", 0.75, 3.75, 0.075), "2027-01-01", gemini("", "", 1.50, 7.50, 0.15)),
		gemini("gemini-3.5-flash-lite", "Gemini 3.5 Flash-Lite", 0.30, 2.50, 0.03),
		// Argon is not on the public price list; launch price as reported at release.
		from(gemini("gemini-4-argon", "Gemini 4 Argon", 2, 10, 0.10), "2027-01-12", geminiCache(2, 10)),
		// Antigravity's original default model, priced as Gemini 3 / 3.1 Pro.
		legacy(gemini("gemini-pro-default", "Gemini Pro (Antigravity default)", 2, 12, 0.20)),
		gemini("gemini-3.1-flash-lite", "Gemini 3.1 Flash-Lite", 0.25, 1.50, 0.025),
		withLong(gemini("gemini-3.1-pro", "Gemini 3.1 Pro", 2, 12, 0.20), 200_000, 4, 18, 4, 4, 0.40),
		legacy(withLong(gemini("gemini-3-pro", "Gemini 3 Pro", 2, 12, 0.20), 200_000, 4, 18, 4, 4, 0.40)),
		gemini("gemini-3-flash", "Gemini 3 Flash", 0.50, 3, 0.05),
		legacy(withLong(gemini("gemini-2.5-pro", "Gemini 2.5 Pro", 1.25, 10, 0.125), 200_000, 2.50, 15, 2.50, 2.50, 0.25)),
		legacy(gemini("gemini-2.5-flash", "Gemini 2.5 Flash", 0.30, 2.50, 0.03)),
		gemini("gemini-2.5-flash-lite", "Gemini 2.5 Flash-Lite", 0.10, 0.40, 0.01),
	}
	m := make(map[string]Price, len(list))
	for _, p := range list {
		m[p.ID] = p
	}
	return m
}()

var modelAliases = map[string]string{
	"sonnet": "claude-sonnet-5-5", "opus": "claude-opus-5-5", "haiku": "claude-haiku-5-5",
	"fable": "claude-fable-5-2", "opusplan": "claude-opus-5-5",
	"claude-sonnet-4-0": "claude-sonnet-4", "claude-opus-4-0": "claude-opus-4",
	"gemini-3.1-pro-preview": "gemini-3.1-pro", "gemini-3-pro-preview": "gemini-3-pro",
	"gemini-3-flash-preview": "gemini-3-flash",
}

var (
	dateSuffixRe   = regexp.MustCompile(`[-@]20\d{2}-?\d{2}-?\d{2}$`)
	bedrockVerRe   = regexp.MustCompile(`-v\d+(:\d+)?$`)
	variantSuffixs = []string{"-thinking", "-preview", "-latest", "-high", "-medium", "-low", "-xhigh", "-max", "-fast", "-exp",
		"-tiered", "-control", "-default"}
	// Antigravity tags Gemini serving variants with one-letter suffixes ("-n", "-a").
	geminiLetterRe = regexp.MustCompile(`^(gemini-.*\d.*?)(-[a-z])+$`)
)

// NormalizeModel maps provider spellings (dates, regions, [1m] suffixes) to one id.
func NormalizeModel(m string) string {
	s := strings.ToLower(strings.TrimSpace(m))
	if s == "" {
		return ""
	}
	s = strings.TrimSuffix(s, "[1m]")
	for _, p := range []string{"models/", "anthropic/", "openai/", "google/", "us.anthropic.", "eu.anthropic.", "apac.anthropic.", "global.anthropic.", "anthropic."} {
		s = strings.TrimPrefix(s, p)
	}
	s = bedrockVerRe.ReplaceAllString(s, "")
	s = dateSuffixRe.ReplaceAllString(s, "")
	// Codex's ChatGPT mode logs the effort as part of the id ("chatgpt-web/high").
	if strings.HasPrefix(s, "chatgpt-web/") {
		s = "chatgpt-web"
	}
	return s
}

// knownUnpriced names models that appear in logs but have no public API price.
var knownUnpriced = map[string]string{
	"chatgpt-web":   "ChatGPT web model",
	"gpt-reserve":   "GPT Reserve",
	"codex-unknown": "Codex (model not recorded)",
}

var (
	priceMu       sync.Mutex
	priceOverride map[string]Price
	priceLoaded   bool
)

func pricingPath() string { return filepath.Join(Dir(), "pricing.json") }

func overrides() map[string]Price {
	priceMu.Lock()
	defer priceMu.Unlock()
	if !priceLoaded {
		priceLoaded = true
		priceOverride = map[string]Price{}
		if data, err := os.ReadFile(pricingPath()); err == nil {
			var m map[string]Price
			if json.Unmarshal(data, &m) == nil {
				for k, p := range m {
					id := NormalizeModel(k)
					p.ID, p.Custom = id, true
					priceOverride[id] = p
				}
			}
		}
	}
	return priceOverride
}

// PriceFor returns the list price of a model, if dial knows it.
func PriceFor(model string) (Price, bool) {
	id := NormalizeModel(model)
	if id == "" {
		return Price{}, false
	}
	ov := overrides()
	try := func(k string) (Price, bool) {
		if p, ok := ov[k]; ok {
			return p, true
		}
		if a, ok := modelAliases[k]; ok {
			k = a
		}
		p, ok := builtinPrices[k]
		return p, ok
	}
	if p, ok := try(id); ok {
		return p, true
	}
	base := id
	for changed := true; changed; {
		changed = false
		for _, suf := range variantSuffixs {
			if strings.HasSuffix(base, suf) {
				base = strings.TrimSuffix(base, suf)
				changed = true
			}
		}
	}
	if m := geminiLetterRe.FindStringSubmatch(base); m != nil {
		base = m[1]
	}
	if base != id {
		if p, ok := try(base); ok {
			return p, true
		}
	}
	return Price{}, false
}

// Prices lists every known price, custom ones included, sorted by vendor and id.
func Prices() []Price {
	m := map[string]Price{}
	for k, p := range builtinPrices {
		m[k] = p
	}
	for k, p := range overrides() {
		m[k] = p
	}
	out := make([]Price, 0, len(m))
	for _, p := range m {
		out = append(out, p)
	}
	sort.Slice(out, func(i, j int) bool {
		if out[i].Vendor != out[j].Vendor {
			return out[i].Vendor < out[j].Vendor
		}
		return out[i].ID < out[j].ID
	})
	return out
}

// Cost is what r would have cost at list price, in USD.
func (p Price) Cost(r Rec) float64 {
	if p.Next != nil && p.NextFrom > 0 && r.TS >= p.NextFrom {
		return p.Next.Cost(r)
	}
	in, out, cw5, cw1, cr := p.In, p.Out, p.CW5, p.CW1, p.CR
	if p.LongAt > 0 && r.In+r.CW5+r.CW1+r.CR > p.LongAt {
		in, out, cw5, cw1, cr = p.LongIn, p.LongOut, p.LongCW5, p.LongCW1, p.LongCR
	}
	c := (float64(r.In)*in + float64(r.CW5)*cw5 + float64(r.CW1)*cw1 + float64(r.CR)*cr + float64(r.Out)*out) / 1e6
	if r.Flags&FlagFast != 0 {
		m := p.Fast
		if m == 0 {
			m = 2
		}
		c *= m
	}
	if r.Flags&FlagUS != 0 {
		c *= 1.1
	}
	return c + float64(r.Web)*p.WebPer1K/1000
}

// CodexCredits is the plan-credit equivalent of r, when the model has a credit rate.
func (p Price) CodexCredits(r Rec) float64 {
	if len(p.Credits) != 3 {
		return 0
	}
	return (float64(r.In+r.CW5+r.CW1)*p.Credits[0] + float64(r.CR)*p.Credits[1] + float64(r.Out)*p.Credits[2]) / 1e6
}

// CostOf prices a record; ok is false when the model has no known price.
func CostOf(r Rec) (float64, bool) {
	p, ok := PriceFor(r.Model)
	if !ok {
		return 0, false
	}
	return p.Cost(r), true
}

// ModelVendor guesses who makes a model from its id.
func ModelVendor(model string) string {
	id := NormalizeModel(model)
	if p, ok := PriceFor(id); ok && p.Vendor != "" {
		return p.Vendor
	}
	switch {
	case strings.HasPrefix(id, "claude"), id == "sonnet", id == "opus", id == "haiku", id == "fable":
		return "anthropic"
	case strings.HasPrefix(id, "gpt"), strings.HasPrefix(id, "o1"), strings.HasPrefix(id, "o3"),
		strings.HasPrefix(id, "o4"), strings.HasPrefix(id, "codex"), strings.HasPrefix(id, "chatgpt"):
		return "openai"
	case strings.HasPrefix(id, "gemini"), strings.HasPrefix(id, "gemma"):
		return "google"
	}
	return "other"
}

// ModelName is a readable model name ("Claude Opus 5.5", "GPT-6.1 Sol").
func ModelName(model string) string {
	id := NormalizeModel(model)
	if id == "" {
		return "Unknown model"
	}
	if n, ok := knownUnpriced[id]; ok {
		if p, priced := PriceFor(id); !priced || p.Name == "" {
			return n
		}
	}
	if p, ok := PriceFor(id); ok && p.Name != "" && (NormalizeModel(p.ID) == id || modelAliases[id] == p.ID) {
		return p.Name
	}
	if p, ok := PriceFor(id); ok && p.Name != "" {
		// A variant of a known model ("-thinking", "-high"): keep the suffix visible.
		suffix := strings.TrimPrefix(id, p.ID)
		return strings.TrimSpace(p.Name + " " + prettify(strings.TrimPrefix(suffix, "-")))
	}
	return prettify(id)
}

// prettify turns "claude-opus-4-6" into "Claude Opus 4.6" and "gpt-6-luna" into "GPT-6 Luna".
func prettify(id string) string {
	if id == "" {
		return ""
	}
	if strings.HasPrefix(id, "gpt-") {
		rest := strings.Split(strings.TrimPrefix(id, "gpt-"), "-")
		out := "GPT-" + rest[0]
		for _, w := range rest[1:] {
			out += " " + title(w)
		}
		return out
	}
	parts := strings.Split(id, "-")
	var words []string
	for i := 0; i < len(parts); i++ {
		w := parts[i]
		if isDigits(w) {
			v := w
			for i+1 < len(parts) && isDigits(parts[i+1]) && len(parts[i+1]) <= 2 {
				v += "." + parts[i+1]
				i++
			}
			words = append(words, v)
			continue
		}
		words = append(words, title(w))
	}
	return strings.Join(words, " ")
}

func title(w string) string {
	if w == "" {
		return w
	}
	r := []rune(w)
	r[0] = unicode.ToUpper(r[0])
	return string(r)
}

func isDigits(s string) bool {
	if s == "" {
		return false
	}
	for _, c := range s {
		if c < '0' || c > '9' {
			return false
		}
	}
	return true
}
