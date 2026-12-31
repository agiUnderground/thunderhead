package conceptspace

import (
	"context"
	"fmt"
	"strings"
	"time"
)

// ---- A crashed browser tab ----------------------------------------------------
//
// A tab can crash while a task runs (the page's process dies): the browser
// replaces the page with its crash page ("Gah. Your tab just crashed.") and a
// Restore This Tab button (Chrome: "Aw, Snap!" with Reload). The crash page is
// recognized by the words it shows — the letter reader names the crash page,
// its message and its buttons — and the engine restores the tab the way a
// person would: click Restore This Tab and wait for the page to come back.
// Without this the engine either acted on an unknown white page or reported
// that the page (the thing it was working on) was no longer there.

// crashPageOn returns the crashed-tab instance identified on the frame and
// the restore button of the crash page, when they are there.
func (r *Runner) crashPageOn(ctx context.Context, obs *Observation) (*Instance, *Instance) {
	if obs == nil || r.s == nil {
		return nil, nil
	}
	ev := r.s.NewEvaluator(obs)
	var page *Instance
	for _, in := range ev.Evaluate(ctx, "browser.crash-page", 4) {
		if in.Identified && !in.Rect.Empty() {
			page = in
			break
		}
	}
	btn := r.s.crashRestoreButton(ctx, ev, obs)
	if page == nil {
		// The crash message alone names the crashed tab ("Gah. Your tab just
		// crashed."), even when the page's own box was not read separately.
		for _, in := range ev.Evaluate(ctx, "browser.tab-crashed", 4) {
			if in.Identified && !in.Rect.Empty() {
				page = in
				break
			}
		}
	}
	if page == nil && btn != nil {
		// The restore button is the crash page's button: the page is there.
		page = btn
	}
	return page, btn
}

// crashRestoreButton finds the Restore This Tab button of a crash page among
// the labels its words name. The explanation line ("Choose Restore This Tab
// to reload the page.") names the same words as the button; the button is the
// label that lies in a button (a desktop.button) — else the one that reads
// like a button's caption (a few words), never a whole sentence.
func (s *Space) crashRestoreButton(ctx context.Context, ev *Evaluator, obs *Observation) *Instance {
	var cands []*Instance
	for _, in := range ev.Evaluate(ctx, "browser.crash-reload-button", 8) {
		if in.Identified && !in.Rect.Empty() {
			cands = append(cands, in)
		}
	}
	if len(cands) == 0 {
		// The words alone name the button: a label read as "Restore This
		// Tab" is the crash page's restore button even when the shape
		// requirement of a button was not confirmed on this frame (a flat,
		// borderless button). Clicking the middle of its label is clicking
		// the button, which is what a person does.
		for _, e := range obs.Evidence("browser.crash-reload-button") {
			if e == nil || e.Rect.Empty() || e.Conf < 0.6 {
				continue
			}
			cands = append(cands, &Instance{ID: "crash-restore", ConceptID: "browser.crash-reload-button", ConceptName: "crash reload button",
				Rect: e.Rect, Anchor: e, Posterior: e.Conf, EvaluatedAt: time.Now()})
		}
	}
	if len(cands) == 0 {
		return nil
	}
	buttons := obs.Evidence("desktop.button")
	inButton := func(in *Instance) bool {
		for _, b := range buttons {
			if b.Rect.ContainsRect(in.Rect) || b.Rect.IoU(in.Rect) >= 0.25 {
				return true
			}
		}
		return false
	}
	words := func(in *Instance) int {
		if in.Anchor == nil {
			return 0
		}
		return len(strings.Fields(in.Anchor.DetailString("text")))
	}
	var best *Instance
	for _, in := range cands {
		if inButton(in) {
			if best == nil || in.Posterior > best.Posterior {
				best = in
			}
		}
	}
	if best != nil {
		return best
	}
	// No button evidence (a flat, borderless button): a button's caption is a
	// few words; a sentence naming the button is not the button.
	for _, in := range cands {
		w := words(in)
		if w > 4 {
			continue
		}
		if best == nil || in.Rect.Area() < best.Rect.Area() || (in.Rect.Area() == best.Rect.Area() && in.Posterior > best.Posterior) {
			best = in
		}
	}
	return best
}

