package conceptspace

import (
	"context"
	"fmt"
	"strings"
	"time"
)

// ---- A cookie / consent banner drawn inside the web page ----------------------
//
// On a site's first load a cookie consent banner is part of the page: a bar
// or a box inside the page area holding a notice ("We use cookies to ...")
// and its own Accept / Reject / Allow buttons. It is no dialog of another
// program — nothing to back out of with Escape, and Escape does not close
// it — yet the dialog guard saw a cluster of changed cells and reported
// "a dialog or popup is open on screen that this task did not open and did
// not go away". A person dismisses the banner with its own Reject (or
// Accept) button and goes on with what they asked; so does the guard here,
// and a banner with no consent button read on it is simply ignored: it is
// the page's own bar, not an untouchable dialog.

// cookieNoticeWords are the words of a cookie/consent notice: a box of the
// page that says them is the page's cookie banner, not a dialog.
var cookieNoticeWords = []string{"cookie", "cookies", "consent", "gdpr", "privacy choices", "privacy preferences"}

// cookieRejectWords are the banner's refusing buttons, the person's own
// choice first: only the cookies the site needs.
var cookieRejectWords = []string{"reject all", "reject", "decline all", "decline", "deny", "refuse", "only necessary", "necessary only", "strictly necessary", "essential only", "essential cookies only", "necessary cookies only", "only essential"}

// cookieAcceptWords are the banner's accepting buttons (and its plain ways
// out), used when the banner offers no refusing button.
var cookieAcceptWords = []string{"accept all", "accept all cookies", "accept cookies", "accept", "allow all", "allow cookies", "allow", "i agree", "agree", "got it", "ok", "okay", "close", "dismiss", "understood"}

// cookieBannerAt reports whether a box of changed pixels is a cookie/consent
// banner drawn inside a browser page: the box lies in the page area of a
// browser window and the page's own words in it are a cookie notice. It
// returns the banner's dismissing button — Reject (or Declining) when there
// is one, else Accept/Allow — and ok true; ok false when the box is not such
// a banner.
func (r *Runner) cookieBannerAt(ctx context.Context, obs *Observation, box Rect) (btn *Evidence, ok bool) {
	if obs == nil || r.s == nil || r.s.graph == nil || box.Empty() {
		return nil, false
	}
	// Only a box on the page a browser shows: a dialog of another program
	// (or of the browser itself) is no cookie banner of the page.
	if pageContentCovering(obs, r.s.graph, box).Empty() {
		return nil, false
	}
	if err := r.s.ensureEvidence(ctx, obs, "web.page.button", 0); err != nil && ctx.Err() != nil {
		return nil, false
	}
	inBox := func(e *Evidence) bool {
		if e == nil || e.Rect.Empty() {
			return false
		}
		if cx, cy := e.Rect.Center(); box.Pad(8).ContainsPoint(cx, cy) {
			return true
		}
		return box.Intersection(e.Rect).Area()*10 >= e.Rect.Area()*3
	}
	var notice []string
	var cands []*Evidence
	for _, cid := range []string{"web.page.text-block", "web.page.button", "web.page.link"} {
		for _, e := range obs.Evidence(cid) {
			if !inBox(e) {
				continue
			}
			t := pageElementLabel(e)
			if t == "" {
				continue
			}
			notice = append(notice, t)
			if cid == "web.page.button" || cid == "web.page.link" {
				cands = append(cands, e)
			}
		}
	}
	mentionsCookieNotice := func(texts []string) bool {
		text := strings.ToLower(strings.Join(texts, " "))
		for _, w := range cookieNoticeWords {
			if strings.Contains(text, w) {
				return true
			}
		}
		return false
	}
	if !mentionsCookieNotice(notice) {
		// The banner may be a box the page's own row reader did not reach (a
		// notice box a site draws over the page): the changed box is read on
		// its own, and its words are checked the same way.
		texts, btns := r.boxPageText(obs, box)
		notice = append(notice, texts...)
		cands = append(cands, btns...)
	}
	if !mentionsCookieNotice(notice) {
		return nil, false
	}
	// The button: a refusing one first (the person's own choice), else an
	// accepting one. Among the same kind a button of the page beats a link,
	// and a short caption ("Reject all" over "Reject all and close").
	pick := func(words []string) *Evidence {
		var best *Evidence
		bestScore := -1 << 30
		for _, e := range cands {
			label := normLabelText(pageElementLabel(e))
			if label == "" {
				continue
			}
			score := -1
			for i, w := range words {
				if label == w {
					score = 100 - i
					break
				}
				if wordReadAs(w, label) {
					if s := 60 - i; s > score {
						score = s
					}
				}
			}
			if score < 0 {
				continue
			}
			if e.ConceptID == "web.page.button" {
				score += 10
			}
			if score > bestScore {
				best, bestScore = e, score
			}
		}
		return best
	}
	if b := pick(cookieRejectWords); b != nil {
		return b, true
	}
	if b := pick(cookieAcceptWords); b != nil {
		return b, true
	}
	return nil, true
}

