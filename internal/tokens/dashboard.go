package tokens

import (
	"math"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"time"

	"github.com/medpar/dial/internal/paths"
	"github.com/medpar/dial/internal/state"
	"github.com/medpar/dial/internal/vault"
)

// Dashboard is everything the app needs to draw the token dashboard. Facts
// are pre-aggregated per day and dimension so the app can filter and regroup
// without calling dial again.
type Dashboard struct {
	GeneratedAt time.Time `json:"generated_at"`
	Timezone    string    `json:"timezone"`
	Currency    string    `json:"currency"`
	USDPerEUR   float64   `json:"usd_per_eur,omitempty"`
	FXDate      string    `json:"fx_date,omitempty"`
	Today       string    `json:"today"`
	FirstDay    string    `json:"first_day"`
	Days        int       `json:"days"`

	Platforms []DimPlatform `json:"platforms"`
	Apps      []DimApp      `json:"apps"`
	Machines  []DimMachine  `json:"machines"`
	Accounts  []DimAccount  `json:"accounts"`
	Models    []DimModel    `json:"models"`
	Projects  []DimProject  `json:"projects"`

	// FactColumns names the columns of every Facts row.
	FactColumns []string  `json:"fact_columns"`
	Facts       [][]int64 `json:"facts"`
	// HourColumns names the columns of every Hours row.
	HourColumns []string  `json:"hour_columns"`
	Hours       [][]int64 `json:"hours"`

	Sessions      []Session      `json:"sessions"`
	Recent        Recent         `json:"recent"`
	Totals        Totals         `json:"totals"`
	Subscriptions []Subscription `json:"subscriptions"`
	Official      *Official      `json:"official,omitempty"`
	Sources       []SourceStat   `json:"sources"`
	Remotes       []RemoteStat   `json:"remotes"`
	Warnings      []string       `json:"warnings,omitempty"`
}

type DimPlatform struct {
	ID   string `json:"id"`
	Name string `json:"name"`
}

type DimApp struct {
	ID       string `json:"id"`
	Name     string `json:"name"`
	Platform string `json:"platform"`
}

type DimMachine struct {
	ID     string `json:"id"`
	Name   string `json:"name"`
	Remote bool   `json:"remote"`
}

type DimAccount struct {
	ID        string `json:"id"`
	Platform  string `json:"platform"`
	Label     string `json:"label"`
	Alias     string `json:"alias,omitempty"`
	Email     string `json:"email,omitempty"`
	Org       string `json:"org,omitempty"`
	Plan      string `json:"plan,omitempty"`
	ProfileID string `json:"profile_id,omitempty"`
	Known     bool   `json:"known"`
	Unknown   bool   `json:"unattributed,omitempty"`
}

type DimModel struct {
	ID       string  `json:"id"`
	Name     string  `json:"name"`
	Vendor   string  `json:"vendor"`
	Priced   bool    `json:"priced"`
	Legacy   bool    `json:"legacy,omitempty"`
	Input    float64 `json:"input_price,omitempty"`
	Output   float64 `json:"output_price,omitempty"`
	CacheR   float64 `json:"cache_read_price,omitempty"`
	CacheW   float64 `json:"cache_write_price,omitempty"`
	Credited bool    `json:"codex_credits,omitempty"`
}

type DimProject struct {
	ID    string   `json:"id"`
	Name  string   `json:"name"`
	Paths []string `json:"paths,omitempty"`
}

// Session is one conversation or agent thread.
type Session struct {
	ID         string `json:"id"`
	Platform   int    `json:"platform"`
	App        int    `json:"app"`
	Machine    int    `json:"machine"`
	Account    int    `json:"account"`
	Project    int    `json:"project"`
	Model      int    `json:"model"`
	Title      string `json:"title,omitempty"`
	Start      int64  `json:"start"`
	End        int64  `json:"end"`
	Requests   int64  `json:"requests"`
	Tokens     int64  `json:"tokens"`
	Input      int64  `json:"input"`
	CacheW     int64  `json:"cache_write"`
	CacheR     int64  `json:"cache_read"`
	Output     int64  `json:"output"`
	CostMicros int64  `json:"cost_micros"`
	Estimated  bool   `json:"estimated,omitempty"`
}

// Window sums usage over a recent period.
type Window struct {
	Tokens     int64            `json:"tokens"`
	CostMicros int64            `json:"cost_micros"`
	Requests   int64            `json:"requests"`
	ByPlatform map[string]int64 `json:"by_platform,omitempty"`
}

type Recent struct {
	LastHour Window `json:"last_hour"`
	Last5h   Window `json:"last_5h"`
	Last24h  Window `json:"last_24h"`
	// PerMinute is token use per minute over the last hour (oldest first).
	PerMinute []int64 `json:"per_minute"`
}

type Totals struct {
	Tokens      int64  `json:"tokens"`
	CostMicros  int64  `json:"cost_micros"`
	Requests    int64  `json:"requests"`
	Sessions    int    `json:"sessions"`
	ActiveDays  int    `json:"active_days"`
	Unpriced    int64  `json:"unpriced_tokens"`
	Estimated   int64  `json:"estimated_tokens"`
	Credits     int64  `json:"codex_credits"`
	FirstRecord string `json:"first_record,omitempty"`
	LastRecord  string `json:"last_record,omitempty"`
}

