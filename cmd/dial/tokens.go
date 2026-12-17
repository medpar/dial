package main

import (
	"context"
	"encoding/csv"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"sort"
	"strconv"
	"strings"
	"time"

	"github.com/medpar/dial/internal/state"
	"github.com/medpar/dial/internal/stream"
	"github.com/medpar/dial/internal/tokens"
	"github.com/medpar/dial/internal/ui"
	"github.com/medpar/dial/internal/vault"
)

const tokensUsage = `dial tokens — every LLM token you spent, from the apps' own logs

  dial tokens [--days N]              summary (refreshes the local index first)
  dial tokens --json [--cached]       dashboard data for the app
  dial tokens sync [--full] [--background] [--no-remotes] [--no-official] [--stream-json]
  dial tokens daily [--days 30]       tokens and cost per day
  dial tokens models|accounts|apps|projects|machines [--days N]
  dial tokens sessions [--limit 20]   most expensive sessions
  dial tokens export [--days N]       CSV: day × provider × app × machine × account × model × project
  dial tokens prices [--json]         list prices used for API-equivalent cost
  dial tokens plan <account> --name "Claude Max 5x" --price 100 [--currency USD] [--since 2026-01-01] [--until …]
  dial tokens plan <account> --none | --reset
  dial tokens label <account> <label>
  dial tokens assign claude|codex|antigravity|gemini <account>|none   count unattributed usage towards an account
  dial tokens settings [--json] [--currency USD|EUR] [--remotes on|off]
  dial tokens connect anthropic|openai   (reads an Admin API key from stdin)
  dial tokens disconnect anthropic|openai
  dial tokens import-csv <spend-report.csv> [--from YYYY-MM-DD --to YYYY-MM-DD]
  dial tokens imports [rm <id>]
`

func cmdTokens(args []string) {
	sub := ""
	if len(args) > 0 && !strings.HasPrefix(args[0], "-") {
		sub, args = args[0], args[1:]
	}
	switch sub {
	case "":
		o := parse(args, "days")
		if o.has("json") {
			tokensJSON(o)
			return
		}
		tokensSummary(o)
	case "sync", "refresh":
		tokensSync(parse(args))
	case "daily", "days":
		tokensDaily(parse(args, "days"))
	case "models", "accounts", "apps", "projects", "machines", "providers":
		tokensBreakdown(sub, parse(args, "days", "limit"))
	case "sessions":
		tokensSessions(parse(args, "days", "limit"))
	case "export", "csv":
		tokensExport(parse(args, "days", "from", "to"))
	case "prices", "pricing":
		tokensPrices(parse(args))
	case "plan", "plans", "subscription":
		tokensPlan(parse(args, "name", "price", "currency", "since", "until"))
	case "label", "alias":
		tokensLabel(parse(args))
	case "assign":
		tokensAssign(parse(args))
	case "settings":
		tokensSettings(parse(args, "currency", "remotes"))
	case "connect":
		tokensConnect(parse(args, "key"))
	case "disconnect":
		tokensDisconnect(parse(args))
	case "import-csv", "import":
		tokensImport(parse(args, "from", "to"))
	case "imports":
		tokensImports(parse(args))
	case "timeline":
		printJSON(tokens.Timeline())
	case "help", "-h", "--help":
		fmt.Print(tokensUsage)
	default:
		fmt.Fprintf(os.Stderr, "unknown tokens command %q\n\n", sub)
		fmt.Print(tokensUsage)
		os.Exit(2)
	}
}

// loadDashboard refreshes the local index (unless cached) and aggregates it
// with the remote caches and official data.
func loadDashboard(ctx context.Context, cached bool) *tokens.Dashboard {
	var idx *tokens.Index
	if cached {
		idx = tokens.LoadIndex()
	} else {
		idx, _ = tokens.RefreshLocal(ctx, tokens.Options{Lazy: true}, 4*time.Second)
	}
	s := tokens.LoadSettings()
	var remotes []*tokens.RemoteCache
	if !s.SkipRemotes {
		remotes = tokens.LoadRemoteCaches()
	}
	return tokens.Build(tokens.Input{Local: idx, Remotes: remotes, Settings: s, Official: tokens.LoadOfficial(), Network: !cached})
}

