package conceptspace

import (
	"context"
	"fmt"
	"strings"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// ---- Image editor: a new canvas, a shape drawn on it ----------------------
//
// GIMP's everyday jobs, done the way a person does them at its window: a
// new image is Ctrl+N and then OK in the "Create a New Image" dialog that
// comes up; a rectangle is the rectangle select tool (R) and a drag out on
// the canvas. The generic way loop cannot do either — it looks for an
// instance of the image document before any exists, and its drag moves a
// window by its header — so these two are done here, from the graph's
// knowledge (the means edges of act.create on the image document and of
// act.draw on the shape), and confirmed on the screen.

// imageEditorPrograms lists the programs that show an image document (the
// image editors), the ones with a window of their own first.
func (r *Runner) imageEditorPrograms() []string {
	var out []string
	for _, e := range r.s.graph.In("media.image-document", RelShows) {
		if r.s.graph.IsA(e.From, "program") {
			out = append(out, e.From)
		}
	}
	return out
}

// imageEditorWindow is the largest window of an image editor on screen now,
// with the editor's concept: where the new image is made and drawn.
func (r *Runner) imageEditorWindow(obs *Observation) (x11Window, string, bool) {
	if obs == nil {
		return x11Window{}, "", false
	}
	var best x11Window
	bestID := ""
	for _, p := range r.imageEditorPrograms() {
		for _, w := range r.visibleProgramWindows(obs, p) {
			if strings.Contains(strings.ToLower(w.Title), "welcome to") {
				continue // the editor's welcome screen is not its window
			}
			if w.Width*w.Height > best.Width*best.Height {
				best, bestID = w, p
			}
		}
	}
	return best, bestID, bestID != ""
}

// toolKeyForShape is the key that picks a shape's tool in an image editor:
// the means edge of act.draw written for the shape (GIMP: R is the
// rectangle select tool).
func (r *Runner) toolKeyForShape(shape, editor string) (key string, tool string) {
	for _, e := range r.s.graph.Out("act.draw", RelMeans) {
		if e.To != "act.key" || e.MetaString("scope") != shape {
			continue
		}
		if req := e.MetaString("requires"); req != "" && req != editor && !r.s.graph.IsA(editor, req) {
			continue
		}
		k := e.MetaString("key")
		if k == "" {
			continue
		}
		return k, e.MetaString("tool")
	}
	return "", ""
}

// newImageKey is the key that asks an image editor for a new image (Ctrl+N
// in GIMP): the means edge of act.create written for the image document.
func (r *Runner) newImageKey(editor string) string {
	for _, e := range r.s.graph.Out("act.create", RelMeans) {
		if e.To != "act.key" || e.MetaString("scope") != "media.image-document" {
			continue
		}
		if req := e.MetaString("requires"); req != "" && req != editor && !r.s.graph.IsA(editor, req) {
			continue
		}
		return e.MetaString("key")
	}
	return ""
}

// tapKey presses a key combination ("ctrl+n", "r") in the focused window.
func (r *Runner) tapKey(ctx context.Context, combo string) error {
	keys := strings.Split(strings.ToLower(strings.TrimSpace(combo)), "+")
	if len(keys) == 0 || keys[0] == "" {
		return fmt.Errorf("no key to press")
	}
	var mods []string
	for _, m := range keys[:len(keys)-1] {
		mods = append(mods, strings.TrimSpace(m))
	}
	return r.deps.Actuator.TapKey(ctx, keys[len(keys)-1], mods)
}

// welcomeDialog is an editor's welcome window ("Welcome to GIMP 3.2.2"),
// shown on the first start over the editor's own window.
func welcomeDialog(obs *Observation, editor string) *x11Window {
	if obs == nil {
		return nil
	}
	for _, w := range x11WindowsOf(obs) {
		if w.app() && !w.Minimized && strings.Contains(strings.ToLower(w.Title), "welcome to") {
			ww := w
			return &ww
		}
	}
	return nil
}

// closeWelcomeDialog closes an editor's welcome screen: the dialog is
// focused (its header) and Escape is pressed, the way a person dismisses
// it; it is confirmed gone from the window manager's list.
func (r *Runner) closeWelcomeDialog(ctx context.Context, w x11Window) bool {
	r.event("act", "desktop.dialog", "x11.windows", fmt.Sprintf("the editor's welcome screen (%q) is closed first (Escape)", w.Title))
	r.focusWindow(ctx, w)
	r.lastActionAt = time.Now()
	_ = r.deps.Actuator.TapKey(ctx, "esc", nil)
	deadline := time.Now().Add(4 * time.Second)
	for time.Now().Before(deadline) {
		sleepCtx(ctx, 300*time.Millisecond)
		after := r.observe(ctx, false)
		if welcomeDialog(after, "") == nil {
			return true
		}
	}
	// Escape did not take: its own Close button (the ✕ of its header).
	if obs := r.observe(ctx, false); obs != nil {
		within := Rect{X0: w.X, Y0: w.Y, X1: w.X + w.Width, Y1: w.Y + 40}
		if btn := r.s.findInside(ctx, obs, "desktop.window-button.close", within); btn != nil {
			cx, cy := btn.Rect.Center()
			_ = r.deps.Actuator.Click(ctx, cx, cy)
			sleepCtx(ctx, 600*time.Millisecond)
			return welcomeDialog(r.observe(ctx, false), "") == nil
		}
	}
	return false
}

// imageEditorStep does an image editor's own jobs when the editor is on
// screen: a new image (act.create on the image document) and a shape drawn
// on the canvas (act.draw on a shape). It reports whether it handled the
// request.
func (r *Runner) imageEditorStep(ctx context.Context, res *Resolution, actOn string) (bool, error) {
	if r.deps.Actuator == nil || r.deps.Windows == nil {
		return false, nil
	}
	isDocument := actOn == "media.image-document" || r.s.graph.IsA(actOn, "media.image-document")
	isCanvas := actOn == "media.canvas" || r.s.graph.IsA(actOn, "media.canvas")
	isShape := r.s.graph.IsA(actOn, "geo.dot") || r.s.graph.IsA(actOn, "geo.line") || r.s.graph.IsA(actOn, "geo.rectangle") || r.s.graph.IsA(actOn, "geo.ring") || r.s.graph.IsA(actOn, "geo.triangle")
	shape := actOn
	if res.ActionID == "act.draw" && !isShape && (isCanvas || isDocument) {
		// "draw a rectangle on the canvas": the request names the canvas, the
		// shape is in its words.
		shape = r.shapeInRequest(r.deps.Request)
		if shape == "" {
			return false, nil
		}
		isShape = true
	}
	if !((res.ActionID == "act.create") && (isDocument || isCanvas)) && !(res.ActionID == "act.draw" && isShape) {
		return false, nil
	}
	obs := r.observe(ctx, false)
	win, editor, ok := r.imageEditorWindow(obs)
	openedByStep := false
	if !ok {
		// No image editor is open: one that is installed is opened first, the
		// way a person opens GIMP before making a new image in it.
		opened := false
		for _, p := range r.imageEditorPrograms() {
			if !r.anyCommandInstalled(p) {
				continue
			}
			if cmd := launchPackage(r, p); cmd != "" {
				name := shortName(p)
				if c, ok := r.s.graph.Get(p); ok && c.Name != "" {
					name = c.Name
				}
				r.event("act", p, "", fmt.Sprintf("no %s is open: it is opened first, for the %s", name, res.ActionName))
				if err := r.deps.Actuator.Run(ctx, cmd); err != nil {
					continue
				}
				deadline := time.Now().Add(45 * time.Second)
				for time.Now().Before(deadline) && ctx.Err() == nil {
					sleepCtx(ctx, 500*time.Millisecond)
					if cur := r.observe(ctx, false); cur != nil {
						if _, ep, ok := r.imageEditorWindow(cur); ok {
							editor = ep
							opened = true
							break
						}
					}
				}
				if opened {
					openedByStep = true
					break
				}
			}
		}
		if !opened {
			return false, nil // the generic path reports what is missing
		}
		obs = r.observe(ctx, false)
		win, _, _ = r.imageEditorWindow(obs)
	}
	name := res.ConceptName
	if c, ok := r.s.graph.Get(editor); ok && c.Name != "" {
		name = c.Name
	}
	// The first start's welcome screen lies over the editor's window: a
	// person closes it before going on.
	if wd := welcomeDialog(obs, editor); wd != nil {
		if !r.closeWelcomeDialog(ctx, *wd) {
			return true, r.fail(ctx, fmt.Sprintf("%s's welcome screen could not be closed, so the %s cannot be worked in", name, res.ActionName))
		}
		if obs = r.observe(ctx, false); obs == nil {
			return true, r.cancel(ctx)
		}
		if w2, _, ok := r.imageEditorWindow(obs); ok {
			win = w2
		}
	}
	if openedByStep {
		// Opened by this step: it gets the human-observer stage any opened
		// program gets (its window fills the screen), as "open gimp" would.
		r.maximizeOpenedWindow(ctx, &Resolution{ConceptID: editor, ActOn: editor, ConceptName: name, ActionID: "act.open", Params: map[string]any{}})
		if cur := windowByID(x11WindowsOf(r.observe(ctx, false)), win.ID); cur != nil {
			win = *cur
		}
	}
	if res.ActionID == "act.create" {
		return true, r.newImageIn(ctx, res, win, editor, name)
	}
	return true, r.drawShapeIn(ctx, res, win, editor, name, shape)
}

// shapeInRequest finds the shape a request names ("draw a rectangle on the
// canvas") among the shapes an image editor has a tool for: the shape's own
// names and those of its subkinds (a square is a rectangle).
func (r *Runner) shapeInRequest(request string) string {
	words := strings.FieldsFunc(strings.ToLower(request), func(c rune) bool {
		return !(c >= 'a' && c <= 'z')
	})
	for _, e := range r.s.graph.Out("act.draw", RelMeans) {
		if e.To != "act.key" {
			continue
		}
		shape := e.MetaString("scope")
		if shape == "" {
			continue
		}
		names := []string{}
		if c, ok := r.s.graph.Get(shape); ok {
			names = append(names, strings.ToLower(c.Name))
			for _, a := range c.Aliases {
				names = append(names, strings.ToLower(a))
			}
		}
		for _, sub := range r.s.graph.In(shape, RelIsA) {
			if c, ok := r.s.graph.Get(sub.From); ok {
				names = append(names, strings.ToLower(c.Name))
				for _, a := range c.Aliases {
					names = append(names, strings.ToLower(a))
				}
			}
		}
		for _, n := range names {
			for _, w := range words {
				if n != "" && w == n {
					return shape
				}
			}
		}
	}
	return ""
}

// newImageIn makes a new image in an image editor's window: the editor is
// focused (its header, never its canvas), the new-image key is pressed, the
// dialog that comes up is accepted with Enter (OK is its default button),
// and the new image is confirmed by the editor's window title naming an
// untitled image, or by the dialog having gone.
func (r *Runner) newImageIn(ctx context.Context, res *Resolution, win x11Window, editor, name string) error {
	key := r.newImageKey(editor)
	if key == "" {
		return r.fail(ctx, fmt.Sprintf("the concept space knows no key for a new image in the %s", name))
	}
	before := map[uint32]bool{}
	if obs := r.observe(ctx, false); obs != nil {
		for _, w := range x11WindowsOf(obs) {
			before[w.ID] = true
		}
	}
	r.focusWindow(ctx, win)
	r.lastActionAt = time.Now()
	r.event("act", editor, "", fmt.Sprintf("new image in the %s: %s (File > New) in its window", name, key))
	r.subtask(3, fmt.Sprintf("Create a new image in %s (%s)", name, key), true, nil)
	if err := r.tapKey(ctx, key); err != nil {
		return r.fail(ctx, fmt.Sprintf("the new-image key could not be sent to the %s: %v", name, err))
	}
	// The "Create a New Image" dialog: a new window of the editor (its title
	// names a new image, or it is the editor's transient), looked for for a
	// few seconds. An editor that makes the image at once titles its window
	// after an untitled image instead.
	var dialog *x11Window
	deadline := time.Now().Add(8 * time.Second)
	for time.Now().Before(deadline) && ctx.Err() == nil {
		sleepCtx(ctx, 300*time.Millisecond)
		obs := r.observe(ctx, false)
		if obs == nil {
			continue
		}
		ws := x11WindowsOf(obs)
		for i := range ws {
			w := ws[i]
			if !w.app() || w.Minimized || before[w.ID] || w.ID == win.ID || w.Width < 150 || w.Height < 80 {
				continue
			}
			t := strings.ToLower(w.Title)
			if strings.Contains(t, "new image") || strings.Contains(t, "create") || w.Modal || w.TransientFor == win.ID {
				dialog = &ws[i]
				break
			}
		}
		if dialog != nil || titledUntitled(ws, win.ID) {
			break
		}
	}
	if dialog == nil {
		obs := r.observe(ctx, false)
		if !titledUntitled(x11WindowsOf(obs), win.ID) {
			return r.fail(ctx, fmt.Sprintf("%s did not show its new image dialog after %s", name, key))
		}
		return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: a new canvas is open in %s (%s): %q", r.ep.Request, name, key, winTitle(obs, win.ID)))
	}
	r.event("met", "media.image-document", "x11.windows", fmt.Sprintf("the new image dialog is up (%q)", dialog.Title))
	r.lastActionAt = time.Now()
	_ = r.deps.Actuator.TapKey(ctx, "enter", nil) // OK: the dialog's default button
	// The dialog goes down; the editor's window names the new image.
	deadline = time.Now().Add(10 * time.Second)
	titled := false
	for time.Now().Before(deadline) && ctx.Err() == nil {
		sleepCtx(ctx, 300*time.Millisecond)
		obs := r.observe(ctx, false)
		if obs == nil {
			continue
		}
		if windowByID(x11WindowsOf(obs), dialog.ID) != nil {
			continue
		}
		if cur := windowByID(x11WindowsOf(obs), win.ID); cur != nil {
			win = *cur
		}
		if titled = titledUntitled(x11WindowsOf(obs), win.ID); titled {
			break
		}
	}
	obs := r.observe(ctx, false)
	title := winTitle(obs, win.ID)
	if titled {
		r.event("met", "media.image-document", "x11.windows", fmt.Sprintf("a new image is open in the %s (%q)", name, title))
		return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: a new canvas is open in %s (%s, then OK): %s", r.ep.Request, name, key, title))
	}
	r.event("missed", "media.image-document", "x11.windows", fmt.Sprintf("the new image dialog is gone but the %s window is not titled after an untitled image (%q)", name, title))
	return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: the new image was accepted in %s (%s, then OK); the canvas is its window's — an untitled image could not be confirmed in the window title (%q)", r.ep.Request, name, key, title))
}

// winTitle is a window's title in the window manager's list ("" when it is
// not listed).
func winTitle(obs *Observation, id uint32) string {
	if w := windowByID(x11WindowsOf(obs), id); w != nil {
		return strings.TrimSpace(w.Title)
	}
	return ""
}

// titledUntitled reports whether the window manager lists the window with a
// title naming an untitled image ("[Untitled]-1.0 … – GIMP").
func titledUntitled(ws []x11Window, id uint32) bool {
	w := windowByID(ws, id)
	return w != nil && strings.Contains(strings.ToLower(w.Title), "untitled")
}

func windowByID(ws []x11Window, id uint32) *x11Window {
	if id == 0 {
		return nil
	}
	for i := range ws {
		if ws[i].ID == id && !ws[i].Minimized {
			return &ws[i]
		}
	}
	return nil
}

// canvasRect is where the image lies inside an editor's window: the light
// area (a new image is white) around the window's centre, measured out to
// its edges; the second result says whether such an area was found — else
// the window's central region is given (the toolbox and the docks sit at
// its sides, so the middle is the canvas).
func canvasRect(obs *Observation, win x11Window) (Rect, bool) {
	wr := win.rect()
	central := Rect{X0: wr.X0 + wr.W()/4, Y0: wr.Y0 + wr.H()/5, X1: wr.X0 + 3*wr.W()/4, Y1: wr.Y0 + 4*wr.H()/5}
	if obs == nil || obs.Pix == nil {
		return central, false
	}
	cx, cy := wr.Center()
	cx, cy = max(0, min(obs.W-1, cx)), max(0, min(obs.H-1, cy))
	base := obs.Pix[cy*obs.W+cx]
	if lum(base) < 170 {
		return central, false // not a light canvas under the centre: the central region
	}
	same := func(x, y int) bool {
		if x < wr.X0 || y < wr.Y0 || x >= wr.X1 || y >= wr.Y1 || x < 0 || y < 0 || x >= obs.W || y >= obs.H || x == 0 || y == 0 {
			return false
		}
		return lum(obs.Pix[y*obs.W+x]) >= 170
	}
	x0 := cx
	for x0 > wr.X0 && same(x0-1, cy) {
		x0--
	}
	x1 := cx
	for x1 < wr.X1-1 && same(x1+1, cy) {
		x1++
	}
	y0 := cy
	for y0 > wr.Y0 && same(cx, y0-1) {
		y0--
	}
	y1 := cy
	for y1 < wr.Y1-1 && same(cx, y1+1) {
		y1++
	}
	r := Rect{X0: x0, Y0: y0, X1: x1 + 1, Y1: y1 + 1} // the last light pixel is x1/y1: the rect is half-open
	if r.W() < 120 || r.H() < 90 {
		return central, false
	}
	return r, true
}

// lum is a pixel's brightness.
func lum(c rgb) int {
	return (int(c.R) + int(c.G) + int(c.B)) / 3
}

// drawShapeIn draws a shape on an image editor's canvas: the shape's tool
// is picked (its key), then a rectangle of the shape's proportions is
// dragged out on the canvas; what the drag left along its edges is read
// back (a selection's dashes, a painted line).
func (r *Runner) drawShapeIn(ctx context.Context, res *Resolution, win x11Window, editor, name, shape string) error {
	key, tool := r.toolKeyForShape(shape, editor)
	shapeName := shortName(shape)
	if c, ok := r.s.graph.Get(shape); ok && c.Name != "" {
		shapeName = c.Name
	}
	if key == "" {
		return r.fail(ctx, fmt.Sprintf("the concept space knows no tool for drawing a %s in the %s", shapeName, name))
	}
	if !titledUntitled(x11WindowsOf(r.observe(ctx, false)), win.ID) && !canvasOpen(r.observe(ctx, false), win) {
		r.event("judge", shape, "", fmt.Sprintf("the %s shows no image to draw on: a new image is made first", name))
		if err := r.newImageIn(ctx, res, win, editor, name); err != nil {
			return err
		}
		if cur := windowByID(x11WindowsOf(r.observe(ctx, false)), win.ID); cur != nil {
			win = *cur
			r.focusWindow(ctx, win)
		}
	}
	r.focusWindow(ctx, win)
	r.lastActionAt = time.Now()
	toolName := tool
	if toolName == "" {
		toolName = "tool " + key
	}
	r.event("act", editor, "", fmt.Sprintf("draw a %s in the %s: %s picks the %s, the shape is dragged out on the canvas", shapeName, name, key, toolName))
	r.subtask(3, fmt.Sprintf("Draw a %s on the %s canvas (%s, then a drag)", shapeName, name, key), true, nil)
	if err := r.tapKey(ctx, key); err != nil {
		return r.fail(ctx, fmt.Sprintf("the tool key could not be sent to the %s: %v", name, err))
	}
	sleepCtx(ctx, 400*time.Millisecond)
	obs := r.observe(ctx, false)
	canvas, light := canvasRect(obs, win)
	if !light {
		r.event("explore", editor, "pixel.regions", fmt.Sprintf("no light canvas found in the %s window: the rectangle is dragged in its centre", name))
	}
	// A rectangle a third of the canvas, in its middle.
	gx, gy := canvas.X0+canvas.W()/3, canvas.Y0+canvas.H()/3
	tx, ty := canvas.X0+2*canvas.W()/3, canvas.Y0+2*canvas.H()/3
	if err := r.deps.Actuator.DragTo(ctx, gx, gy, tx, ty); err != nil {
		return r.fail(ctx, fmt.Sprintf("the %s could not be dragged out on the %s canvas: %v", shapeName, name, err))
	}
	sleepCtx(ctx, 500*time.Millisecond)
	r.event("act", editor, "", fmt.Sprintf("dragged the %s out on the canvas: (%d,%d) → (%d,%d) [canvas %v]", shapeName, gx, gy, tx, ty, canvas))
	drawn := Rect{X0: gx, Y0: gy, X1: tx, Y1: ty}
	if after := r.observe(ctx, false); after != nil {
		if share, ok := edgeMarks(after, drawn); ok {
			r.event("met", shape, "pixel.regions", fmt.Sprintf("the %s's outline is on screen along the dragged edges (%.0f%% of the edge differs from the canvas)", shapeName, share*100))
			return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: a %s was dragged out on the %s canvas with the %s (%s), %dx%d at (%d,%d) — its outline is on screen", r.ep.Request, shapeName, name, toolName, key, drawn.W(), drawn.H(), drawn.X0, drawn.Y0))
		}
	}
	return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: a %s was dragged out on the %s canvas with the %s (%s), %dx%d at (%d,%d); its outline could not be confirmed on screen", r.ep.Request, shapeName, name, toolName, key, drawn.W(), drawn.H(), drawn.X0, drawn.Y0))
}

// canvasOpen reports whether the editor's window shows an image: a light
// area (the canvas) fills much of the window's centre.
func canvasOpen(obs *Observation, win x11Window) bool {
	if obs == nil {
		return false
	}
	c, light := canvasRect(obs, win)
	return light && c.W() >= 120 && c.H() >= 90
}

// edgeMarks measures what lies along a rectangle's top and left edges
// against the canvas inside it: the share of edge pixels that differ from
// the canvas colour. A selection's dashes show as a share between a tenth
// and all of it; nothing drawn shows as none.
func edgeMarks(obs *Observation, r Rect) (float64, bool) {
	if obs == nil || obs.Pix == nil || r.W() < 20 || r.H() < 20 {
		return 0, false
	}
	ix, iy := r.Center()
	// The canvas colour: a point a little inside the rectangle.
	ix, iy = max(r.X0+4, min(r.X1-5, ix)), max(r.Y0+4, min(r.Y1-5, iy))
	base := obs.Pix[iy*obs.W+ix]
	differ, total := 0, 0
	count := func(x, y int) {
		if x < 0 || y < 0 || x >= obs.W || y >= obs.H {
			return
		}
		total++
		if dist(obs.Pix[y*obs.W+x], base) > 110 {
			differ++
		}
	}
	// The outline is one pixel wide and may sit a pixel off the drag line:
	// three rows around the top edge, three columns around the left edge.
	for _, dy := range []int{-2, -1, 0, 1, 2} {
		for x := r.X0 + 6; x < r.X1-6; x++ {
			count(x, r.Y0+dy)
		}
	}
	for _, dx := range []int{-2, -1, 0, 1, 2} {
		for y := r.Y0 + 6; y < r.Y1-6; y++ {
			count(r.X0+dx, y)
		}
	}
	if total == 0 {
		return 0, false
	}
	share := float64(differ) / float64(total)
	return share, share >= 0.04
}