// Subscription is one paid plan period of an account.
type Subscription struct {
	Account  int     `json:"account"`
	Name     string  `json:"name"`
	Price    float64 `json:"price"`
	Currency string  `json:"currency"`
	Since    string  `json:"since"`
	Until    string  `json:"until,omitempty"`
	Default  bool    `json:"default,omitempty"`
}

type SourceStat struct {
	ID       string   `json:"id"`
	Name     string   `json:"name"`
	Machine  string   `json:"machine"`
	Files    int      `json:"files"`
	Gone     int      `json:"kept_deleted"`
	Errors   int      `json:"errors"`
	Records  int      `json:"records"`
	Tokens   int64    `json:"tokens"`
	Bytes    int64    `json:"bytes"`
	First    string   `json:"first,omitempty"`
	Last     string   `json:"last,omitempty"`
	Roots    []string `json:"roots,omitempty"`
	ErrorMsg string   `json:"error,omitempty"`
}

type RemoteStat struct {
	Name     string    `json:"name"`
	SSH      string    `json:"ssh"`
	Synced   time.Time `json:"synced_at,omitempty"`
	OK       bool      `json:"ok"`
	Message  string    `json:"message,omitempty"`
	Files    int       `json:"files"`
	Records  int       `json:"records"`
	Disabled bool      `json:"disabled,omitempty"`
}

// Input is everything Build aggregates.
type Input struct {
	Local    *Index
	Remotes  []*RemoteCache
	Settings Settings
	Official *Official
	Now      time.Time
	Location *time.Location
	Network  bool // allowed to refresh the exchange rate
}

var platformNames = map[string]string{
	PlatClaude: "Claude", PlatCodex: "Codex", PlatAntigravity: "Antigravity", PlatGemini: "Gemini CLI",
}

var appNames = map[string]string{
	"claude-desktop": "Claude Desktop", "claude-cli": "Claude Code CLI", "claude-ide": "Claude Code IDE",
	"claude-sdk": "Claude Agent SDK", "claude-web": "Claude Code (web)", "claude-code": "Claude Code",
	"codex-desktop": "Codex Desktop", "codex-cli": "Codex CLI", "codex-ide": "Codex IDE",
	"codex-exec": "Codex exec", "codex-sdk": "Codex SDK", "codex-chrome": "Codex for Chrome", "codex-other": "Codex (other)",
	"antigravity-app": "Antigravity", "antigravity-cli": "Antigravity CLI", "gemini-cli": "Gemini CLI",
	"anthropic-api": "Anthropic API", "openai-api": "OpenAI API",
}

var sourceNames = map[string]string{
	SrcClaudeCode: "Claude Code & Claude Desktop transcripts", SrcCodex: "Codex rollouts",
	SrcAntigravity: "Antigravity conversations", SrcGemini: "Gemini CLI chats",
}

func platformOf(source string) string {
	switch source {
	case SrcCodex:
		return PlatCodex
	case SrcAntigravity:
		return PlatAntigravity
	case SrcGemini:
		return PlatGemini
	}
	return PlatClaude
}

type interner struct {
	ids []string
	m   map[string]int
}

func newInterner() *interner { return &interner{m: map[string]int{}} }

func (in *interner) id(s string) int {
	if i, ok := in.m[s]; ok {
		return i
	}
	i := len(in.ids)
	in.m[s] = i
	in.ids = append(in.ids, s)
	return i
}

type factKey struct {
	day                                    int32
	plat, app, mach, acct, model, proj, fl uint16
}

type factVal struct{ req, in, cw, cr, out, rs, cost int64 }

type hourKey struct {
	day                   int32
	hour                  int8
	plat, app, mach, acct uint16
}

type hourVal struct{ tok, cost, req int64 }

type sessAgg struct {
	Session
	models map[int]int64
}

// fileRef is a file plus where it came from.
type fileRef struct {
	fe      *FileEntry
	idx     *Index
	machine string
	remote  *RemoteCache
}