func tokensJSON(o opts) {
	ctx, cancel := signalContext()
	defer cancel()
	d := loadDashboard(ctx, o.has("cached"))
	enc := json.NewEncoder(os.Stdout)
	enc.SetEscapeHTML(false)
	_ = enc.Encode(d)
}

func tokensSync(o opts) {
	ctx, cancel := signalContext()
	defer cancel()
	emit := makeEmitter(o)
	say := func(msg string) {
		if emit != nil {
			emit.Status(msg)
		} else if !o.has("json") {
			fmt.Fprintln(os.Stderr, ui.Dim(msg))
		}
	}
	start := time.Now()
	// --background is the app's periodic sync: two parser threads, and the
	// providers' APIs at most once an hour.
	background := o.has("background")
	workers, apiAge := 0, time.Duration(0)
	if background {
		workers, apiAge = 2, time.Hour
	}
	say("Reading local logs")
	lastPct := -1
	idx, err := tokens.RefreshLocal(ctx, tokens.Options{Full: o.has("full"), Workers: workers, Progress: func(p tokens.Progress) {
		if p.Phase != "parse" || p.TotalBytes == 0 {
			return
		}
		pct := int(100 * p.Bytes / p.TotalBytes)
		if pct == lastPct {
			return
		}
		lastPct = pct
		msg := fmt.Sprintf("Reading local logs · %d%% (%d of %d files)", pct, p.Done, p.Total)
		if emit != nil {
			emit.Emit(stream.Event{Event: "status", Message: msg, Data: p})
		} else if !o.has("json") && ui.IsTTY() {
			fmt.Fprintf(os.Stderr, "\r%s   ", ui.Dim(msg))
		}
	}}, 2*time.Minute)
	if !o.has("json") && emit == nil && ui.IsTTY() && lastPct >= 0 {
		fmt.Fprintln(os.Stderr)
	}
	if err != nil && errors.Is(err, context.Canceled) {
		emit.DoneErr(err)
		die(err)
	}
	var problems []string
	s := tokens.LoadSettings()
	if !s.SkipRemotes && !o.has("no-remotes") {
		for _, r := range state.LoadConfig().Remotes {
			say("Pulling token logs from " + r.Name)
			if _, err := tokens.PullRemote(ctx, r, 4*time.Minute); err != nil {
				problems = append(problems, r.Name+": "+err.Error())
			}
		}
	}
	if !o.has("no-official") {
		for _, err := range tokens.SyncOfficial(ctx, say, apiAge) {
			problems = append(problems, err.Error())
		}
	}
	records := 0
	for _, fe := range idx.Files {
		records += len(fe.Recs)
	}
	msg := fmt.Sprintf("Indexed %d records from %d files in %s", records, len(idx.Files), time.Since(start).Round(100*time.Millisecond))
	result := map[string]any{"records": records, "files": len(idx.Files), "problems": problems}
	if emit != nil {
		emit.DoneOK(msg, result)
		return
	}
	if o.has("json") {
		printJSON(result)
		return
	}
	ui.OK(msg)
	for _, p := range problems {
		ui.Warn(p)
	}
}

// ---- Terminal output --------------------------------------------------------

type tokAgg struct {
	tok, cost, req, in, cw, cr, out int64
}

func (a *tokAgg) addFact(f []int64) {
	a.req += f[8]
	a.in += f[9]
	a.cw += f[10]
	a.cr += f[11]
	a.out += f[12]
	a.tok += f[9] + f[10] + f[11] + f[12]
	a.cost += f[14]
}

func fmtTok(n int64) string {
	f := float64(n)
	switch {
	case n >= 1e12:
		return fmt.Sprintf("%.2fT", f/1e12)
	case n >= 1e9:
		return fmt.Sprintf("%.2fB", f/1e9)
	case n >= 1e6:
		return fmt.Sprintf("%.1fM", f/1e6)
	case n >= 1e3:
		return fmt.Sprintf("%.1fK", f/1e3)
	}
	return strconv.FormatInt(n, 10)
}

