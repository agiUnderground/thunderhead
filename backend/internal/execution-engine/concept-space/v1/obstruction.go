package conceptspace

import (
	"context"
	"fmt"
	"image"
	"strings"
	"time"
)

// ---- Investigating a failed action: an obstruction on the screen ----------
//
// A high-confidence way can fail for a reason that has nothing to do with the
// window itself: something on the screen stands in the way. An open context
// menu (or any popup menu) grabs the pointer and the keyboard, so a click on
// the window's close button only dismisses the menu — the close button never
// sees the click, and even Alt+F4 goes to the menu. A person who sees the
// close button "not work" looks at the screen, notices the menu that is still
// open, gets rid of it, and presses the button again:
//
//	hypothesis (the action should have worked) -> investigate the screen for
//	an unusual thing (an open menu/popup/dialog over the window) -> act on it
//	(dismiss it, verify it is gone) -> try again on the clean screen.
//
// The loop is kept here so any action path can reuse it: a close, a click, a
// drag — anything that failed although its way is a confident one.

// screenObstruction is something on the screen that stands between an action
// and the window it aims at.
type screenObstruction struct {
	kind    string // "menu" | "popup" | "dialog"
	concept string
	rect    Rect
	note    string
}

// screenObstructions investigates a frame for things that would swallow an
// action aimed at a window at target: an open menu or popup anywhere on
// screen (a menu grabs pointer and keyboard, so it takes clicks meant for the
// window's buttons), the window manager's popup windows, and a dialog lying
// over the window. excludeID is the window itself (0 when unknown).
func (r *Runner) screenObstructions(obs *Observation, target Rect, excludeID uint32) []screenObstruction {
	if obs == nil {
		return nil
	}
	var out []screenObstruction
	seen := map[Rect]bool{}
	add := func(o screenObstruction) {
		if o.rect.Empty() || seen[o.rect] {
			return
		}
		seen[o.rect] = true
		out = append(out, o)
	}
	// The frame's own open menus and popups: the pixels' menu evidence and
	// the layer model (context menus, dropdowns, panel popups).
	for _, m := range menuRectsOf(obs) {
		add(screenObstruction{kind: "menu", concept: CMenu, rect: m,
			note: fmt.Sprintf("an open menu at (%d,%d) %dx%d grabs the pointer and the keyboard", m.X0, m.Y0, m.W(), m.H())})
	}
	// A context menu or popup the layer model knows by its kind.
	if lm := obs.Layers(); lm != nil {
		for _, l := range lm.Layers {
			switch l.Kind {
			case LayerMenu, LayerContextMenu, LayerWindowMenu, LayerPopup:
				add(screenObstruction{kind: "menu", concept: CMenu, rect: l.Rect,
					note: fmt.Sprintf("an open %s at (%d,%d) %dx%d grabs the pointer and the keyboard", l.Kind, l.Rect.X0, l.Rect.Y0, l.Rect.W(), l.Rect.H())})
			}
		}
	}
	// Popup windows the window manager lists (a panel's calendar, a
	// tooltip-like surface): a popup is override-redirect or typed popup,
	// utility, menu, combo — never an application window, a panel or the
	// desktop.
	for _, w := range x11WindowsOf(obs) {
		if w.ID == excludeID || w.Minimized || w.app() || !popupLikeWindow(w) {
			continue
		}
		add(screenObstruction{kind: "popup", concept: "desktop.popup", rect: w.rect(),
			note: fmt.Sprintf("a popup window %q at (%d,%d) is open", w.Title, w.X, w.Y)})
	}
	// A dialog lying over the window (not the window's own close-confirmation
	// dialog: that one is answered by its positive button, not dismissed).
	for _, w := range x11WindowsOf(obs) {
		if w.ID == excludeID || !w.app() || w.Minimized || !confirmDialogWindow(w) {
			continue
		}
		rct := w.rect()
		if rct.Overlaps(target) {
			add(screenObstruction{kind: "dialog", concept: "desktop.dialog", rect: rct,
				note: fmt.Sprintf("a dialog %q lies over the window at (%d,%d)", w.Title, rct.X0, rct.Y0)})
		}
	}
	return out
}

// obstructionClickPoint is a point to click to dismiss an open menu: a point
// inside the target window (a person clicks back on the window the menu is
// over) that lies outside the menu; the window's header first, where no
// control is normally hit. When the window is covered by the menu, a point of
// the bare screen outside it is used. ok is false when no such point exists.
func obstructionClickPoint(obs *Observation, menu Rect, target Rect) (image.Point, bool) {
	if obs == nil {
		return image.Point{}, false
	}
	screen := Rect{0, 0, obs.W, obs.H}
	try := func(r Rect) (image.Point, bool) {
		r = r.Intersection(screen)
		if r.W() < 8 || r.H() < 8 {
			return image.Point{}, false
		}
		// A handful of points of the target: the header's left part (away
		// from its buttons), then the middle, then corners.
		cx, cy := r.Center()
		pts := []image.Point{
			{X: r.X0 + min(r.W()/5, 120), Y: r.Y0 + min(14, max(4, r.H()/10))},
			{X: r.X0 + r.W()/2, Y: r.Y0 + min(14, max(4, r.H()/10))},
			{X: cx, Y: cy},
			{X: r.X0 + 12, Y: r.Y0 + 12},
			{X: r.X1 - 12, Y: r.Y0 + 12},
			{X: r.X0 + 12, Y: r.Y1 - 12},
		}
		for _, p := range pts {
			if !menu.ContainsPoint(p.X, p.Y) {
				return p, true
			}
		}
		return image.Point{}, false
	}
	if p, ok := try(target); ok {
		return p, true
	}
	// The target is under the menu: a point of the desktop outside every
	// window and the menu.
	covered := func(p image.Point) bool {
		if menu.ContainsPoint(p.X, p.Y) || target.ContainsPoint(p.X, p.Y) {
			return true
		}
		for _, w := range x11WindowsOf(obs) {
			if w.Minimized || w.Width <= 0 || w.Height <= 0 {
				continue
			}
			if w.rect().ContainsPoint(p.X, p.Y) {
				return true
			}
		}
		return false
	}
	for y := screen.Y0 + 40; y < screen.Y1-20; y += 40 {
		for x := screen.X0 + 40; x < screen.X1-20; x += 40 {
			if p := (image.Point{X: x, Y: y}); !covered(p) {
				return p, true
			}
		}
	}
	return image.Point{}, false
}