// Build aggregates the local index and remote caches into a dashboard.
func Build(in Input) *Dashboard {
	now := in.Now
	if now.IsZero() {
		now = time.Now()
	}
	loc := in.Location
	if loc == nil {
		loc = time.Local
	}
	d := &Dashboard{
		GeneratedAt: now.UTC(),
		Timezone:    loc.String(),
		Currency:    in.Settings.Currency,
		FactColumns: []string{"day", "platform", "app", "machine", "account", "model", "project", "flags",
			"requests", "input", "cache_write", "cache_read", "output", "reasoning", "cost_micros"},
		HourColumns: []string{"day", "hour", "platform", "app", "machine", "account", "tokens", "cost_micros", "requests"},
	}
	if d.Timezone == "Local" {
		if tz := os.Getenv("TZ"); tz != "" {
			d.Timezone = tz
		} else if link, err := os.Readlink("/etc/localtime"); err == nil {
			if i := strings.Index(link, "zoneinfo/"); i >= 0 {
				d.Timezone = link[i+len("zoneinfo/"):]
			}
		}
	}
	if fx, ok := LoadFX(in.Network); ok {
		d.USDPerEUR, d.FXDate = fx.USDPerEUR, fx.Date
	}
	rs := newResolver(in.Settings)

	plats, apps, machs, accts, models, projs := newInterner(), newInterner(), newInterner(), newInterner(), newInterner(), newInterner()
	machs.id("local")
	projs.id("") // 0 = no project
	projPaths := map[int]map[string]bool{}

	var files []fileRef
	if in.Local != nil {
		for _, fe := range in.Local.Files {
			files = append(files, fileRef{fe: fe, idx: in.Local, machine: "local"})
		}
	}
	for _, rc := range in.Remotes {
		if rc == nil || rc.Index == nil {
			continue
		}
		machs.id(rc.Name)
		for _, fe := range rc.Index.Files {
			files = append(files, fileRef{fe: fe, idx: rc.Index, machine: rc.Name, remote: rc})
		}
	}

	type resolved struct {
		plat, app, mach, acct, proj int
		title, sess, model          string
		strong                      bool // account read from the log or the app's own index
	}
	res := make([]resolved, len(files))
	// Subagent transcripts carry no account line of their own: they inherit
	// the one their parent session's transcript recorded.
	sessAccount := map[string]string{}
	sessKey := func(f fileRef) string { return f.idx.ID + "\x00" + f.fe.Source + "\x00" + f.fe.Session }
	for _, f := range files {
		if f.fe.Account != "" && f.fe.Session != "" {
			if _, ok := sessAccount[sessKey(f)]; !ok {
				sessAccount[sessKey(f)] = f.fe.Account
			}
		}
	}
	for i, f := range files {
		fe := f.fe
		if fe.Account == "" && fe.Session != "" {
			if a := sessAccount[sessKey(f)]; a != "" {
				cp := *fe
				cp.Account = a
				fe = &cp
			}
		}
		plat := platformOf(fe.Source)
		metaKey := ""
		switch fe.Source {
		case SrcClaudeCode:
			metaKey = "claude:" + fe.Session
		case SrcCodex:
			metaKey = "codex:" + fe.Session
		case SrcAntigravity:
			metaKey = "ag:" + fe.Session
		}
		meta := f.idx.Meta[metaKey]
		if meta.Account == "" && f.remote != nil && in.Local != nil {
			// A remote session may be indexed by this Mac's desktop app (SSH sessions).
			meta = mergeMeta(in.Local.Meta[metaKey], meta)
		}
		machine := f.machine
		if fe.SSHHost != "" || meta.SSHHost != "" {
			host := meta.SSHHost
			if host == "" {
				host = fe.SSHHost
			}
			machine = rs.machineForHost(host, machine)
		}
		var first int64
		for _, r := range fe.Recs {
			if r.TS > 0 && (first == 0 || r.TS < first) {
				first = r.TS
			}
		}
		acct, strong := rs.account(fe, plat, meta, f, first)
		app := fe.App
		if app == "" {
			app = map[string]string{PlatClaude: "claude-code", PlatCodex: "codex-cli", PlatAntigravity: "antigravity-app", PlatGemini: "gemini-cli"}[plat]
		}
		cwd := fe.CWD
		if cwd == "" {
			cwd = meta.CWD
		}
		pid, pname, ppath := projectOf(cwd)
		pi := 0
		if pid != "" {
			pi = projs.id(pid + "\x00" + pname)
			if projPaths[pi] == nil {
				projPaths[pi] = map[string]bool{}
			}
			if ppath != "" {
				projPaths[pi][ppath] = true
			}
		}
		title := fe.Title
		if title == "" {
			title = meta.Title
		}
		res[i] = resolved{
			plat: plats.id(plat), app: apps.id(app), mach: machs.id(machine), acct: accts.id(acct),
			proj: pi, title: title, sess: plat + ":" + fe.Session, strong: strong, model: meta.Model,
		}
	}
	// Strongly attributed copies win when the same record appears twice
	// (resumed sessions, SSH sessions mirrored on this Mac and on the host).
	order := make([]int, len(files))
	for i := range order {
		order[i] = i
	}
	sort.SliceStable(order, func(a, b int) bool {
		ra, rb := res[order[a]], res[order[b]]
		if ra.strong != rb.strong {
			return ra.strong
		}
		fa, fb := files[order[a]], files[order[b]]
		// The host's own transcript beats this Mac's partial mirror of it.
		if ma, mb := fa.fe.SSHHost != "", fb.fe.SSHHost != ""; ma != mb {
			return !ma
		}
		if fa.fe.Gone != fb.fe.Gone {
			return !fa.fe.Gone
		}
		return fa.fe.Path < fb.fe.Path
	})

	todayNum := dayNum(now.In(loc))
	facts := map[factKey]*factVal{}
	hours := map[hourKey]*hourVal{}
	sessions := map[string]*sessAgg{}
	seen := make(map[uint64]struct{}, 1<<17)
	priceCache := map[string]*Price{}
	modelIdx := map[string]int{}
	var firstTS, lastTS int64
	cutoff1h, cutoff5h, cutoff24h := now.Add(-time.Hour).Unix(), now.Add(-5*time.Hour).Unix(), now.Add(-24*time.Hour).Unix()
	d.Recent.LastHour.ByPlatform = map[string]int64{}
	d.Recent.Last5h.ByPlatform = map[string]int64{}
	d.Recent.Last24h.ByPlatform = map[string]int64{}
	d.Recent.PerMinute = make([]int64, 60)
	srcStats := map[string]*SourceStat{}
	sessWithRecs := map[string]bool{}
	var codexIn, codexCR, codexOut int64

	add := func(r Rec, ref resolved, platID string, sessID string) {
		model := r.Model
		mi, ok := modelIdx[model]
		if !ok {
			mi = models.id(NormalizeModel(model))
			modelIdx[model] = mi
		}
		pr, ok := priceCache[model]
		if !ok {
			if p, found := PriceFor(model); found {
				pr = &p
			}
			priceCache[model] = pr
		}
		var cost float64
		credits := 0.0
		if pr != nil {
			cost = pr.Cost(r)
			credits = pr.CodexCredits(r)
		} else {
			d.Totals.Unpriced += r.Total()
		}
		micros := int64(math.Round(cost * 1e6))
		t := time.Unix(r.TS, 0).In(loc)
		dn := int32(dayNum(t))
		fl := uint16(0)
		if r.Flags&FlagEst != 0 {
			fl |= 1
			d.Totals.Estimated += r.Total()
		}
		if r.Flags&FlagSide != 0 {
			fl |= 2
		}
		if r.Flags&FlagFast != 0 {
			fl |= 4
		}
		fk := factKey{day: dn, plat: uint16(ref.plat), app: uint16(ref.app), mach: uint16(ref.mach),
			acct: uint16(ref.acct), model: uint16(mi), proj: uint16(ref.proj), fl: fl}
		fv := facts[fk]
		if fv == nil {
			fv = &factVal{}
			facts[fk] = fv
		}
		fv.req += r.Requests()
		fv.in += r.In
		fv.cw += r.CW5 + r.CW1
		fv.cr += r.CR
		fv.out += r.Out
		fv.rs += r.Rs
		fv.cost += micros
		hk := hourKey{day: dn, hour: int8(t.Hour()), plat: uint16(ref.plat), app: uint16(ref.app), mach: uint16(ref.mach), acct: uint16(ref.acct)}
		hv := hours[hk]
		if hv == nil {
			hv = &hourVal{}
			hours[hk] = hv
		}
		tot := r.Total()
		hv.tok += tot
		hv.cost += micros
		hv.req += r.Requests()

		s := sessions[sessID]
		if s == nil {
			s = &sessAgg{Session: Session{ID: sessID, Platform: ref.plat, App: ref.app, Machine: ref.mach,
				Account: ref.acct, Project: ref.proj, Title: ref.title}, models: map[int]int64{}}
			sessions[sessID] = s
		}
		if s.Title == "" {
			s.Title = ref.title
		}
		if s.Project == 0 {
			s.Project = ref.proj
		}
		if r.TS > 0 && (s.Start == 0 || r.TS < s.Start) {
			s.Start = r.TS
		}
		if r.TS > s.End {
			s.End = r.TS
		}
		s.Requests += r.Requests()
		s.Tokens += tot
		s.Input += r.In
		s.CacheW += r.CW5 + r.CW1
		s.CacheR += r.CR
		s.Output += r.Out
		s.CostMicros += micros
		s.models[mi] += tot
		if r.Flags&FlagEst != 0 {
			s.Estimated = true
		}

		d.Totals.Tokens += tot
		d.Totals.CostMicros += micros
		d.Totals.Requests += r.Requests()
		d.Totals.Credits += int64(math.Round(credits))
		if r.TS > 0 {
			if firstTS == 0 || r.TS < firstTS {
				firstTS = r.TS
			}
			if r.TS > lastTS {
				lastTS = r.TS
			}
		}
		for _, w := range []struct {
			cut int64
			win *Window
		}{{cutoff1h, &d.Recent.LastHour}, {cutoff5h, &d.Recent.Last5h}, {cutoff24h, &d.Recent.Last24h}} {
			if r.TS >= w.cut {
				w.win.Tokens += tot
				w.win.CostMicros += micros
				w.win.Requests += r.Requests()
				w.win.ByPlatform[platID] += tot
			}
		}
		if r.TS >= cutoff1h {
			if m := int((r.TS - cutoff1h) / 60); m >= 0 && m < 60 {
				d.Recent.PerMinute[m] += tot
			}
		}
	}

	for _, i := range order {
		f, ref := files[i], res[i]
		fe := f.fe
		platID := platformOf(fe.Source)
		ss := srcStats[fe.Source+"@"+f.machine]
		if ss == nil {
			ss = &SourceStat{ID: fe.Source, Name: sourceNames[fe.Source], Machine: f.machine}
			srcStats[fe.Source+"@"+f.machine] = ss
		}
		ss.Files++
		ss.Bytes += fe.Size
		if fe.Gone {
			ss.Gone++
		}
		if fe.Err != "" {
			ss.Errors++
			if ss.ErrorMsg == "" {
				ss.ErrorMsg = fe.Err
			}
		}
		for _, r := range fe.Recs {
			if r.ID != 0 {
				if _, dup := seen[r.ID]; dup {
					continue
				}
				seen[r.ID] = struct{}{}
			}
			if fe.Source == SrcAntigravity {
				r.Model = agModel(r.Model, f.idx.AGModels)
				if strings.HasPrefix(r.Model, "antigravity-model-") && in.Local != nil {
					r.Model = agModel("ag-enum:"+strings.TrimPrefix(r.Model, "antigravity-model-"), in.Local.AGModels)
				}
			}
			if fe.Source == SrcCodex && r.Model == "codex-unknown" && ref.model != "" {
				r.Model = ref.model
			}
			if fe.Cred == "api" {
				r.Flags |= FlagAPI
			}
			add(r, ref, platID, ref.sess)
			ss.Records++
			ss.Tokens += r.Total()
			if r.TS > 0 {
				day := time.Unix(r.TS, 0).In(loc).Format("2006-01-02")
				if ss.First == "" || day < ss.First {
					ss.First = day
				}
				if day > ss.Last {
					ss.Last = day
				}
			}
			if fe.Source == SrcCodex {
				codexIn += r.In + r.CW5
				codexCR += r.CR
				codexOut += r.Out
			}
		}
		if len(fe.Recs) > 0 {
			sessWithRecs[ref.sess] = true
		}
	}

	// Codex threads whose rollouts carry no usage (older Codex versions, or
	// rollouts deleted since): Codex's thread table still knows the total.
	codexTot := codexIn + codexCR + codexOut
	addThreads := func(idx *Index, machine string) {
		if idx == nil {
			return
		}
		for key, m := range idx.Meta {
			if !strings.HasPrefix(key, "codex:") || m.Tokens <= 0 {
				continue
			}
			sid := PlatCodex + ":" + strings.TrimPrefix(key, "codex:")
			if sessWithRecs[sid] {
				continue
			}
			sessWithRecs[sid] = true
			ts := m.Created
			if ts == 0 {
				ts = m.Updated
			}
			r := Rec{TS: ts, Model: m.Model, Flags: FlagEst}
			if r.Model == "" {
				r.Model = "codex-unknown"
			}
			if codexTot > 0 {
				r.In = int64(float64(m.Tokens) * float64(codexIn) / float64(codexTot))
				r.CR = int64(float64(m.Tokens) * float64(codexCR) / float64(codexTot))
				r.Out = m.Tokens - r.In - r.CR
			} else {
				r.In = m.Tokens
			}
			acct := rs.normalize(m.Account, PlatCodex)
			if acct == "" {
				acct = rs.fromTimeline(PlatCodex, "codex", ts, machine, nil)
			}
			if acct == "" {
				acct = rs.unattributed(PlatCodex)
			}
			pid, pname, ppath := projectOf(m.CWD)
			pi := 0
			if pid != "" {
				pi = projs.id(pid + "\x00" + pname)
				if projPaths[pi] == nil {
					projPaths[pi] = map[string]bool{}
				}
				if ppath != "" {
					projPaths[pi][ppath] = true
				}
			}
			app := "codex-cli"
			if strings.Contains(m.Source, "vscode") {
				app = "codex-ide"
			} else if strings.Contains(m.Source, "exec") {
				app = "codex-exec"
			}
			ref := resolved{plat: plats.id(PlatCodex), app: apps.id(app), mach: machs.id(machine),
				acct: accts.id(acct), proj: pi, title: m.Title, sess: sid}
			add(r, ref, PlatCodex, sid)
		}
	}
	addThreads(in.Local, "local")
	for _, rc := range in.Remotes {
		if rc != nil {
			addThreads(rc.Index, rc.Name)
		}
	}
	if in.Official != nil {
		in.Official.addToFacts(func(r Rec, plat, app, acct string) {
			ref := resolved{plat: plats.id(plat), app: apps.id(app), mach: machs.id("cloud"),
				acct: accts.id(acct), sess: app + ":" + time.Unix(r.TS, 0).In(loc).Format("2006-01-02")}
			add(r, ref, plat, ref.sess)
		})
	}

	// Day axis.
	firstDay := todayNum
	for k := range facts {
		if int(k.day) < firstDay {
			firstDay = int(k.day)
		}
	}
	d.FirstDay = dayString(firstDay)
	d.Today = dayString(todayNum)
	d.Days = todayNum - firstDay + 1
	active := map[int32]bool{}
	d.Facts = make([][]int64, 0, len(facts))
	for k, v := range facts {
		d.Facts = append(d.Facts, []int64{int64(int(k.day) - firstDay), int64(k.plat), int64(k.app), int64(k.mach),
			int64(k.acct), int64(k.model), int64(k.proj), int64(k.fl),
			v.req, v.in, v.cw, v.cr, v.out, v.rs, v.cost})
		active[k.day] = true
	}
	sort.Slice(d.Facts, func(i, j int) bool {
		a, b := d.Facts[i], d.Facts[j]
		for c := 0; c < 8; c++ {
			if a[c] != b[c] {
				return a[c] < b[c]
			}
		}
		return false
	})
	d.Totals.ActiveDays = len(active)
	d.Hours = make([][]int64, 0, len(hours))
	for k, v := range hours {
		d.Hours = append(d.Hours, []int64{int64(int(k.day) - firstDay), int64(k.hour), int64(k.plat), int64(k.app),
			int64(k.mach), int64(k.acct), v.tok, v.cost, v.req})
	}
	sort.Slice(d.Hours, func(i, j int) bool {
		a, b := d.Hours[i], d.Hours[j]
		for c := 0; c < 6; c++ {
			if a[c] != b[c] {
				return a[c] < b[c]
			}
		}
		return false
	})
	if firstTS > 0 {
		d.Totals.FirstRecord = time.Unix(firstTS, 0).UTC().Format(time.RFC3339)
		d.Totals.LastRecord = time.Unix(lastTS, 0).UTC().Format(time.RFC3339)
	}

	// Sessions.
	d.Sessions = make([]Session, 0, len(sessions))
	for _, s := range sessions {
		best, bestTok := 0, int64(-1)
		for m, t := range s.models {
			if t > bestTok {
				best, bestTok = m, t
			}
		}
		s.Model = best
		d.Sessions = append(d.Sessions, s.Session)
	}
	sort.Slice(d.Sessions, func(i, j int) bool { return d.Sessions[i].End > d.Sessions[j].End })
	d.Totals.Sessions = len(d.Sessions)

	// Dimensions.
	for _, id := range plats.ids {
		d.Platforms = append(d.Platforms, DimPlatform{ID: id, Name: nameOr(platformNames[id], id)})
	}
	for _, id := range apps.ids {
		plat := strings.SplitN(id, "-", 2)[0]
		switch plat {
		case "anthropic":
			plat = PlatClaude
		case "openai":
			plat = PlatCodex
		case "gemini":
			plat = PlatGemini
		}
		d.Apps = append(d.Apps, DimApp{ID: id, Name: nameOr(appNames[id], id), Platform: plat})
	}
	host, _ := os.Hostname()
	host = strings.TrimSuffix(strings.TrimSuffix(host, ".local"), ".lan")
	for _, id := range machs.ids {
		switch id {
		case "local":
			d.Machines = append(d.Machines, DimMachine{ID: id, Name: nameOr(host, "This Mac")})
		case "cloud":
			d.Machines = append(d.Machines, DimMachine{ID: id, Name: "Provider API", Remote: true})
		default:
			d.Machines = append(d.Machines, DimMachine{ID: id, Name: id, Remote: true})
		}
	}
	for _, id := range accts.ids {
		d.Accounts = append(d.Accounts, rs.describe(id))
	}
	for _, id := range models.ids {
		dm := DimModel{ID: id, Name: ModelName(id), Vendor: ModelVendor(id)}
		if p, ok := PriceFor(id); ok {
			dm.Priced, dm.Legacy = true, p.Legacy
			dm.Input, dm.Output, dm.CacheR, dm.CacheW = p.In, p.Out, p.CR, p.CW5
			dm.Credited = len(p.Credits) == 3
		}
		d.Models = append(d.Models, dm)
	}
	for i, id := range projs.ids {
		if i == 0 {
			d.Projects = append(d.Projects, DimProject{ID: "", Name: "No project"})
			continue
		}
		parts := strings.SplitN(id, "\x00", 2)
		var pl []string
		for p := range projPaths[i] {
			pl = append(pl, p)
		}
		sort.Strings(pl)
		if len(pl) > 6 {
			pl = pl[:6]
		}
		d.Projects = append(d.Projects, DimProject{ID: parts[0], Name: parts[1], Paths: pl})
	}

	// Subscriptions.
	firstUse := map[int]int{}
	for k := range facts {
		a := int(k.acct)
		if v, ok := firstUse[a]; !ok || int(k.day) < v {
			firstUse[a] = int(k.day)
		}
	}
	for ai, id := range accts.ids {
		since := ""
		if fd, ok := firstUse[ai]; ok {
			since = dayString(fd)
		}
		for _, p := range rs.plans(id, since) {
			p.Account = ai
			d.Subscriptions = append(d.Subscriptions, p)
		}
	}
	d.Official = in.Official

	// Sources and remotes.
	roots := DiscoverRoots()
	for _, ss := range srcStats {
		if ss.Machine == "local" {
			switch ss.ID {
			case SrcClaudeCode:
				ss.Roots = tildeAll(roots.Claude)
			case SrcCodex:
				for _, h := range roots.Codex {
					ss.Roots = append(ss.Roots, tilde(h.dir))
				}
			case SrcAntigravity:
				ss.Roots = tildeAll(roots.Antigravity)
			case SrcGemini:
				ss.Roots = tildeAll([]string{roots.Gemini})
			}
		}
		d.Sources = append(d.Sources, *ss)
	}
	sort.Slice(d.Sources, func(i, j int) bool {
		if d.Sources[i].Machine != d.Sources[j].Machine {
			return d.Sources[i].Machine == "local"
		}
		return d.Sources[i].Tokens > d.Sources[j].Tokens
	})
	cfg := state.LoadConfig()
	for _, r := range cfg.Remotes {
		st := RemoteStat{Name: r.Name, SSH: r.SSH, Disabled: in.Settings.SkipRemotes}
		for _, rc := range in.Remotes {
			if rc != nil && rc.Name == r.Name {
				st.Synced, st.OK, st.Message = rc.Synced, rc.OK, rc.Message
				if rc.Index != nil {
					st.Files = len(rc.Index.Files)
					for _, fe := range rc.Index.Files {
						st.Records += len(fe.Recs)
					}
				}
			}
		}
		d.Remotes = append(d.Remotes, st)
	}
	if sqliteBin() == "" {
		d.Warnings = append(d.Warnings, "sqlite3 is not installed: Antigravity conversations and Codex thread titles are skipped.")
	}
	d.fillEmpty()
	return d
}