func fmtMoney(d *tokens.Dashboard, usdMicros int64) string {
	v := float64(usdMicros) / 1e6
	sym := "$"
	if d.Currency == "EUR" && d.USDPerEUR > 0 {
		v /= d.USDPerEUR
		sym = "€"
	}
	return sym + thousands(v)
}

func thousands(v float64) string {
	neg := v < 0
	if neg {
		v = -v
	}
	s := fmt.Sprintf("%.2f", v)
	if v >= 100 {
		s = fmt.Sprintf("%.0f", v)
	}
	intPart, frac, _ := strings.Cut(s, ".")
	var b strings.Builder
	for i, c := range intPart {
		if i > 0 && (len(intPart)-i)%3 == 0 {
			b.WriteByte(',')
		}
		b.WriteRune(c)
	}
	out := b.String()
	if frac != "" {
		out += "." + frac
	}
	if neg {
		out = "-" + out
	}
	return out
}

// dayRange returns the first day offset to include for --days N (0 = all time).
func dayRange(d *tokens.Dashboard, o opts) int64 {
	n, _ := strconv.Atoi(o.get("days"))
	if n <= 0 {
		return 0
	}
	return int64(d.Days - n)
}

func tokensSummary(o opts) {
	ctx, cancel := signalContext()
	defer cancel()
	d := loadDashboard(ctx, o.has("cached"))
	from := dayRange(d, o)
	today := int64(d.Days - 1)
	var all, tod, last30 tokAgg
	byPlat := map[int64]*tokAgg{}
	for _, f := range d.Facts {
		if f[0] < from {
			continue
		}
		all.addFact(f)
		if f[0] == today {
			tod.addFact(f)
		}
		if f[0] > today-30 {
			last30.addFact(f)
		}
		a := byPlat[f[1]]
		if a == nil {
			a = &tokAgg{}
			byPlat[f[1]] = a
		}
		a.addFact(f)
	}
	span := "all time"
	if from > 0 {
		span = "last " + o.get("days") + " days"
	}
	fmt.Printf("%s %s\n", ui.Bold("Tokens"), ui.Dim("· "+span+" · since "+d.FirstDay+" · "+strconv.Itoa(d.Totals.ActiveDays)+" active days"))
	fmt.Printf("  %-10s %s  %s  %s\n", "Total", ui.Bold(ui.Pad(fmtTok(all.tok), 8)), ui.Pad(fmtMoney(d, all.cost)+" at API prices", 24), ui.Dim(thousands(float64(all.req))+" requests · "+strconv.Itoa(d.Totals.Sessions)+" sessions"))
	fmt.Printf("  %-10s %s  %s  %s\n", "Today", ui.Pad(fmtTok(tod.tok), 8), ui.Pad(fmtMoney(d, tod.cost), 24),
		ui.Dim("last hour "+fmtTok(d.Recent.LastHour.Tokens)+" · last 5h "+fmtTok(d.Recent.Last5h.Tokens)))
	if from == 0 {
		fmt.Printf("  %-10s %s  %s\n", "Last 30d", ui.Pad(fmtTok(last30.tok), 8), fmtMoney(d, last30.cost))
	}
	if all.tok > 0 {
		hit := float64(all.cr) / float64(all.in+all.cw+all.cr) * 100
		fmt.Printf("  %-10s %s\n", "Mix", ui.Dim(fmt.Sprintf("input %s · cache write %s · cache read %s (%.0f%% of input) · output %s",
			fmtTok(all.in), fmtTok(all.cw), fmtTok(all.cr), hit, fmtTok(all.out))))
	}
	monthly := subscriptionMonthly(d)
	if monthly > 0 {
		fmt.Printf("  %-10s %s\n", "Plans", ui.Dim(fmt.Sprintf("%s/month across %d plans", fmtMoney(d, int64(monthly*1e6)), activeSubs(d))))
	}
	fmt.Println()
	printBreakdown(d, "PROVIDER", 1, from, 10)
	printBreakdown(d, "MODEL", 5, from, 10)
	printBreakdown(d, "ACCOUNT", 4, from, 10)
	printBreakdown(d, "APP", 2, from, 8)
	if len(d.Machines) > 1 {
		printBreakdown(d, "MACHINE", 3, from, 6)
	}
	for _, s := range d.Sources {
		if s.ErrorMsg != "" {
			ui.Warn(fmt.Sprintf("%s (%s): %d files unreadable — %s", s.Name, s.Machine, s.Errors, s.ErrorMsg))
		}
	}
	for _, r := range d.Remotes {
		if !r.OK && !r.Disabled {
			msg := r.Message
			if r.Synced.IsZero() {
				msg = "never pulled — run `dial tokens sync`"
			}
			ui.Warn(fmt.Sprintf("remote %s: %s", r.Name, msg))
		}
	}
	for _, w := range d.Warnings {
		ui.Warn(w)
	}
}