// recoverCrashedTab restores a browser tab that crashed, the way a person
// would: it clicks "Restore This Tab" on the browser's crash page and waits
// for the page to load again. obs is the frame to look at (nil takes a fresh
// full look). It reports whether a crashed tab was seen and restored.
func (r *Runner) recoverCrashedTab(ctx context.Context, obs *Observation) bool {
	if r.deps.Capture == nil || r.deps.Actuator == nil || ctx.Err() != nil {
		return false
	}
	if obs == nil {
		obs = r.observe(ctx, true)
	}
	if obs == nil || ctx.Err() != nil {
		return false
	}
	// The page's text is read by the page text prober normally (the letter
	// reader skips the page). A browser crash page is the exception: its
	// words are read by the letter reader, which names the crash page and
	// its Restore button. The page text says whether this is one.
	if s := r.s; s != nil && !obs.forceLetterPage {
		_ = s.ensureEvidence(ctx, obs, "web.page", 0)
		_ = s.ensureProber(ctx, obs, "pixel.page-text", "web.page.button", "web.page")
		if pageTextIsCrash(obs) {
			obs.forceLetterPage = true
		}
	}
	page, btn := r.crashPageOn(ctx, obs)
	if page == nil {
		return false
	}
	r.event("recover", "browser.crash-page", "pixel.letters", fmt.Sprintf("a browser tab crashed (crash page at %v): restoring it the way a person would", page.Rect))
	r.s.Memory().RecordEvent("recover", "browser.crash-page", "crashed tab", fmt.Sprintf("a browser tab crashed (crash page at %v); clicking Restore This Tab", page.Rect), 0)
	if btn == nil {
		// The restore button was not read as a label (a small or faint
		// button label): the browser's own refresh key reloads a crashed tab.
		r.event("recover", "browser.crash-page", "", "the restore button was not read: reloading the tab with the browser's refresh key")
		if key, mods, ok := r.crashRefreshKey(); ok {
			_ = r.deps.Actuator.TapKey(ctx, key, mods)
		} else {
			return false
		}
	} else {
		cx, cy := btn.Rect.Center()
		r.event("act", "browser.crash-reload-button", "pixel.letters", fmt.Sprintf("click Restore This Tab at (%d,%d)", cx, cy))
		if err := r.deps.Actuator.Click(ctx, cx, cy); err != nil {
			r.event("recover", "browser.crash-page", "", fmt.Sprintf("clicking Restore This Tab failed: %v", err))
			return false
		}
	}
	// The page loads again: the box the crash page was in changes (the page
	// is back). A light look is enough to see the pixels change; the crash
	// page being gone is confirmed by a full look at the end.
	box := page.Rect.Pad(12)
	for tries := 0; tries < 10 && ctx.Err() == nil; tries++ {
		sleepCtx(ctx, 400*time.Millisecond)
		after := r.observe(ctx, false)
		if after == nil {
			break
		}
		if boxChanged(after, obs, box) {
			r.event("recover", "browser.crash-page", "", "the crashed tab is restored: the crash page is gone and the page is back")
			r.s.Memory().RecordEvent("goal-met", "browser.crash-page", "crashed tab", "the crashed tab was restored (Restore This Tab clicked; the crash page is gone)", 0)
			return true
		}
	}
	if after := r.observe(ctx, true); after != nil {
		if p, _ := r.crashPageOn(ctx, after); p == nil {
			r.event("recover", "browser.crash-page", "", "the crash page is gone")
			r.s.Memory().RecordEvent("goal-met", "browser.crash-page", "crashed tab", "the crashed tab was restored (Restore This Tab clicked; the crash page is gone)", 0)
			return true
		}
	}
	r.event("recover", "browser.crash-page", "", "the crash page is still on screen after clicking Restore This Tab")
	r.s.Memory().RecordEvent("goal-missed", "browser.crash-page", "crashed tab", "the crash page is still on screen after clicking Restore This Tab", 0)
	return false
}

// crashRefreshKey is the key that reloads a page: the browser's own refresh
// (the concept space's way to act.refresh on a browser window), F5 otherwise.
func (r *Runner) crashRefreshKey() (string, []string, bool) {
	for _, p := range r.s.Plans("act.refresh", "desktop.web-browser") {
		if p.Primitive != "act.key" {
			continue
		}
		key, _ := p.Params["key"].(string)
		if key == "" {
			continue
		}
		if k, m, ok := normalizeKey(key); ok {
			return k, m, true
		}
	}
	if k, m, ok := normalizeKey("f5"); ok {
		return k, m, true
	}
	return "", nil, false
}

// pageTextIsCrash reports whether the text the page text prober read on the
// browser page is a crashed-tab page ("Gah. Your tab just crashed.", "Aw,
// Snap!", "Restore This Tab").
func pageTextIsCrash(obs *Observation) bool {
	if obs == nil {
		return false
	}
	for _, cid := range []string{"web.page.text-block", "web.page.button", "web.page.link"} {
		for _, e := range obs.Evidence(cid) {
			if e == nil {
				continue
			}
			t := strings.ToLower(e.DetailString("text"))
			if t == "" {
				continue
			}
			if strings.Contains(t, "tab just crashed") || strings.Contains(t, "aw, snap") ||
				strings.Contains(t, "restore this tab") || strings.Contains(t, "tab crashed") {
				return true
			}
		}
	}
	return false
}