// fillEmpty turns nil lists into empty ones so clients always get arrays,
// even before there is any usage.
func (d *Dashboard) fillEmpty() {
	if d.Platforms == nil {
		d.Platforms = []DimPlatform{}
	}
	if d.Apps == nil {
		d.Apps = []DimApp{}
	}
	if d.Machines == nil {
		d.Machines = []DimMachine{}
	}
	if d.Accounts == nil {
		d.Accounts = []DimAccount{}
	}
	if d.Models == nil {
		d.Models = []DimModel{}
	}
	if d.Projects == nil {
		d.Projects = []DimProject{}
	}
	if d.Facts == nil {
		d.Facts = [][]int64{}
	}
	if d.Hours == nil {
		d.Hours = [][]int64{}
	}
	if d.Sessions == nil {
		d.Sessions = []Session{}
	}
	if d.Subscriptions == nil {
		d.Subscriptions = []Subscription{}
	}
	if d.Sources == nil {
		d.Sources = []SourceStat{}
	}
	if d.Remotes == nil {
		d.Remotes = []RemoteStat{}
	}
	if d.Recent.PerMinute == nil {
		d.Recent.PerMinute = make([]int64, 60)
	}
}

func nameOr(a, b string) string {
	if a != "" {
		return a
	}
	return b
}