func activeSubs(d *tokens.Dashboard) int {
	n := 0
	for _, s := range d.Subscriptions {
		if s.Until == "" || s.Until >= d.Today {
			n++
		}
	}
	return n
}

// subscriptionMonthly is the current monthly cost of every open plan, in USD.
func subscriptionMonthly(d *tokens.Dashboard) float64 {
	total := 0.0
	for _, s := range d.Subscriptions {
		if s.Until != "" && s.Until < d.Today {
			continue
		}
		p := s.Price
		if s.Currency == "EUR" && d.USDPerEUR > 0 {
			p *= d.USDPerEUR
		}
		total += p
	}
	return total
}

func dimName(d *tokens.Dashboard, col int, id int64) string {
	i := int(id)
	switch col {
	case 1:
		if i < len(d.Platforms) {
			return d.Platforms[i].Name
		}
	case 2:
		if i < len(d.Apps) {
			return d.Apps[i].Name
		}
	case 3:
		if i < len(d.Machines) {
			return d.Machines[i].Name
		}
	case 4:
		if i < len(d.Accounts) {
			return d.Accounts[i].Label
		}
	case 5:
		if i < len(d.Models) {
			return d.Models[i].Name
		}
	case 6:
		if i < len(d.Projects) {
			return d.Projects[i].Name
		}
	}
	return "?"
}

func printBreakdown(d *tokens.Dashboard, title string, col int, from int64, limit int) {
	by := map[int64]*tokAgg{}
	var total int64
	for _, f := range d.Facts {
		if f[0] < from {
			continue
		}
		a := by[f[col]]
		if a == nil {
			a = &tokAgg{}
			by[f[col]] = a
		}
		a.addFact(f)
		total += f[9] + f[10] + f[11] + f[12]
	}
	type kv struct {
		id int64
		a  *tokAgg
	}
	var l []kv
	for k, v := range by {
		l = append(l, kv{k, v})
	}
	sort.Slice(l, func(i, j int) bool { return l[i].a.tok > l[j].a.tok })
	fmt.Println(ui.Dim("BY " + title))
	for i, x := range l {
		if limit > 0 && i >= limit {
			fmt.Println(ui.Dim(fmt.Sprintf("  … %d more", len(l)-limit)))
			break
		}
		pct := 0.0
		if total > 0 {
			pct = float64(x.a.tok) / float64(total) * 100
		}
		fmt.Printf("  %s %s %s %s  %s\n", ui.Pad(trunc(dimName(d, col, x.id), 34), 34), ui.Pad(fmtTok(x.a.tok), 8),
			ui.Bar(pct, 12), ui.Pad(fmt.Sprintf("%5.1f%%", pct), 7), fmtMoney(d, x.a.cost))
	}
	fmt.Println()
}

func trunc(s string, n int) string {
	r := []rune(s)
	if len(r) > n {
		return string(r[:n-1]) + "…"
	}
	return s
}