// pageElementLabel is the words written on a page element (its label, else
// the word read, else its row).
func pageElementLabel(e *Evidence) string {
	if e == nil {
		return ""
	}
	for _, k := range []string{"text", "word", "line"} {
		if v := strings.TrimSpace(e.DetailString(k)); v != "" {
			return v
		}
	}
	return ""
}

// dismissCookieBanner is the dialog guard's handling of a cookie banner that
// appeared on the page: its own Reject/Accept button is clicked (a person
// does the same), and the banner is left alone when no consent button reads
// on it. It reports whether the box was such a banner (the guard then does
// not back out of it with Escape and does not stop the task).
func (r *Runner) dismissCookieBanner(ctx context.Context, obs *Observation, box Rect) bool {
	btn, ok := r.cookieBannerAt(ctx, obs, box)
	if !ok {
		return false
	}
	if btn == nil {
		r.event("guard", "web.cookie", "pixel.page-text", fmt.Sprintf("a cookie banner is part of the page at %v with no consent button read on it: ignored (it is the page's own bar, no dialog)", box))
		return true
	}
	cx, cy := btn.Rect.Center()
	label := clipText(pageElementLabel(btn), 60)
	r.event("guard", "web.cookie", "pixel.page-text", fmt.Sprintf("a cookie banner is part of the page at %v: clicking its %q button at (%d,%d) to dismiss it", box, label, cx, cy))
	r.s.Memory().RecordEvent("guard", "web.cookie", "cookie banner", fmt.Sprintf("dismissed the page's cookie banner by clicking %q at (%d,%d)", label, cx, cy), 0)
	if act := r.rawActuator(); act != nil {
		r.lastActionAt = time.Now() // the click is the engine's own action: the screen settling after it is no stranger
		_ = act.Click(ctx, cx, cy)
		sleepCtx(ctx, 500*time.Millisecond)
	}
	return true
}

// boxPageText reads what is written in one box of the page directly: every
// row of the box against the box's own background, and the filled boxes the
// words sit in as the box's buttons. It is the guard's own reading of a
// change on the page that the page's row reader did not reach — a notice box
// a site draws over the page (a cookie banner centred on the paper, with the
// page's own rows far behind it).
func (r *Runner) boxPageText(obs *Observation, box Rect) (texts []string, buttons []*Evidence) {
	if obs == nil || r.s == nil || r.s.graph == nil {
		return nil, nil
	}
	px := &Pixels{obs: obs, prober: "pixel.page-text"}
	box = box.Clamp(obs.W, obs.H)
	if box.W() < 40 || box.H() < 16 {
		return nil, nil
	}
	vocab := r.s.words()
	bg := regionColor(px, box)
	seen := map[Rect]bool{}
	addButton := func(row Rect, fill rgb) bool {
		label := readButtonLabel(px, row, fill, vocab)
		if label == "" || seen[row] {
			return false
		}
		seen[row] = true
		texts = append(texts, label)
		buttons = append(buttons, &Evidence{ConceptID: "web.page.button", Rect: row,
			Details: map[string]any{"text": label, "word": label}})
		return true
	}
	for _, row := range pageBandRows(px, box, bg, vocab) {
		if row.Box {
			addButton(row.Rect, row.BG)
			continue
		}
		// A row that is a row of buttons side by side (a banner's Reject and
		// Accept): cut it into its pieces on the box's background and take
		// each filled box with its label read against its own fill.
		boxes := 0
		for _, sub := range pageBandRowsOn(px, row.Rect, bg, vocab) {
			if sub.Box && addButton(sub.Rect, sub.BG) {
				boxes++
			}
		}
		if boxes > 0 {
			continue
		}
		rd := readLine(px, row.Rect, vocab)
		if t := strings.TrimSpace(rd.Text); t != "" {
			texts = append(texts, t)
		}
		for _, w := range rd.Words {
			wr := wordRect(w)
			if wr.Area() == 0 {
				continue
			}
			if b, fill, ok := buttonAround(px, wr, bg, box); ok {
				addButton(b, fill)
			}
		}
	}
	return texts, buttons
}