func tilde(p string) string {
	if h := paths.Home(); h != "" && strings.HasPrefix(p, h) {
		return "~" + strings.TrimPrefix(p, h)
	}
	return p
}

func tildeAll(ps []string) []string {
	var out []string
	for _, p := range ps {
		if p != "" {
			out = append(out, tilde(p))
		}
	}
	return out
}

// dayNum counts days since 1970-01-01 in t's own calendar.
func dayNum(t time.Time) int {
	y, m, d := t.Date()
	return int(time.Date(y, m, d, 0, 0, 0, 0, time.UTC).Unix() / 86400)
}

func dayString(n int) string {
	return time.Unix(int64(n)*86400, 0).UTC().Format("2006-01-02")
}

// projectOf groups a working directory into a project: worktrees fold into
// their repository, scratch and temporary folders into one bucket each.
func projectOf(cwd string) (id, name, path string) {
	cwd = strings.TrimSpace(cwd)
	if cwd == "" {
		return "", "", ""
	}
	if strings.HasPrefix(cwd, "gemini:") {
		n := strings.TrimPrefix(cwd, "gemini:")
		return strings.ToLower(n), n, ""
	}
	path = cwd
	for _, marker := range []string{"/.claude/worktrees/", "/.codex/worktrees/", "/.worktrees/", "/worktrees/"} {
		if i := strings.Index(cwd, marker); i > 0 {
			if marker == "/.codex/worktrees/" {
				// ~/.codex/worktrees/<hash>/<repo>/...
				rest := strings.Split(cwd[i+len(marker):], "/")
				if len(rest) >= 2 {
					return strings.ToLower(rest[1]), rest[1], path
				}
			}
			cwd = cwd[:i]
			break
		}
	}
	home := paths.Home()
	switch {
	case strings.Contains(cwd, "/scratch-workspaces/"), strings.Contains(cwd, "/.dial/desktop/"),
		strings.Contains(cwd, "/scratchpad"):
		return "scratch", "Scratch", ""
	case strings.HasPrefix(cwd, "/private/tmp"), strings.HasPrefix(cwd, "/tmp"), strings.HasPrefix(cwd, "/var/folders"),
		strings.HasPrefix(cwd, "/private/var/folders"):
		return "tmp", "Temporary folders", ""
	case cwd == home, cwd == "/root", strings.Count(strings.TrimSuffix(cwd, "/"), "/") <= 2 && strings.HasPrefix(cwd, "/home/") && !strings.Contains(strings.TrimPrefix(cwd, "/home/"), "/"):
		return "home", "Home folder", ""
	}
	n := filepath.Base(strings.TrimSuffix(cwd, "/"))
	if n == "" || n == "." || n == "/" {
		return "", "", ""
	}
	return strings.ToLower(n), n, path
}