func tokensBreakdown(kind string, o opts) {
	ctx, cancel := signalContext()
	defer cancel()
	d := loadDashboard(ctx, o.has("cached"))
	col := map[string]int{"providers": 1, "apps": 2, "machines": 3, "accounts": 4, "models": 5, "projects": 6}[kind]
	limit, _ := strconv.Atoi(o.get("limit"))
	if o.has("json") {
		by := map[int64]*tokAgg{}
		from := dayRange(d, o)
		for _, f := range d.Facts {
			if f[0] < from {
				continue
			}
			a := by[f[col]]
			if a == nil {
				a = &tokAgg{}
				by[f[col]] = a
			}
			a.addFact(f)
		}
		var out []map[string]any
		for id, a := range by {
			out = append(out, map[string]any{"name": dimName(d, col, id), "tokens": a.tok, "cost_usd": float64(a.cost) / 1e6,
				"requests": a.req, "input": a.in, "cache_write": a.cw, "cache_read": a.cr, "output": a.out})
		}
		sort.Slice(out, func(i, j int) bool { return out[i]["tokens"].(int64) > out[j]["tokens"].(int64) })
		printJSON(out)
		return
	}
	printBreakdown(d, strings.ToUpper(strings.TrimSuffix(kind, "s")), col, dayRange(d, o), limit)
}

func tokensDaily(o opts) {
	ctx, cancel := signalContext()
	defer cancel()
	d := loadDashboard(ctx, o.has("cached"))
	n, _ := strconv.Atoi(o.get("days"))
	if n <= 0 {
		n = 30
	}
	days := make([]tokAgg, d.Days)
	for _, f := range d.Facts {
		days[f[0]].addFact(f)
	}
	start := max(d.Days-n, 0)
	if o.has("json") {
		var out []map[string]any
		for i := start; i < d.Days; i++ {
			out = append(out, map[string]any{"day": dayLabel(d, i), "tokens": days[i].tok, "cost_usd": float64(days[i].cost) / 1e6, "requests": days[i].req})
		}
		printJSON(out)
		return
	}
	var peak int64
	for i := start; i < d.Days; i++ {
		peak = max(peak, days[i].tok)
	}
	for i := start; i < d.Days; i++ {
		pct := 0.0
		if peak > 0 {
			pct = float64(days[i].tok) / float64(peak) * 100
		}
		fmt.Printf("  %s %s %s %s\n", dayLabel(d, i), ui.Pad(fmtTok(days[i].tok), 8), ui.Bar(pct, 24), fmtMoney(d, days[i].cost))
	}
}

func dayLabel(d *tokens.Dashboard, offset int) string {
	t, err := time.Parse("2006-01-02", d.FirstDay)
	if err != nil {
		return strconv.Itoa(offset)
	}
	return t.AddDate(0, 0, offset).Format("2006-01-02")
}

func tokensSessions(o opts) {
	ctx, cancel := signalContext()
	defer cancel()
	d := loadDashboard(ctx, o.has("cached"))
	limit, _ := strconv.Atoi(o.get("limit"))
	if limit <= 0 {
		limit = 20
	}
	list := append([]tokens.Session(nil), d.Sessions...)
	if days, _ := strconv.Atoi(o.get("days")); days > 0 {
		cut := time.Now().AddDate(0, 0, -days).Unix()
		f := list[:0]
		for _, s := range list {
			if s.End >= cut {
				f = append(f, s)
			}
		}
		list = f
	}
	sort.Slice(list, func(i, j int) bool { return list[i].CostMicros > list[j].CostMicros })
	if len(list) > limit {
		list = list[:limit]
	}
	if o.has("json") {
		printJSON(list)
		return
	}
	for _, s := range list {
		title := s.Title
		if title == "" {
			title = s.ID
		}
		fmt.Printf("  %s %s %s  %s\n", ui.Pad(fmtMoney(d, s.CostMicros), 10), ui.Pad(fmtTok(s.Tokens), 8),
			ui.Pad(trunc(title, 50), 50), ui.Dim(dimName(d, 5, int64(s.Model))+" · "+time.Unix(s.End, 0).Format("2006-01-02")))
	}
}