// dismissObstruction gets rid of an obstruction the way a person does and
// verifies it is gone: an open menu/popup is clicked away (a click outside it
// — on the window it is over — dismisses it; the click is swallowed by the
// menu and does not reach the window's controls), Escape is tried when the
// click did not, and the frame is read again to confirm. A dialog is not
// dismissed here (its own close button would cancel what it asks): it is
// answered by the caller. It returns whether the obstruction is gone and a
// note for the report.
func (r *Runner) dismissObstruction(ctx context.Context, ob screenObstruction, target Rect) (bool, string) {
	if r.deps.Actuator == nil || ctx.Err() != nil {
		return false, ""
	}
	if ob.kind == "dialog" {
		return false, fmt.Sprintf("the %s is still open over the window", ob.kind)
	}
	obs := r.s.LatestFrame()
	pt, ok := obstructionClickPoint(obs, ob.rect, target)
	if !ok {
		pt = image.Point{X: max(4, ob.rect.X0-30), Y: max(4, ob.rect.Y0-30)}
	}
	r.event("act", ob.concept, "", fmt.Sprintf("dismiss the obstruction: click at (%d,%d), outside the menu at (%d,%d) %dx%d",
		pt.X, pt.Y, ob.rect.X0, ob.rect.Y0, ob.rect.W(), ob.rect.H()))
	_ = r.deps.Actuator.Click(ctx, pt.X, pt.Y)
	sleepCtx(ctx, 180*time.Millisecond)
	gone := func() bool {
		o := r.observe(ctx, true)
		if o == nil {
			return false
		}
		for _, s := range r.screenObstructions(o, target, 0) {
			if s.kind == "menu" && s.rect.IoU(ob.rect) >= 0.4 {
				return false
			}
		}
		return true
	}
	if gone() {
		return true, fmt.Sprintf("an open menu at (%d,%d) was blocking the window: dismissed it (click at (%d,%d)) and the screen is clean again",
			ob.rect.X0, ob.rect.Y0, pt.X, pt.Y)
	}
	// The click did not dismiss it: the graph's own way of closing a menu
	// (Escape) is tried, then the frame is checked once more.
	r.event("act", CMenu, "", "the click did not dismiss the menu: Escape is pressed")
	_ = r.deps.Actuator.TapKey(ctx, "escape", nil)
	sleepCtx(ctx, 200*time.Millisecond)
	if gone() {
		return true, fmt.Sprintf("an open menu at (%d,%d) was blocking the window: dismissed it (Escape) and the screen is clean again", ob.rect.X0, ob.rect.Y0)
	}
	return false, fmt.Sprintf("an open menu at (%d,%d) could not be dismissed", ob.rect.X0, ob.rect.Y0)
}

// clearWindowObstructions is the reusable hypothesis -> investigate -> act ->
// retry step of a failed action on a window: the action did not take although
// its way is a confident one, so the screen is investigated for something
// unusual standing in the way (an open menu or popup grabbing the input, a
// dialog over the window). What can be dismissed is dismissed and verified
// gone; the caller then tries the action again on the clean frame.
//
// It returns true when something was found and cleared (the caller should
// retry), with the notes for the report. When nothing stood in the way (or it
// could not be cleared) it returns false.
func (r *Runner) clearWindowObstructions(ctx context.Context, target Rect, excludeID uint32, why string) (bool, string) {
	if r.deps.Actuator == nil || ctx.Err() != nil {
		return false, ""
	}
	obs := r.observe(ctx, true)
	if obs == nil {
		return false, ""
	}
	obsList := r.screenObstructions(obs, target, excludeID)
	if len(obsList) == 0 {
		return false, ""
	}
	// Hypothesis: the failure is not the way (a high-confidence one) but
	// something on the screen. Investigate it and say what was found.
	r.event("judge", CWindow, "", fmt.Sprintf("%s although the way is a confident one: investigating the screen — %s; hypothesis: it swallows the action, so it is dismissed and the action is tried again", why, obsList[0].note))
	cleared := 0
	var notes []string
	for _, ob := range obsList {
		if ob.kind == "dialog" {
			notes = append(notes, ob.note)
			continue
		}
		ok, note := r.dismissObstruction(ctx, ob, target)
		if note != "" {
			notes = append(notes, note)
		}
		if ok {
			cleared++
		}
	}
	if cleared == 0 {
		return false, strings.Join(notes, "; ")
	}
	r.event("recover", CWindow, "", "the obstruction is gone: the action is tried again on the clean screen")
	return true, strings.Join(notes, "; ")
}