// ---- Attribution ------------------------------------------------------------

type resolver struct {
	settings  Settings
	profiles  []vault.Profile
	byKey     map[string]vault.Profile
	byClaude  map[string]vault.Profile // account uuid -> profile
	byCodex   map[string]vault.Profile // chatgpt account id -> profile
	byAGEmail map[string]vault.Profile
	byID      map[string]vault.Profile // "<provider>:<id>"
	timeline  map[string][]TimelineEntry
	remotes   []state.Remote
	deskRoot  string
}

func newResolver(s Settings) *resolver {
	rs := &resolver{settings: s, byKey: map[string]vault.Profile{}, byClaude: map[string]vault.Profile{},
		byCodex: map[string]vault.Profile{}, byAGEmail: map[string]vault.Profile{}, byID: map[string]vault.Profile{},
		timeline: map[string][]TimelineEntry{}}
	rs.profiles, _ = vault.Open().All()
	for _, p := range rs.profiles {
		rs.byKey[p.Key()] = p
		rs.byID[string(p.Provider)+":"+p.ID] = p
		switch p.Provider {
		case vault.Claude:
			if _, ok := rs.byClaude[p.AccountID]; !ok {
				rs.byClaude[p.AccountID] = p
			}
		case vault.Codex:
			if _, ok := rs.byCodex[p.AccountID]; !ok {
				rs.byCodex[p.AccountID] = p
			}
		case vault.Antigravity:
			rs.byAGEmail[strings.ToLower(p.Email)] = p
		}
	}
	for _, e := range Timeline() {
		rs.timeline[e.Target] = append(rs.timeline[e.Target], e)
	}
	rs.remotes = state.LoadConfig().Remotes
	rs.deskRoot = filepath.Join(paths.DialHome(), "desktop", "claude") + string(filepath.Separator)
	return rs
}