func tokensExport(o opts) {
	ctx, cancel := signalContext()
	defer cancel()
	d := loadDashboard(ctx, o.has("cached"))
	from := dayRange(d, o)
	w := csv.NewWriter(os.Stdout)
	_ = w.Write([]string{"day", "provider", "app", "machine", "account", "model", "project", "requests",
		"input_tokens", "cache_write_tokens", "cache_read_tokens", "output_tokens", "reasoning_tokens", "total_tokens", "api_equivalent_usd", "estimated"})
	for _, f := range d.Facts {
		day := dayLabel(d, int(f[0]))
		if f[0] < from || (o.get("from") != "" && day < o.get("from")) || (o.get("to") != "" && day > o.get("to")) {
			continue
		}
		est := ""
		if f[7]&1 != 0 {
			est = "yes"
		}
		_ = w.Write([]string{day, dimName(d, 1, f[1]), dimName(d, 2, f[2]), dimName(d, 3, f[3]), dimName(d, 4, f[4]),
			d.Models[f[5]].ID, dimName(d, 6, f[6]), strconv.FormatInt(f[8], 10),
			strconv.FormatInt(f[9], 10), strconv.FormatInt(f[10], 10), strconv.FormatInt(f[11], 10), strconv.FormatInt(f[12], 10),
			strconv.FormatInt(f[13], 10), strconv.FormatInt(f[9]+f[10]+f[11]+f[12], 10),
			strconv.FormatFloat(float64(f[14])/1e6, 'f', 4, 64), est})
	}
	w.Flush()
}

func tokensPrices(o opts) {
	list := tokens.Prices()
	if o.has("json") {
		printJSON(list)
		return
	}
	vendor := ""
	for _, p := range list {
		if p.Vendor != vendor {
			vendor = p.Vendor
			fmt.Println(ui.Dim(strings.ToUpper(vendor) + "  (USD per million tokens: input / cache write / cache read / output)"))
		}
		note := ""
		if p.Legacy {
			note = ui.Dim(" legacy")
		}
		if p.Custom {
			note = ui.Yellow(" custom")
		}
		fmt.Printf("  %-26s %7.3f / %7.3f / %7.3f / %7.3f%s\n", p.ID, p.In, p.CW5, p.CR, p.Out, note)
	}
	fmt.Println(ui.Dim("\nOverride any price in ~/.dial/tokens/pricing.json, e.g. {\"gpt-reserve\": {\"input\": 2, \"output\": 10, \"cache_read\": 0.2}}"))
}

// resolveAccountKey accepts an account key ("claude:<uuid>/<org>") or any
// dial account reference (label, email, list number).
func resolveAccountKey(ref string) (string, error) {
	if strings.Contains(ref, ":") {
		head := strings.SplitN(ref, ":", 2)[0]
		switch head {
		case "claude", "codex", "antigravity", "unknown", "org":
			if strings.Count(ref, "/") >= 1 || head == "antigravity" || head == "unknown" || head == "org" {
				return ref, nil
			}
		}
	}
	p, err := vault.Open().Resolve(ref, "")
	if err != nil {
		return "", err
	}
	return p.Key(), nil
}

func tokensPlan(o opts) {
	if len(o.pos) == 0 {
		s := tokens.LoadSettings()
		if o.has("json") {
			printJSON(map[string]any{"accounts": s.Accounts, "catalog": tokens.PlanCatalog()})
			return
		}
		for _, p := range tokens.PlanCatalog() {
			fmt.Printf("  %-30s %8.2f %s/month\n", p.Name, p.Price, p.Currency)
		}
		return
	}
	key, err := resolveAccountKey(o.pos[0])
	die(err)
	s := tokens.LoadSettings()
	a := s.Accounts[key]
	switch {
	case o.has("reset"):
		a.Plans, a.NoPlan = nil, false
	case o.has("none"):
		a.Plans, a.NoPlan = nil, true
	default:
		price, err := strconv.ParseFloat(strings.ReplaceAll(o.get("price"), ",", "."), 64)
		if err != nil || o.get("name") == "" {
			dief("usage: dial tokens plan <account> --name \"Claude Max 5x\" --price 100 [--currency USD] [--since YYYY-MM-DD] [--until YYYY-MM-DD]")
		}
		cur := strings.ToUpper(o.get("currency"))
		if cur == "" {
			cur = "USD"
		}
		p := tokens.Plan{Name: o.get("name"), Price: price, Currency: cur, Since: o.get("since"), Until: o.get("until")}
		if o.has("add") {
			a.Plans = append(a.Plans, p)
		} else {
			a.Plans = []tokens.Plan{p}
		}
		a.NoPlan = false
	}
	if a.Label == "" && len(a.Plans) == 0 && !a.NoPlan {
		delete(s.Accounts, key)
	} else {
		s.Accounts[key] = a
	}
	die(tokens.SaveSettings(s))
	if o.has("json") {
		printJSON(map[string]any{"ok": true, "account": key})
		return
	}
	ui.OK("Saved plan for " + key)
}