// normalize maps partial keys (missing org or user) onto stored profiles.
func (rs *resolver) normalize(key, plat string) string {
	if key == "" {
		return ""
	}
	if _, ok := rs.byKey[key]; ok {
		return key
	}
	switch {
	case strings.HasPrefix(key, "claude:"):
		acct, org, _ := strings.Cut(strings.TrimPrefix(key, "claude:"), "/")
		if p, ok := rs.byClaude[acct]; ok && (org == "" || org == p.OrgID) {
			return p.Key()
		}
		return "claude:" + acct + "/" + org
	case strings.HasPrefix(key, "codex:"):
		_, acct, _ := strings.Cut(strings.TrimPrefix(key, "codex:"), "/")
		if p, ok := rs.byCodex[acct]; ok {
			return p.Key()
		}
	case strings.HasPrefix(key, "antigravity:"):
		if p, ok := rs.byAGEmail[strings.TrimPrefix(key, "antigravity:")]; ok {
			return p.Key()
		}
	}
	return key
}

func (rs *resolver) account(fe *FileEntry, plat string, meta SessMeta, f fileRef, ts int64) (string, bool) {
	if k := rs.normalize(fe.Account, plat); k != "" {
		return k, true
	}
	if k := rs.normalize(meta.Account, plat); k != "" {
		return k, true
	}
	if fe.Profile != "" {
		if p, ok := rs.byID[fe.Profile]; ok {
			return p.Key(), true
		}
	}
	if plat == PlatClaude && strings.HasPrefix(fe.CWD, rs.deskRoot) {
		acct := strings.SplitN(strings.TrimPrefix(fe.CWD, rs.deskRoot), string(filepath.Separator), 2)[0]
		if looksUUID(acct) {
			return rs.normalize("claude:"+acct+"/", plat), true
		}
	}
	target := ""
	switch plat {
	case PlatClaude:
		target = "claude"
		if fe.App == "claude-desktop" {
			target = "claude-desktop"
		}
	case PlatCodex:
		target = "codex"
	case PlatAntigravity:
		target = "antigravity"
	}
	if target != "" {
		if k := rs.fromTimeline(plat, target, ts, f.machine, f.remote); k != "" {
			return k, false
		}
	}
	return rs.unattributed(plat), false
}

// unattributed is where usage with no recorded account goes: the account the
// user assigned for that platform, or an "Unattributed" bucket.
func (rs *resolver) unattributed(plat string) string {
	if k := rs.settings.Assign["unknown:"+plat]; k != "" {
		return k
	}
	return "unknown:" + plat
}

// fromTimeline returns the account active on target at ts on that machine.
func (rs *resolver) fromTimeline(plat, target string, ts int64, machine string, rc *RemoteCache) string {
	if ts == 0 {
		return ""
	}
	list := rs.timeline[target]
	if machine != "local" {
		list = nil
		if rc != nil {
			for _, e := range rc.Timeline {
				if e.Target == target {
					list = append(list, e)
				}
			}
		}
	}
	key := ""
	for _, e := range list {
		if e.At.Unix() <= ts {
			key = e.Key
		} else {
			break
		}
	}
	return rs.normalize(key, plat)
}

// machineForHost maps an SSH destination ("user@host") to a configured remote's name.
func (rs *resolver) machineForHost(host, fallback string) string {
	if host == "" || host == "?" {
		if fallback == "local" {
			return "ssh"
		}
		return fallback
	}
	bare := host
	if i := strings.LastIndex(bare, "@"); i >= 0 {
		bare = bare[i+1:]
	}
	bare = strings.Split(bare, ":")[0]
	for _, r := range rs.remotes {
		rb := r.SSH
		if i := strings.LastIndex(rb, "@"); i >= 0 {
			rb = rb[i+1:]
		}
		if r.SSH == host || rb == bare || r.Name == bare {
			return r.Name
		}
	}
	return bare
}

func (rs *resolver) describe(key string) DimAccount {
	a := DimAccount{ID: key}
	plat, rest, _ := strings.Cut(key, ":")
	a.Platform = plat
	if p, ok := rs.byKey[key]; ok {
		a.Known = true
		a.Label = nameOr(p.Email, p.Display())
		a.Alias = p.Label
		a.Email = p.Email
		a.Org = p.OrgName
		a.Plan = p.Plan
		a.ProfileID = p.ID
	}
	switch plat {
	case "unknown":
		a.Platform = rest
		a.Unknown = true
		a.Label = "Unattributed · " + nameOr(platformNames[rest], rest)
	case "claude":
		if !a.Known {
			acct, _, _ := strings.Cut(rest, "/")
			a.Label = "Claude account " + short(acct)
		}
	case "codex":
		if !a.Known {
			_, acct, _ := strings.Cut(rest, "/")
			a.Label = "Codex account " + short(acct)
		}
	case "antigravity":
		if !a.Known {
			a.Label = rest
		}
	case "org":
		a.Label = rest
	}
	if s, ok := rs.settings.Accounts[key]; ok && s.Label != "" {
		a.Label = s.Label
	}
	return a
}

func short(id string) string {
	if len(id) > 8 {
		return id[:8]
	}
	return id
}

// plans returns the subscription periods of an account: the user's own
// history when set, otherwise one open period guessed from the stored plan.
func (rs *resolver) plans(key, firstUse string) []Subscription {
	s := rs.settings.Accounts[key]
	if s.NoPlan {
		return nil
	}
	if len(s.Plans) > 0 {
		var out []Subscription
		for _, p := range s.Plans {
			since := p.Since
			if since == "" {
				since = firstUse
			}
			out = append(out, Subscription{Name: p.Name, Price: p.Price, Currency: nameOr(p.Currency, "USD"), Since: since, Until: p.Until})
		}
		return out
	}
	p, ok := rs.byKey[key]
	if !ok {
		return nil
	}
	plan, ok := DefaultPlan(string(p.Provider), p.Plan, p.Tier)
	if !ok || plan.Price == 0 {
		return nil
	}
	since := firstUse
	if c := p.CreatedAt.Local().Format("2006-01-02"); !p.CreatedAt.IsZero() && (since == "" || c < since) {
		since = c
	}
	return []Subscription{{Name: plan.Name, Price: plan.Price, Currency: plan.Currency, Since: since, Default: true}}
}