func tokensLabel(o opts) {
	if len(o.pos) < 2 {
		dief("usage: dial tokens label <account> <label>")
	}
	key, err := resolveAccountKey(o.pos[0])
	die(err)
	s := tokens.LoadSettings()
	a := s.Accounts[key]
	a.Label = strings.Join(o.pos[1:], " ")
	s.Accounts[key] = a
	die(tokens.SaveSettings(s))
	if o.has("json") {
		printJSON(map[string]any{"ok": true, "account": key})
		return
	}
	ui.OK("Labelled " + key + " as " + a.Label)
}

func tokensSettings(o opts) {
	s := tokens.LoadSettings()
	changed := false
	if c := strings.ToUpper(o.get("currency")); c != "" {
		if c != "USD" && c != "EUR" {
			dief("currency must be USD or EUR")
		}
		s.Currency, changed = c, true
	}
	if r := strings.ToLower(o.get("remotes")); r != "" {
		s.SkipRemotes, changed = r == "off" || r == "false" || r == "no", true
	}
	if changed {
		die(tokens.SaveSettings(s))
	}
	_, anth := tokens.AdminKey(tokens.ProviderAnthropic)
	_, oai := tokens.AdminKey(tokens.ProviderOpenAI)
	out := map[string]any{
		"currency":     s.Currency,
		"skip_remotes": s.SkipRemotes,
		"accounts":     s.Accounts,
		"catalog":      tokens.PlanCatalog(),
		"connections":  map[string]bool{"anthropic": anth, "openai": oai},
		"assign":       s.Assign,
		"imports":      importsSummary(),
	}
	if o.has("json") || !changed {
		printJSON(out)
		return
	}
	ui.OK("Saved")
}

func importsSummary() []map[string]any {
	var out []map[string]any
	if off := tokens.LoadOfficial(); off != nil {
		for _, im := range off.Imports {
			out = append(out, map[string]any{"id": im.ID, "file": im.File, "from": im.From, "to": im.To, "rows": len(im.Rows),
				"net_usd": im.Totals.NetUSD, "imported_at": im.Imported})
		}
	}
	return out
}

func tokensConnect(o opts) {
	if len(o.pos) == 0 {
		dief("usage: dial tokens connect anthropic|openai   (paste the Admin API key on stdin)")
	}
	prov := providerArg(o.pos[0])
	key := o.get("key")
	if key == "" {
		if ui.IsTTY() && !o.has("json") {
			fmt.Fprint(os.Stderr, "Admin API key: ")
		}
		b, _ := io.ReadAll(io.LimitReader(os.Stdin, 4096))
		key = strings.TrimSpace(string(b))
	}
	if key == "" {
		dief("no key given")
	}
	switch prov {
	case tokens.ProviderAnthropic:
		if !strings.HasPrefix(key, "sk-ant-admin") {
			ui.Warn("Anthropic usage history needs an Admin key (sk-ant-admin…), created in Console → Settings → Admin keys")
		}
	case tokens.ProviderOpenAI:
		if !strings.HasPrefix(key, "sk-admin") {
			ui.Warn("OpenAI usage history needs an Admin key (sk-admin…), created in platform.openai.com → Organization → Admin keys")
		}
	}
	ctx, cancel := signalContext()
	defer cancel()
	if err := tokens.VerifyAdminKey(ctx, prov, key); err != nil {
		if o.has("json") {
			printJSON(map[string]any{"ok": false, "errors": []string{err.Error()}})
			os.Exit(1)
		}
		die(err)
	}
	die(tokens.SetAdminKey(prov, key))
	errs := tokens.SyncOfficial(ctx, func(m string) {
		if !o.has("json") {
			fmt.Fprintln(os.Stderr, ui.Dim(m))
		}
	}, 0)
	if o.has("json") {
		var msgs []string
		for _, e := range errs {
			msgs = append(msgs, e.Error())
		}
		printJSON(map[string]any{"ok": len(errs) == 0, "errors": msgs})
		if len(errs) > 0 {
			os.Exit(1)
		}
		return
	}
	for _, e := range errs {
		ui.Warn(e.Error())
	}
	if len(errs) == 0 {
		ui.OK("Connected " + prov + " and downloaded its usage history")
	}
}

func providerArg(s string) string {
	switch strings.ToLower(s) {
	case "anthropic", "claude", "console":
		return tokens.ProviderAnthropic
	case "openai", "codex", "platform":
		return tokens.ProviderOpenAI
	}
	dief("unknown provider %q (use anthropic or openai)", s)
	return ""
}

func tokensDisconnect(o opts) {
	if len(o.pos) == 0 {
		dief("usage: dial tokens disconnect anthropic|openai")
	}
	prov := providerArg(o.pos[0])
	die(tokens.RemoveAdminKey(prov))
	if o.has("json") {
		printJSON(map[string]any{"ok": true})
		return
	}
	ui.OK("Disconnected " + prov)
}

func tokensImport(o opts) {
	if len(o.pos) == 0 {
		dief("usage: dial tokens import-csv <spend-report.csv> [--from YYYY-MM-DD --to YYYY-MM-DD]")
	}
	im, err := tokens.ImportCSV(o.pos[0], o.get("from"), o.get("to"))
	die(err)
	if o.has("json") {
		printJSON(im)
		return
	}
	period := im.From + " → " + im.To
	if im.From == "" && im.To == "" {
		period = "period unknown (pass --from/--to)"
	}
	ui.OK(fmt.Sprintf("Imported %d rows · %s tokens in, %s out · $%s net · %s", len(im.Rows), fmtTok(im.Totals.Input), fmtTok(im.Totals.Output), thousands(im.Totals.NetUSD), period))
}

func tokensImports(o opts) {
	if len(o.pos) >= 2 && (o.pos[0] == "rm" || o.pos[0] == "remove") {
		die(tokens.RemoveImport(o.pos[1]))
		if o.has("json") {
			printJSON(map[string]any{"ok": true})
			return
		}
		ui.OK("Removed import " + o.pos[1])
		return
	}
	printJSON(importsSummary())
}

// cmdRemoteAgentTokens answers a token pull from the Mac (runs on the host).
func cmdRemoteAgentTokens() {
	data, _ := io.ReadAll(io.LimitReader(os.Stdin, 1<<20))
	var req tokens.RemoteRequest
	_ = json.Unmarshal(data, &req)
	out, err := tokens.ServeRemote(context.Background(), req)
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	_, _ = os.Stdout.Write(out)
}

// tokensAssign sets the account unattributed usage of a platform counts towards.
func tokensAssign(o opts) {
	if len(o.pos) < 2 {
		dief("usage: dial tokens assign claude|codex|antigravity|gemini <account>|none")
	}
	plat := strings.ToLower(o.pos[0])
	switch plat {
	case "claude", "codex", "antigravity", "gemini":
	case "agy":
		plat = "antigravity"
	default:
		dief("unknown platform %q", o.pos[0])
	}
	s := tokens.LoadSettings()
	if s.Assign == nil {
		s.Assign = map[string]string{}
	}
	key := "unknown:" + plat
	if ref := o.pos[1]; ref == "none" || ref == "-" {
		delete(s.Assign, key)
	} else {
		acct, err := resolveAccountKey(ref)
		die(err)
		s.Assign[key] = acct
	}
	die(tokens.SaveSettings(s))
	if o.has("json") {
		printJSON(map[string]any{"ok": true})
		return
	}
	ui.OK("Saved")
}
