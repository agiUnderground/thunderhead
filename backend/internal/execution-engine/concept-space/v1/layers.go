package conceptspace

import (
	"context"
	"fmt"
	"image"
	"math"
	"sort"
	"strings"
	"time"
)

// A desktop is a stack of layers: the desktop at the bottom, then panels and
// icons, application windows and dialogs, and menus, popups and the cursor
// over everything. The layers are not just a list of rectangles: the visible
// part of each one is what remains after the opaque layers above it are
// subtracted. A dialog with a window in front of its middle therefore has two
// disconnected visible fragments, not one rectangle in the middle of the
// screen.
//
// The model is built from two independent sources:
//   - the X11 window manager's list (geometry, stacking order, transient
//     parents, window types and states), when available;
//   - the probers' pixel evidence (windows, dialogs, menus, panels, icons).
//
// Either source alone is enough. X11 contributes true stacking order and
// hidden windows; pixels contribute what the window manager does not know
// (client-side menus, browser tabs replacing content, an occluded dialog
// reconstructed from its fragments). The model never mutates the screen.

// LayerKind classifies a layer's role in the scene.
type LayerKind string

const (
	LayerDesktop     LayerKind = "desktop"
	LayerPanel       LayerKind = "panel"
	LayerIcon        LayerKind = "icon"
	LayerWindow      LayerKind = "window"
	LayerDialog      LayerKind = "dialog"
	LayerMenu        LayerKind = "menu"
	LayerContextMenu LayerKind = "context-menu"
	LayerWindowMenu  LayerKind = "window-menu"
	LayerPopup       LayerKind = "popup"
	LayerTooltip     LayerKind = "tooltip"
	LayerCursor      LayerKind = "cursor"
)

// Layer is one stackable object on screen. Rect is its full geometric extent;
// VisibleRects is the exact (disjoint) part of Rect not covered by an opaque
// layer above it; VisibleFragments are the connected components of that
// visible part (their bounding boxes). A split layer has two or more
// fragments — e.g. a dialog behind a window crossing its middle.
type Layer struct {
	ID               string    `json:"id"`
	Kind             LayerKind `json:"kind"`
	Role             string    `json:"role,omitempty"` // for menus: context-menu, window-menu, dropdown, menu
	ConceptID        string    `json:"conceptId,omitempty"`
	Rect             Rect      `json:"rect"`
	VisibleRects     []Rect    `json:"visibleRects,omitempty"`
	VisibleFragments []Rect    `json:"visibleFragments,omitempty"`
	VisibleArea      int       `json:"visibleArea"`
	Occlusion        float64   `json:"occlusion"`
	Split            bool      `json:"split"`
	FullyOccluded    bool      `json:"fullyOccluded"`
	Inferred         bool      `json:"inferred,omitempty"`
	Opaque           bool      `json:"opaque"`
	Z                int       `json:"z"`
	StackRank        int       `json:"stackRank,omitempty"`

	ParentID  string   `json:"parentId,omitempty"`
	Covers    []string `json:"covers,omitempty"`
	CoveredBy []string `json:"coveredBy,omitempty"`

	WindowID   uint32  `json:"windowId,omitempty"`
	Title      string  `json:"title,omitempty"`
	Class      string  `json:"class,omitempty"`
	Instance   string  `json:"instance,omitempty"`
	Type       string  `json:"type,omitempty"`
	Source     string  `json:"source,omitempty"`
	Confidence float64 `json:"confidence,omitempty"`

	// Window geometry inside the layer. The working area is what remains
	// below the title bar, menu bar/toolbar and browser chrome.
	ChromeHeight        int     `json:"chromeHeight,omitempty"`
	Chrome              Rect    `json:"chrome,omitempty"`
	WorkingArea         Rect    `json:"workingArea,omitempty"`
	Overlay             bool    `json:"overlay,omitempty"`
	CoversWorkingArea   bool    `json:"coversWorkingArea,omitempty"`
	WorkingAreaCoverage float64 `json:"workingAreaCoverage,omitempty"`

	// Content change is measured against the previous frame: a browser tab
	// switch replaces the working area while the chrome stays put. That is a
	// new content layer inside the same window, not a new window.
	ContentChanged     bool    `json:"contentChanged,omitempty"`
	TabSwitch          bool    `json:"tabSwitch,omitempty"`
	WorkingAreaChanged float64 `json:"workingAreaChanged,omitempty"`
	ChromeChanged      float64 `json:"chromeChanged,omitempty"`

	// Internal build data.
	order    int
	evidence []*Evidence
	concepts []string
	probers  []string
}

// LayerModel is the per-frame stack, sorted bottom to top.
type LayerModel struct {
	W, H   int
	Layers []*Layer
	ByID   map[string]*Layer

	byWindow map[uint32]*Layer
}

// Layers returns the layer model of this observation (built lazily and cached
// until new evidence arrives).
func (o *Observation) Layers() *LayerModel {
	if o == nil || o.W <= 0 || o.H <= 0 {
		return &LayerModel{ByID: map[string]*Layer{}, byWindow: map[uint32]*Layer{}}
	}
	o.layersMu.Lock()
	defer o.layersMu.Unlock()
	seq := o.evidenceSeq()
	if o.layers != nil && o.layersAt == seq {
		return o.layers
	}
	m := buildLayerModel(o, true, 0)
	o.layers, o.layersAt = m, seq
	return m
}

// RefreshLayers builds the layer model, annotates the evidence of this frame
// with layer facts (visibility, fragments, occlusion, overlays) and publishes
// the layer evidence once. It is called after a full observation; probers and
// evaluators can also call Layers() without publishing anything.
func (o *Observation) RefreshLayers(s *Space) *LayerModel {
	if o == nil || o.W <= 0 || o.H <= 0 {
		return &LayerModel{ByID: map[string]*Layer{}, byWindow: map[uint32]*Layer{}}
	}
	o.layersMu.Lock()
	defer o.layersMu.Unlock()
	m := buildLayerModel(o, true, 0)
	o.annotateLayerEvidence(m)
	if !o.layersAnnounced {
		o.layersAnnounced = true
		for _, ev := range o.layerEvidence(m) {
			if ev != nil && ev.Conf > 0 {
				o.Add(ev)
			}
		}
	}
	o.layers, o.layersAt = m, o.evidenceSeq()
	return m
}

func (o *Observation) evidenceSeq() int {
	o.mu.Lock()
	defer o.mu.Unlock()
	return o.seq
}

// ---------- geometry ----------

// subtractRect removes cover from r, splitting r into up to four disjoint
// rectangles.
func subtractRect(r, cover Rect) []Rect {
	if r.Empty() || cover.Empty() || !r.Overlaps(cover) {
		return []Rect{r}
	}
	out := make([]Rect, 0, 4)
	if cover.Y0 > r.Y0 {
		out = append(out, Rect{X0: r.X0, Y0: r.Y0, X1: r.X1, Y1: min(r.Y1, cover.Y0)})
	}
	if cover.Y1 < r.Y1 {
		out = append(out, Rect{X0: r.X0, Y0: max(r.Y0, cover.Y1), X1: r.X1, Y1: r.Y1})
	}
	my0, my1 := max(r.Y0, cover.Y0), min(r.Y1, cover.Y1)
	if my1 > my0 {
		if cover.X0 > r.X0 {
			out = append(out, Rect{X0: r.X0, Y0: my0, X1: min(r.X1, cover.X0), Y1: my1})
		}
		if cover.X1 < r.X1 {
			out = append(out, Rect{X0: max(r.X0, cover.X1), Y0: my0, X1: r.X1, Y1: my1})
		}
	}
	res := out[:0]
	for _, q := range out {
		if q.Area() > 0 {
			res = append(res, q)
		}
	}
	return res
}

// subtractRects removes every cover from r in order, returning disjoint
// visible rectangles.
func subtractRects(r Rect, covers []Rect) []Rect {
	cur := []Rect{r}
	for _, c := range covers {
		if c.Empty() {
			continue
		}
		next := make([]Rect, 0, len(cur)+2)
		for _, q := range cur {
			next = append(next, subtractRect(q, c)...)
		}
		cur = next
		if len(cur) == 0 {
			break
		}
	}
	return cur
}

// rectsTouch reports whether two rectangles share an area or a positive
// length of edge (4-connectivity). Corner-only contact is not connected.
func rectsTouch(a, b Rect) bool {
	if a.Intersection(b).Area() > 0 {
		return true
	}
	if (a.X1 == b.X0 || b.X1 == a.X0) && min(a.Y1, b.Y1) > max(a.Y0, b.Y0) {
		return true
	}
	if (a.Y1 == b.Y0 || b.Y1 == a.Y0) && min(a.X1, b.X1) > max(a.X0, b.X0) {
		return true
	}
	return false
}

// fragmentsOfVisible groups disjoint visible rectangles into connected
// fragments and returns their bounding boxes (largest first).
func fragmentsOfVisible(rects []Rect) []Rect {
	if len(rects) == 0 {
		return nil
	}
	parent := make([]int, len(rects))
	for i := range parent {
		parent[i] = i
	}
	var find func(int) int
	find = func(i int) int {
		for parent[i] != i {
			parent[i] = parent[parent[i]]
			i = parent[i]
		}
		return i
	}
	for i := 0; i < len(rects); i++ {
		for j := i + 1; j < len(rects); j++ {
			if rectsTouch(rects[i], rects[j]) {
				if a, b := find(i), find(j); a != b {
					parent[b] = a
				}
			}
		}
	}
	boxes := map[int]Rect{}
	areas := map[int]int{}
	for i, r := range rects {
		root := find(i)
		b, ok := boxes[root]
		if !ok {
			boxes[root] = r
		} else {
			if r.X0 < b.X0 {
				b.X0 = r.X0
			}
			if r.Y0 < b.Y0 {
				b.Y0 = r.Y0
			}
			if r.X1 > b.X1 {
				b.X1 = r.X1
			}
			if r.Y1 > b.Y1 {
				b.Y1 = r.Y1
			}
			boxes[root] = b
		}
		areas[root] += r.Area()
	}
	out := make([]Rect, 0, len(boxes))
	for root, b := range boxes {
		if areas[root] > 0 {
			out = append(out, b)
		}
	}
	sort.Slice(out, func(i, j int) bool { return out[i].Area() > out[j].Area() })
	return out
}

// ---------- layer model methods ----------

// Find returns a layer by id (nil when absent).
func (m *LayerModel) Find(id string) *Layer {
	if m == nil || m.ByID == nil {
		return nil
	}
	return m.ByID[id]
}

// FindWindow returns the layer of an X11 window id (nil when absent).
func (m *LayerModel) FindWindow(id uint32) *Layer {
	if m == nil || m.byWindow == nil {
		return nil
	}
	return m.byWindow[id]
}

// LayersOfKind returns the layers of one kind, bottom to top.
func (m *LayerModel) LayersOfKind(k LayerKind) []*Layer {
	if m == nil {
		return nil
	}
	var out []*Layer
	for _, l := range m.Layers {
		if l.Kind == k {
			out = append(out, l)
		}
	}
	return out
}

// TopAt returns the topmost layer containing (x,y), or nil.
func (m *LayerModel) TopAt(x, y int) *Layer {
	if m == nil {
		return nil
	}
	for i := len(m.Layers) - 1; i >= 0; i-- {
		if m.Layers[i].Rect.ContainsPoint(x, y) {
			return m.Layers[i]
		}
	}
	return nil
}

// TopOpaqueAt returns the topmost opaque layer containing (x,y), or nil.
func (m *LayerModel) TopOpaqueAt(x, y int) *Layer {
	if m == nil {
		return nil
	}
	for i := len(m.Layers) - 1; i >= 0; i-- {
		l := m.Layers[i]
		if l.Opaque && l.Rect.ContainsPoint(x, y) {
			return l
		}
	}
	return nil
}

// Covering returns the opaque layers above z that overlap r, topmost first.
func (m *LayerModel) Covering(r Rect, aboveZ int) []*Layer {
	if m == nil || r.Empty() {
		return nil
	}
	var out []*Layer
	for i := len(m.Layers) - 1; i >= 0; i-- {
		l := m.Layers[i]
		if l.Kind == LayerDesktop {
			continue // the base surface never occludes anything above it
		}
		if l.Z > aboveZ && l.Opaque && l.Rect.Overlaps(r) {
			out = append(out, l)
		}
	}
	return out
}

// Visibility returns the visible pieces of r when every opaque layer above
// aboveZ is subtracted, and the fraction of r they hide.
func (m *LayerModel) Visibility(r Rect, aboveZ int) ([]Rect, float64) {
	r = r.Clamp(m.W, m.H)
	if r.Empty() {
		return nil, 1
	}
	covers := m.Covering(r, aboveZ)
	rects := make([]Rect, 0, len(covers))
	for _, c := range covers {
		rects = append(rects, c.Rect)
	}
	vis := subtractRects(r, rects)
	area := 0
	for _, v := range vis {
		area += v.Area()
	}
	return vis, clamp01(1 - float64(area)/float64(r.Area()))
}

// VisiblePoint returns a clickable point inside r that is not covered by an
// opaque layer above aboveZ. When prefer is given and visible, it is kept;
// otherwise the centre of the largest visible piece is used.
func (m *LayerModel) VisiblePoint(r Rect, aboveZ int, prefer image.Point, hasPrefer bool) (image.Point, bool) {
	r = r.Clamp(m.W, m.H)
	if r.Empty() {
		return image.Point{}, false
	}
	vis, _ := m.Visibility(r, aboveZ)
	var best Rect
	for _, q := range vis {
		if q.Area() <= 0 {
			continue
		}
		if hasPrefer && q.ContainsPoint(prefer.X, prefer.Y) {
			return prefer, true
		}
		if q.Area() > best.Area() {
			best = q
		}
	}
	if best.Area() <= 0 {
		return image.Point{}, false
	}
	cx, cy := best.Center()
	// Stay off a one-pixel sliver edge when the piece is big enough.
	if best.W() >= 6 {
		cx = max(best.X0+2, min(best.X1-3, cx))
	}
	if best.H() >= 6 {
		cy = max(best.Y0+2, min(best.Y1-3, cy))
	}
	return image.Pt(cx, cy), true
}

// Owner returns the layer an arbitrary rectangle belongs to: an exact layer
// first, else the lowest layer containing its centre (the object the target is
// part of, rather than an overlay covering it), else the desktop.
func (m *LayerModel) Owner(r Rect) *Layer {
	if m == nil || r.Empty() {
		return nil
	}
	var exact, containing *Layer
	bestIoU := 0.0
	for _, l := range m.Layers {
		if l.Kind == LayerDesktop || l.Kind == LayerCursor {
			continue
		}
		if iou := l.Rect.IoU(r); iou > bestIoU && iou >= 0.6 {
			bestIoU = iou
			exact = l
		}
		cx, cy := r.Center()
		if l.Rect.ContainsPoint(cx, cy) {
			if containing == nil || l.Z < containing.Z {
				containing = l
			}
		}
	}
	if exact != nil {
		return exact
	}
	if containing != nil {
		return containing
	}
	for _, l := range m.Layers {
		if l.Kind == LayerDesktop {
			return l
		}
	}
	return nil
}

// OwnerForConcept is Owner with the target concept's kind as a hint. A menu
// entry belongs to the menu it is in, a window button to the window it is on,
// and a dialog to the dialog layer (never to the window covering it).
func (m *LayerModel) OwnerForConcept(r Rect, conceptID string) *Layer {
	if m == nil || r.Empty() {
		return nil
	}
	cid := strings.ToLower(conceptID)
	isMenu := cid == CMenu || cid == "desktop.context-menu" || cid == "desktop.dropdown" || cid == "desktop.applications-menu" || cid == "ui.window-menu" || cid == "desktop.menu-entry" || strings.Contains(cid, "menu") || strings.Contains(cid, "dropdown")
	isIcon := cid == CIcon || strings.Contains(cid, "launcher")
	isPanel := cid == CPanel || cid == "desktop.dock" || strings.Contains(cid, "panel-button") || cid == CApplicationsButton || strings.Contains(cid, "applications-button")
	isDialog := cid == "desktop.dialog"
	isWindow := cid == CWindow || cid == "desktop.window-header" || cid == "desktop.window-content" || cid == "fm.working-area" || strings.Contains(cid, "window-button") || strings.Contains(cid, "window-title") || strings.Contains(cid, "window-border")
	cx, cy := r.Center()
	if isMenu {
		var best *Layer
		for _, l := range m.Layers {
			if l.Kind != LayerMenu && l.Kind != LayerContextMenu && l.Kind != LayerWindowMenu && l.Kind != LayerPopup {
				continue
			}
			if l.Rect.ContainsRect(r) || l.Rect.ContainsPoint(cx, cy) {
				if best == nil || l.Z > best.Z {
					best = l
				}
			}
		}
		if best != nil {
			return best
		}
	} else if isIcon {
		var best *Layer
		for _, l := range m.Layers {
			if l.Kind != LayerIcon {
				continue
			}
			if l.Rect.IoU(r) >= 0.5 || l.Rect.ContainsPoint(cx, cy) {
				if best == nil || l.Rect.IoU(r) > best.Rect.IoU(r) {
					best = l
				}
			}
		}
		if best != nil {
			return best
		}
	} else if isPanel {
		for _, l := range m.Layers {
			if l.Kind == LayerPanel && (l.Rect.ContainsRect(r) || l.Rect.ContainsPoint(cx, cy)) {
				return l
			}
		}
	} else if isDialog || isWindow {
		var best *Layer
		bestScore := 0.0
		for _, l := range m.Layers {
			if isDialog && l.Kind != LayerDialog {
				continue
			}
			if isWindow && l.Kind != LayerWindow && l.Kind != LayerDialog {
				continue
			}
			score := l.Rect.IoU(r)
			if l.Rect.ContainsRect(r) {
				score = math.Max(score, 0.4+0.4*float64(r.Area())/float64(max(1, l.Rect.Area())))
			}
			if score > bestScore {
				bestScore, best = score, l
			}
		}
		if best != nil {
			return best
		}
	} else if cid == "desktop" || cid == "background" {
		for _, l := range m.Layers {
			if l.Kind == LayerDesktop {
				return l
			}
		}
	}
	return m.Owner(r)
}

// OwnerOfInstance returns the layer a recognized instance belongs to: the
// layer its evidence was annotated with when the layer model read the frame
// (the window the text was read from), else the window the manager lists by
// its id, else for a thing read from pixels the topmost window whose pixels
// are at its place (stacked windows share a rectangle: a browser's address bar
// lies in the browser window, not in the terminal under it), else the owner
// of its rectangle for its concept.
func (m *LayerModel) OwnerOfInstance(inst *Instance) *Layer {
	if m == nil || inst == nil {
		return nil
	}
	if inst.Anchor != nil && inst.Anchor.Details != nil {
		if lid, ok := inst.Anchor.Details["layerId"].(string); ok && lid != "" {
			// A pixel layer inferred inside the page (a shape the probers
			// took for a window) lies under the real window and must not
			// own the browser's own chrome: only a real (non-inferred) layer
			// the evidence was read from owns the rectangle.
			if l := m.Find(lid); l != nil && l.Kind != LayerDesktop && !l.Inferred {
				return l
			}
		}
	}
	if wid := x11WindowIDOf(inst); wid != 0 {
		if l := m.FindWindow(wid); l != nil {
			return l
		}
	}
	if !layerOwnedByConcept(inst.ConceptID) {
		cx, cy := inst.Rect.Center()
		if l := m.topWindowAt(cx, cy); l != nil {
			return l
		}
	}
	return m.OwnerForConcept(inst.Rect, inst.ConceptID)
}

// layerOwnedByConcept reports whether a concept names the layer it is part of
// (a window, a dialog, a menu, an icon, a panel): those are matched to their
// own kind of layer by OwnerForConcept. Every other thing (a label, a button,
// a page link, a browser's address bar) lies in whatever window is on top of
// its place.
func layerOwnedByConcept(conceptID string) bool {
	cid := strings.ToLower(conceptID)
	return cid == CMenu || cid == "desktop.context-menu" || cid == "desktop.dropdown" || cid == "desktop.applications-menu" ||
		cid == "ui.window-menu" || cid == "desktop.menu-entry" || strings.Contains(cid, "menu") || strings.Contains(cid, "dropdown") ||
		cid == CIcon || strings.Contains(cid, "launcher") ||
		cid == CPanel || cid == "desktop.dock" || strings.Contains(cid, "panel-button") || cid == CApplicationsButton || strings.Contains(cid, "applications-button") ||
		cid == "desktop.dialog" || cid == CWindow || cid == "desktop.window-header" || cid == "desktop.window-content" || cid == "fm.working-area" ||
		strings.Contains(cid, "window-button") || strings.Contains(cid, "window-title") || strings.Contains(cid, "window-border")
}

// topWindowAt returns the highest window or dialog layer that contains the
// point: the window whose pixels are at that point when windows are stacked.
func (m *LayerModel) topWindowAt(x, y int) *Layer {
	var best *Layer
	for _, l := range m.Layers {
		if l.Kind != LayerWindow && l.Kind != LayerDialog {
			continue
		}
		if l.Rect.ContainsPoint(x, y) && (best == nil || l.Z > best.Z) {
			best = l
		}
	}
	return best
}

// ClickPointFor computes a visible click target inside r, subtracting the
// layers above owner. With owner nil, the rectangle's own layer (if any) is
// used, else every opaque layer counts as above it.
func (m *LayerModel) ClickPointFor(r Rect, owner *Layer, prefer image.Point, hasPrefer bool) (image.Point, bool) {
	aboveZ := -1
	if owner == nil {
		owner = m.Owner(r)
	}
	if owner != nil {
		aboveZ = owner.Z
	}
	return m.VisiblePoint(r, aboveZ, prefer, hasPrefer)
}

// LayerAt returns the layer with the highest IoU >= minIoU for r.
func (m *LayerModel) LayerAt(r Rect, minIoU float64) *Layer {
	if m == nil || r.Empty() {
		return nil
	}
	var best *Layer
	bestScore := minIoU
	for _, l := range m.Layers {
		if l.Kind == LayerDesktop || l.Kind == LayerCursor {
			continue
		}
		score := l.Rect.IoU(r)
		if l.Rect.ContainsRect(r) {
			score = math.Max(score, 0.75*float64(r.Area())/float64(max(1, l.Rect.Area())))
		}
		if score > bestScore {
			bestScore, best = score, l
		}
	}
	return best
}

// Occluders returns the opaque layers above owner that cover part of r.
func (m *LayerModel) Occluders(r Rect, owner *Layer) []*Layer {
	aboveZ := -1
	if owner != nil {
		aboveZ = owner.Z
	}
	return m.Covering(r, aboveZ)
}

// ---------- building ----------

func buildLayerModel(o *Observation, withPrev bool, depth int) *LayerModel {
	m := &LayerModel{W: o.W, H: o.H, ByID: map[string]*Layer{}, byWindow: map[uint32]*Layer{}}
	if o == nil || o.W <= 0 || o.H <= 0 {
		return m
	}
	curDesktop, _ := x11Desktops(o)
	ws := x11WindowsOf(o)

	// 1. The window manager's layers, carrying its true stacking order.
	x11Idx := 0
	for _, w := range ws {
		if w.Minimized || w.Width < 20 || w.Height < 20 {
			continue
		}
		if w.Desktop >= 0 && curDesktop >= 0 && w.Desktop != curDesktop {
			continue // on another virtual desktop
		}
		if !w.OverrideRedirect && w.Class == "" && w.Instance == "" && strings.TrimSpace(w.Title) == "" {
			continue // a WM frame or an unnamed helper, not a visible window
		}
		r := w.rect().Clamp(o.W, o.H)
		if r.Empty() {
			continue
		}
		kind := x11LayerKind(w)
		if kind == LayerDesktop {
			continue // the screen's background is added below
		}
		l := &Layer{
			ID: fmt.Sprintf("x11:%d", w.ID), Kind: kind, ConceptID: layerConceptForKind(kind),
			Rect: r, WindowID: w.ID, Title: w.Title, Class: w.Class, Instance: w.Instance, Type: w.Type,
			StackRank: w.StackRank, Source: "x11", Confidence: 0.95,
			Opaque: !(w.OpacityKnown && w.Opacity < 0.98),
		}
		if kind == LayerPanel && !w.Below {
			// A panel sits above the windows and dialogs on the desktop (a
			// maximized window's work area ends at the panel; the panel is
			// never covered by it). Menus, tooltips and the cursor open above
			// the panel. The panel window manager rect may include a shadow
			// reaching past the work area: cut it to the work area edge so the
			// visible panel band is the layer.
			l.Rect = trimPanelToWorkArea(o, l.Rect)
			l.order = 8500 + x11Idx
		} else if w.StackRank > 0 {
			l.order = 1000 + w.StackRank*10
		} else {
			switch {
			case w.Above:
				l.order = 15000 + x11Idx // always-on-top hint
			case w.Fullscreen:
				l.order = 1500 + x11Idx
			case w.Below:
				l.order = 450 + x11Idx
			default:
				l.order = layerSemanticOrder(kind, x11Idx)
			}
		}
		if w.ID != 0 {
			m.byWindow[w.ID] = l
		}
		addModelLayer(m, l)
		x11Idx++
	}

	// Link the WM prober's evidence to the layers it describes (this gives
	// menu popups their concept/flags before role classification).
	for _, cid := range []string{CWindow, "desktop.dialog", CMenu, "desktop.context-menu", CPanel} {
		for _, e := range o.Evidence(cid) {
			if e.ProberID != "x11.windows" {
				continue
			}
			if xl := x11LayerForEvidence(m, e); xl != nil {
				attachLayerEvidence(xl, e)
			}
		}
	}

	// 2. Pixel-probed objects. They fill what the WM does not list and refine
	// what it does; they never replace an X11 window's geometry.
	for _, pl := range buildPixelLayers(o) {
		if xl := matchX11Layer(m, pl); xl != nil {
			mergePixelLayer(xl, pl)
			continue
		}
		addModelLayer(m, pl)
	}

	// 3. The screen itself, always the bottom layer.
	desktop := &Layer{ID: "screen:desktop", Kind: LayerDesktop, ConceptID: "desktop", Rect: Rect{0, 0, o.W, o.H}, order: -1000, Source: "screen", Confidence: 1, Opaque: true}
	addModelLayer(m, desktop)

	// 4. Parent relationships, window working areas and menu roles.
	m.sortByOrder()
	resolveParents(o, m, ws)
	for _, l := range m.Layers {
		ensureLayerWorkingArea(o, l)
	}
	classifyMenus(o, m)
	// Working area may have changed for menus after parent resolution.
	for _, l := range m.Layers {
		if l.Kind == LayerMenu || l.Kind == LayerContextMenu || l.Kind == LayerWindowMenu || l.Kind == LayerPopup {
			classifyMenuCoverage(o, m, l)
		}
	}

	// 5. Content/tab changes and temporal occlusion compare with the previous
	// frame. Its layer model is built once (without recursing further).
	var prevModel *LayerModel
	if withPrev && depth < 2 {
		if ref := o.Prev(); ref != nil && ref.W == o.W && ref.H == o.H {
			prevModel = buildLayerModel(ref, false, depth+1)
		}
	}
	if ref := o.Prev(); ref != nil && prevModel != nil {
		m.detectContentChanges(o, ref, prevModel)
	}

	// 6. Reconstruct an object split around an occluder from its two visible
	// pixel fragments (pixel-only fallback when X11 geometry is unavailable).
	inferSplitLayers(o, m)

	// 7. Temporal occlusion: a window/dialog that was visible in the previous
	// frame and is now mostly covered by a new top layer still exists; do not
	// confuse being covered with being closed.
	if prevModel != nil {
		inferOccludedFromPrev(o, m, prevModel)
	}

	m.finalize()
	return m
}

func x11LayerKind(w x11Window) LayerKind {
	t := strings.ToLower(w.Type)
	t = strings.TrimPrefix(t, "_net_wm_window_type_")
	switch {
	case strings.Contains(t, "desktop"):
		return LayerDesktop
	case strings.Contains(t, "dock"), strings.Contains(t, "panel"):
		return LayerPanel
	case strings.Contains(t, "tooltip"), strings.Contains(t, "notification"):
		return LayerTooltip
	case strings.Contains(t, "menu"), strings.Contains(t, "popup"), strings.Contains(t, "dropdown"), strings.Contains(t, "combo"):
		// A popup menu is a menu even when it is transient for its panel or
		// its application (KDE's applet popups, a right-click menu).
		return LayerMenu
	case strings.Contains(t, "dialog"), strings.Contains(t, "utility"), w.Modal, w.TransientFor != 0:
		return LayerDialog
	case w.OverrideRedirect:
		return LayerMenu
	default:
		return LayerWindow
	}
}

func layerConceptForKind(k LayerKind) string {
	switch k {
	case LayerDesktop:
		return "desktop"
	case LayerPanel:
		return CPanel
	case LayerIcon:
		return CIcon
	case LayerDialog:
		return "desktop.dialog"
	case LayerMenu, LayerContextMenu, LayerWindowMenu, LayerPopup:
		return CMenu
	case LayerCursor:
		return "desktop.cursor"
	case LayerTooltip:
		return "ui.toast"
	default:
		return CWindow
	}
}

func layerSemanticOrder(k LayerKind, idx int) int {
	base := 500
	switch k {
	case LayerDesktop:
		base = -1000
	case LayerIcon:
		base = 100
	case LayerPanel:
		base = 8500 // a panel is above the windows, below menus/dialogs' overlays
	case LayerWindow:
		base = 500
	case LayerDialog:
		base = 8000
	case LayerMenu, LayerContextMenu, LayerWindowMenu, LayerPopup:
		base = 9000
	case LayerTooltip:
		base = 9500
	case LayerCursor:
		base = 10000
	}
	return base + idx
}

// trimPanelToWorkArea cuts a panel layer to the work area edge: the window
// manager's panel window can include a shadow band reaching into the work
// area (KDE: panel y=1024..1080 with _NET_WORKAREA 0,0,1920,1040); a window
// maximized to the work area must not "cover" the panel band.
func trimPanelToWorkArea(o *Observation, r Rect) Rect {
	wa, ok := x11WorkArea(o)
	if !ok || wa.Empty() || r.Empty() {
		return r
	}
	out := r
	// Bottom panel (its bottom at the screen's bottom): its top is the work
	// area's bottom edge when the rect reaches up past it.
	if out.Y1 >= o.H-2 && out.Y0 < wa.Y1 && wa.Y1 < out.Y1 && out.Y0 >= wa.Y1-60 {
		out.Y0 = wa.Y1
	} else if out.Y0 <= 2 && out.Y1 > wa.Y0 && wa.Y0 > out.Y0 && out.Y1 <= wa.Y0+60 {
		out.Y1 = wa.Y0 // top panel
	} else if out.X1 >= o.W-2 && out.X0 < wa.X1 && wa.X1 < out.X1 && out.X0 >= wa.X1-60 {
		out.X0 = wa.X1 // right panel
	} else if out.X0 <= 2 && out.X1 > wa.X0 && wa.X0 > out.X0 && out.X1 <= wa.X0+60 {
		out.X1 = wa.X0 // left panel
	}
	if out.Empty() {
		return r
	}
	return out
}

func layerKindPriority(k LayerKind) int {
	switch k {
	case LayerDesktop:
		return 0
	case LayerIcon:
		return 1
	case LayerPanel:
		return 2
	case LayerWindow:
		return 3
	case LayerDialog:
		return 4
	case LayerMenu, LayerPopup:
		return 5
	case LayerContextMenu, LayerWindowMenu:
		return 6
	case LayerTooltip:
		return 7
	case LayerCursor:
		return 8
	}
	return 3
}

func layerSpecificity(k LayerKind) int {
	switch k {
	case LayerWindow:
		return 1
	case LayerDialog:
		return 2
	case LayerMenu, LayerPopup:
		return 3
	case LayerContextMenu, LayerWindowMenu:
		return 4
	case LayerPanel:
		return 2
	case LayerIcon:
		return 2
	}
	return 0
}

func layerKindsCompatible(a, b LayerKind) bool {
	if a == b {
		return true
	}
	menu := func(k LayerKind) bool {
		return k == LayerMenu || k == LayerContextMenu || k == LayerWindowMenu || k == LayerPopup
	}
	if menu(a) && menu(b) {
		return true
	}
	win := func(k LayerKind) bool { return k == LayerWindow || k == LayerDialog }
	return win(a) && win(b)
}

func addModelLayer(m *LayerModel, l *Layer) {
	if l == nil || l.ID == "" {
		return
	}
	if old, ok := m.ByID[l.ID]; ok {
		// Same id: merge into the existing layer.
		mergeLayerData(old, l)
		return
	}
	m.ByID[l.ID] = l
	m.Layers = append(m.Layers, l)
}

// x11LayerForEvidence finds the X11 layer whose rectangle matches WM evidence.
func x11LayerForEvidence(m *LayerModel, e *Evidence) *Layer {
	if m == nil || e == nil {
		return nil
	}
	var best *Layer
	bestIoU := 0.0
	for _, l := range m.Layers {
		if l.WindowID == 0 {
			continue
		}
		if iou := l.Rect.IoU(e.Rect); iou > bestIoU && iou >= 0.75 {
			bestIoU, best = iou, l
		}
	}
	return best
}

func mergeLayerData(dst, src *Layer) {
	if src.Confidence > dst.Confidence {
		dst.Confidence = src.Confidence
	}
	dst.evidence = append(dst.evidence, src.evidence...)
	dst.concepts = append(dst.concepts, src.concepts...)
	dst.probers = append(dst.probers, src.probers...)
	if src.Source != "" && dst.Source != src.Source {
		if dst.Source == "x11" && src.Source == "pixels" {
			dst.Source = "x11+pixels"
		} else if dst.Source == "" {
			dst.Source = src.Source
		}
	}
	if layerSpecificity(src.Kind) > layerSpecificity(dst.Kind) && layerKindsCompatible(dst.Kind, src.Kind) {
		dst.Kind = src.Kind
		if src.ConceptID != "" {
			dst.ConceptID = src.ConceptID
		}
	}
	if src.WindowID != 0 {
		dst.WindowID = src.WindowID
	}
}

// buildPixelLayers turns prober evidence into pixel-only layer candidates.
// Menus are gathered first: a window candidate that is exactly a menu must not
// win over the menu, while a menu *inside* a larger window stays its own
// overlay layer.
func buildPixelLayers(o *Observation) []*Layer {
	// Min sizes guard against seeds, glyphs and other small evidence.
	type spec struct {
		concept string
		kind    LayerKind
		minW    int
		minH    int
	}
	specs := []spec{
		{"desktop.context-menu", LayerContextMenu, 40, 24},
		{"desktop.dropdown", LayerMenu, 40, 24},
		{"desktop.applications-menu", LayerMenu, 80, 40},
		{CMenu, LayerMenu, 40, 24},
		{"desktop.dialog", LayerDialog, 80, 50},
		{CWindow, LayerWindow, 80, 50},
		{CPanel, LayerPanel, 80, 12},
		{"desktop.dock", LayerPanel, 40, 40},
		{CIcon, LayerIcon, 16, 16},
		{"desktop.cursor", LayerCursor, 1, 1},
	}
	var out []*Layer
	idx := 0
	for _, sp := range specs {
		for _, e := range o.Evidence(sp.concept) {
			if e == nil || e.Rect.Empty() || e.ProberID == "x11.windows" || e.ProberID == "pixel.layers" {
				continue // WM layers are built above; layer-published evidence is derived, not a new object
			}
			r := e.Rect.Clamp(o.W, o.H)
			if r.W() < sp.minW || r.H() < sp.minH {
				continue
			}
			if sp.concept == CWindow && r.Area() >= o.W*o.H*95/100 {
				continue // the whole screen is the desktop, not a window
			}
			if sp.concept == CPanel && e.DetailBool("partial") {
				continue
			}
			cand := &Layer{
				ID: pixelLayerID(sp.kind, r), Kind: sp.kind, ConceptID: sp.concept, Rect: r,
				order: layerSemanticOrder(sp.kind, idx), Source: "pixels", Confidence: e.Conf,
				Opaque: sp.kind != LayerCursor,
			}
			// A panel item (dock icon) is not a desktop icon.
			if sp.kind == LayerIcon {
				inPanel := false
				for _, pn := range o.Evidence(CPanel) {
					if pn.Rect.Intersection(r).Area()*2 >= r.Area() {
						inPanel = true
						break
					}
				}
				if inPanel {
					continue
				}
			}
			attachLayerEvidence(cand, e)
			merged := false
			for _, l := range out {
				// A window candidate that essentially IS an already-found
				// menu (a popup over the desktop) is the menu, not a window.
				isMenu := func(k LayerKind) bool {
					return k == LayerMenu || k == LayerContextMenu || k == LayerWindowMenu || k == LayerPopup
				}
				isWin := func(k LayerKind) bool { return k == LayerWindow || k == LayerDialog }
				if isMenu(l.Kind) && isWin(cand.Kind) {
					small, big := l.Rect, cand.Rect
					if small.Area() > big.Area() {
						small, big = big, small
					}
					if l.Rect.IoU(cand.Rect) >= 0.45 || (big.ContainsRect(small) && float64(small.Area())/float64(max(1, big.Area())) >= 0.55) {
						attachLayerEvidence(l, e)
						l.Confidence = math.Max(l.Confidence, e.Conf)
						merged = true
						break
					}
				}
				if !layerKindsCompatible(l.Kind, cand.Kind) {
					continue
				}
				// Same object: high overlap, or a menu/window candidate with
				// nearly identical bounds. A menu inside a big window is NOT
				// the same thing (it is an overlay on it).
				same := l.Rect.IoU(cand.Rect) >= 0.45
				if !same && layerKindsCompatible(l.Kind, cand.Kind) && (l.Kind == LayerWindow || l.Kind == LayerDialog) && (cand.Kind == LayerWindow || cand.Kind == LayerDialog) {
					small, big := l.Rect, cand.Rect
					if small.Area() > big.Area() {
						small, big = big, small
					}
					if big.ContainsRect(small) && float64(small.Area())/float64(max(1, big.Area())) >= 0.55 {
						same = true
					}
				}
				if !same {
					continue
				}
				// Prefer the candidate's rect only when its prober is at least
				// as precise as the best one that already placed this layer.
				bestPrec := 0
				for _, p := range l.probers {
					if prec := pixelRectPrecision(p); prec > bestPrec {
						bestPrec = prec
					}
				}
				if prec := pixelRectPrecision(e.ProberID); prec >= bestPrec && (prec > bestPrec || e.Conf >= l.Confidence) {
					l.Rect = r
				}
				if layerSpecificity(cand.Kind) > layerSpecificity(l.Kind) {
					l.Kind = cand.Kind
					l.ConceptID = cand.ConceptID
				}
				attachLayerEvidence(l, e)
				l.Confidence = math.Max(l.Confidence, e.Conf)
				merged = true
				break
			}
			if !merged {
				out = append(out, cand)
				idx++
			} else {
				// Keep semantic orders distinct within each kind after merges.
				idx++
			}
		}
	}
	// Assign orders in semantic tier order now that indices have changed.
	for i, l := range out {
		l.order = layerSemanticOrder(l.Kind, i)
	}
	return out
}

func pixelLayerID(k LayerKind, r Rect) string {
	return fmt.Sprintf("px:%s:%d_%d_%d_%d", k, r.X0, r.Y0, r.X1, r.Y1)
}

func attachLayerEvidence(l *Layer, e *Evidence) {
	if l == nil || e == nil {
		return
	}
	l.evidence = append(l.evidence, e)
	addUniqueString(&l.concepts, e.ConceptID)
	addUniqueString(&l.probers, e.ProberID)
}

func addUniqueString(list *[]string, s string) {
	if s == "" {
		return
	}
	for _, x := range *list {
		if x == s {
			return
		}
	}
	*list = append(*list, s)
}

func pixelRectPrecision(prober string) int {
	switch prober {
	case "x11.windows":
		return 100
	case "pixel.titlebar":
		return 90
	case "pixel.header":
		return 85
	case "pixel.frame":
		return 80
	case "pixel.cover":
		return 70
	case "pixel.desktop-delta":
		return 65
	case "pixel.delta-window":
		return 60
	case "pixel.regions":
		return 50
	case "pixel.popup", "pixel.menu":
		return 85
	case "pixel.desktop-icon":
		return 75
	}
	return 40
}

// matchX11Layer finds the WM layer a pixel-only layer belongs to. Menu overlays
// only match real WM popups: a client-side menu inside a window is its own
// layer above the window, not the window itself.
func matchX11Layer(m *LayerModel, pl *Layer) *Layer {
	if m == nil || pl == nil {
		return nil
	}
	menu := func(k LayerKind) bool {
		return k == LayerMenu || k == LayerContextMenu || k == LayerWindowMenu || k == LayerPopup
	}
	var best *Layer
	bestScore := 0.0
	for _, xl := range m.Layers {
		if xl.Kind == LayerDesktop || xl.Kind == LayerCursor {
			continue
		}
		if menu(pl.Kind) {
			// Only an X11 popup/menu should match a pixel menu; matching the
			// parent window would erase the overlay and its working-area
			// coverage.
			if !menu(xl.Kind) {
				continue
			}
		} else if pl.Kind == LayerWindow || pl.Kind == LayerDialog {
			if xl.Kind != LayerWindow && xl.Kind != LayerDialog {
				// A pixel "window" that is the popup menu the window manager
				// lists (the applications menu reads as a window by the
				// pixels) is that menu, not a window behind it: kept apart it
				// sat under the menu layer and every label inside the menu
				// counted as covered by the menu itself (an unreadable menu).
				if !menu(xl.Kind) || xl.Rect.IoU(pl.Rect) < 0.7 {
					continue
				}
			}
		} else if pl.Kind == LayerPanel {
			if xl.Kind != LayerPanel {
				continue
			}
		} else {
			continue
		}
		score := xl.Rect.IoU(pl.Rect)
		if score < 0.45 {
			small, big := xl.Rect, pl.Rect
			if small.Area() > big.Area() {
				small, big = big, small
			}
			if big.ContainsRect(small) {
				ratio := float64(small.Area()) / float64(max(1, big.Area()))
				if ratio >= 0.55 {
					score = 0.45 + 0.2*ratio
				}
			}
		}
		if score >= 0.45 && score > bestScore {
			bestScore, best = score, xl
		}
	}
	return best
}

func mergePixelLayer(xl, pl *Layer) {
	if xl == nil || pl == nil {
		return
	}
	// The WM's geometry and stack rank win for windows; keep the pixel
	// evidence and let a stronger dialog/menu classification refine it.
	if layerSpecificity(pl.Kind) > layerSpecificity(xl.Kind) && layerKindsCompatible(pl.Kind, xl.Kind) {
		if pl.Kind == LayerDialog && xl.Kind == LayerWindow {
			xl.Kind = LayerDialog
			xl.ConceptID = "desktop.dialog"
		} else if pl.Kind == LayerContextMenu || pl.Kind == LayerWindowMenu {
			xl.Kind = pl.Kind
			xl.ConceptID = pl.ConceptID
		}
	}
	mergeLayerData(xl, pl)
}

func resolveParents(o *Observation, m *LayerModel, ws []x11Window) {
	// Explicit WM transient parents first.
	transient := map[uint32]uint32{}
	for _, w := range ws {
		if w.TransientFor != 0 {
			transient[w.ID] = w.TransientFor
		}
	}
	for _, l := range m.Layers {
		if l.WindowID != 0 {
			if pid := transient[l.WindowID]; pid != 0 {
				if p := m.FindWindow(pid); p != nil && p != l {
					l.ParentID = p.ID
				}
			}
		}
	}
	var desktop *Layer
	for _, l := range m.Layers {
		if l.Kind == LayerDesktop {
			desktop = l
			break
		}
	}
	// Geometric parents for menus and dialogs with no explicit transient.
	for _, l := range m.Layers {
		isMenu := l.Kind == LayerMenu || l.Kind == LayerContextMenu || l.Kind == LayerWindowMenu || l.Kind == LayerPopup
		if !isMenu && l.Kind != LayerDialog {
			continue
		}
		if l.ParentID != "" {
			continue
		}
		var best *Layer
		cx, cy := l.Rect.Center()
		// An X11 popup usually carries the owner app's class; prefer the
		// window of that class over another window that merely contains it.
		if l.Class != "" {
			for _, p := range m.Layers {
				if p == l || (p.Kind != LayerWindow && p.Kind != LayerDialog) || !strings.EqualFold(p.Class, l.Class) {
					continue
				}
				if p.Rect.ContainsPoint(cx, cy) || p.Rect.ContainmentOf(l.Rect) >= 0.5 {
					if best == nil || p.Rect.Area() < best.Rect.Area() {
						best = p
					}
				}
			}
		}
		if best == nil {
			for _, p := range m.Layers {
				if p == l || p.Kind != LayerWindow && p.Kind != LayerDialog && p.Kind != LayerPanel {
					continue
				}
				inside := p.Rect.ContainsPoint(cx, cy) || p.Rect.ContainmentOf(l.Rect) >= 0.5
				if !inside {
					continue
				}
				if best == nil || p.Rect.Area() < best.Rect.Area() {
					best = p
				}
			}
		}
		if best != nil {
			l.ParentID = best.ID
		} else if desktop != nil && isMenu {
			l.ParentID = desktop.ID
		}
	}
}

func classifyMenus(o *Observation, m *LayerModel) {
	for _, l := range m.Layers {
		if l.Kind != LayerMenu && l.Kind != LayerContextMenu && l.Kind != LayerWindowMenu && l.Kind != LayerPopup {
			continue
		}
		l.Overlay = true
		parent := m.Find(l.ParentID)
		isWindowParent := parent != nil && (parent.Kind == LayerWindow || parent.Kind == LayerDialog)
		wasContext := l.Kind == LayerContextMenu || hasConcept(l, "desktop.context-menu")
		// A right-click opens the menu under the pointer (inside it); a menu
		// bar opens its dropdown below the clicked row, so the pointer is
		// above the menu, not in it. Menus in the top third of a window are
		// treated as window menus unless the pointer says otherwise.
		underPointer := o.HasCursor && l.Rect.ContainsPoint(o.CursorX, o.CursorY)
		nearPointer := o.HasCursor && l.Rect.Pad(48).ContainsPoint(o.CursorX, o.CursorY)
		topLimit := 0
		if parent != nil {
			topLimit = parent.Rect.Y0 + max(parent.ChromeHeight+60, parent.Rect.H()*35/100)
		}
		switch {
		case isWindowParent && wasContext:
			l.Kind, l.Role, l.ConceptID = LayerContextMenu, "context-menu", "desktop.context-menu"
		case isWindowParent && underPointer:
			l.Kind, l.Role, l.ConceptID = LayerContextMenu, "context-menu", "desktop.context-menu"
		case isWindowParent && l.Rect.Y0 <= topLimit:
			l.Kind, l.Role, l.ConceptID = LayerWindowMenu, "window-menu", "ui.window-menu"
		case isWindowParent && nearPointer:
			l.Kind, l.Role, l.ConceptID = LayerContextMenu, "context-menu", "desktop.context-menu"
		case isWindowParent:
			l.Kind, l.Role, l.ConceptID = LayerMenu, "dropdown", "desktop.menu"
		case wasContext || (o.HasCursor && l.Rect.Pad(48).ContainsPoint(o.CursorX, o.CursorY)):
			l.Kind, l.Role, l.ConceptID = LayerContextMenu, "context-menu", "desktop.context-menu"
		default:
			l.Kind, l.Role, l.ConceptID = LayerMenu, "menu", "desktop.menu"
		}
	}
}

func classifyMenuCoverage(o *Observation, m *LayerModel, l *Layer) {
	if l == nil || !l.Overlay {
		return
	}
	parent := m.Find(l.ParentID)
	if parent != nil && (parent.Kind == LayerWindow || parent.Kind == LayerDialog) {
		ensureLayerWorkingArea(o, parent)
		wa := parent.WorkingArea
		if wa.Area() > 0 {
			inter := l.Rect.Intersection(wa)
			l.WorkingAreaCoverage = clamp01(float64(inter.Area()) / float64(wa.Area()))
			l.CoversWorkingArea = inter.Area()*50 >= wa.Area()
		}
	}
}

func hasConcept(l *Layer, id string) bool {
	for _, c := range l.concepts {
		if c == id {
			return true
		}
	}
	return false
}

// ensureLayerWorkingArea computes the chrome and working area of a window or
// dialog. The working area is what a menu can cover and where a browser tab
// replaces its page.
func ensureLayerWorkingArea(o *Observation, l *Layer) {
	if l == nil || l.WorkingArea.Area() > 0 || (l.Kind != LayerWindow && l.Kind != LayerDialog) {
		return
	}
	r := l.Rect.Clamp(o.W, o.H)
	if r.W() < 60 || r.H() < 60 {
		l.WorkingArea = r
		l.Chrome = r
		return
	}
	// Title bar: the header prober's strip when it lies at the top of this
	// window, else a conservative default.
	headerH := 0
	for _, h := range o.Evidence("desktop.window-header") {
		hr := h.Rect
		if hr.X0 < r.X0-12 || hr.X1 > r.X1+12 || hr.Y0 < r.Y0-4 || hr.Y0 > r.Y0+36 || hr.Y1 > r.Y0+90 {
			continue
		}
		if d := hr.Y1 - r.Y0; d > headerH {
			headerH = d
		}
	}
	if headerH <= 0 {
		headerH = max(22, min(36, r.H()/12))
	}
	chromeH := headerH
	if isBrowserLayer(l) {
		// Title bar + tab strip + address bar + toolbar/bookmarks.
		chromeH = max(headerH+44, min(130, r.H()/9))
	} else if l.Kind == LayerWindow && r.H() > 180 {
		// Most applications have a menu bar/toolbar below the title bar.
		chromeH = max(headerH+14, min(72, headerH+r.H()/28))
	}
	if l.Kind == LayerDialog {
		chromeH = headerH
	}
	chromeH = min(chromeH, r.H()*2/3)
	chromeH = max(0, chromeH)
	l.ChromeHeight = chromeH
	l.Chrome = Rect{X0: r.X0, Y0: r.Y0, X1: r.X1, Y1: min(r.Y1, r.Y0+chromeH)}
	l.WorkingArea = Rect{X0: r.X0, Y0: min(r.Y1, r.Y0+chromeH), X1: r.X1, Y1: r.Y1}
	// The file manager's own working area is better than the generic guess.
	for _, e := range o.Evidence("fm.working-area") {
		if e.Rect.X0 >= r.X0 && e.Rect.X1 <= r.X1 && e.Rect.Y0 >= r.Y0 && e.Rect.Y1 <= r.Y1 && e.Rect.Area() > l.WorkingArea.Area()/4 {
			l.WorkingArea = e.Rect
			break
		}
	}
}

func isBrowserLayer(l *Layer) bool {
	if l == nil {
		return false
	}
	hay := strings.ToLower(l.ConceptID + " " + l.Title + " " + l.Class + " " + l.Instance)
	for _, name := range []string{"browser", "firefox", "chromium", "chrome", "brave", "epiphany", "webkit", "opera", "vivaldi", "librewolf", "edge"} {
		if strings.Contains(hay, name) {
			return true
		}
	}
	return false
}

func hasTabEvidence(o *Observation, chrome Rect) bool {
	for _, id := range []string{"desktop.tab", "browser.tabs", "browser.tab"} {
		for _, e := range o.Evidence(id) {
			if e.Rect.Intersection(chrome).Area() > 0 {
				return true
			}
		}
	}
	return false
}

// detectContentChanges recognizes a tab switch or page replacement inside a
// window whose chrome and geometry stayed the same.
func (m *LayerModel) detectContentChanges(o *Observation, ref *Observation, refModel *LayerModel) {
	for _, l := range m.Layers {
		if l.Kind != LayerWindow && l.Kind != LayerDialog {
			continue
		}
		if l.WorkingArea.Area() < 4000 {
			continue
		}
		pl := refModel.matchLayer(l)
		if pl == nil || l.Rect.IoU(pl.Rect) < 0.85 {
			continue // new window, moved/resized window
		}
		waChanged := changedFraction(o, ref, l.WorkingArea, 6)
		chromeChanged := changedFraction(o, ref, l.Chrome, 4)
		if waChanged >= 0.30 && chromeChanged <= 0.20 {
			l.ContentChanged = true
			l.WorkingAreaChanged = round(waChanged, 3)
			l.ChromeChanged = round(chromeChanged, 3)
			if isBrowserLayer(l) || hasTabEvidence(o, l.Chrome) || (waChanged >= 0.55 && chromeChanged <= 0.12) {
				l.TabSwitch = true
			}
		}
	}
}

func (m *LayerModel) matchLayer(l *Layer) *Layer {
	if m == nil || l == nil {
		return nil
	}
	for _, x := range m.Layers {
		if l.WindowID != 0 && x.WindowID == l.WindowID {
			return x
		}
	}
	for _, x := range m.Layers {
		if !layerKindsCompatible(x.Kind, l.Kind) {
			continue
		}
		if x.Rect.IoU(l.Rect) >= 0.80 || x.Rect.IoU(l.Rect) >= 0.6 && abs64(x.Rect.X0-l.Rect.X0) <= 8 && abs64(x.Rect.Y0-l.Rect.Y0) <= 8 {
			return x
		}
	}
	return nil
}

func changedFraction(a, b *Observation, r Rect, step int) float64 {
	if a == nil || b == nil || a.W != b.W || a.H != b.H || len(a.Pix) < a.W*a.H || len(b.Pix) < b.W*b.H {
		return 0
	}
	r = r.Clamp(a.W, a.H)
	if r.Area() == 0 {
		return 0
	}
	if step < 2 {
		step = 2
	}
	changed, total := 0, 0
	for y := r.Y0 + step/2; y < r.Y1; y += step {
		for x := r.X0 + step/2; x < r.X1; x += step {
			total++
			if dist(a.Pix[y*a.W+x], b.Pix[y*b.W+x]) > 28 {
				changed++
			}
		}
	}
	if total == 0 {
		return 0
	}
	return float64(changed) / float64(total)
}

func changedFractionRects(a, b *Observation, rects []Rect, step int) float64 {
	if a == nil || b == nil || a.W != b.W || a.H != b.H || len(a.Pix) < a.W*a.H || len(b.Pix) < b.W*b.H {
		return 0
	}
	changed, total := 0, 0
	for _, r := range rects {
		if r.Empty() {
			continue
		}
		r = r.Clamp(a.W, a.H)
		if step < 2 {
			step = 2
		}
		for y := r.Y0 + step/2; y < r.Y1; y += step {
			for x := r.X0 + step/2; x < r.X1; x += step {
				total++
				if dist(a.Pix[y*a.W+x], b.Pix[y*b.W+x]) > 28 {
					changed++
				}
			}
		}
	}
	if total == 0 {
		return 0
	}
	return float64(changed) / float64(total)
}

// inferSplitLayers reconstructs one underlying window/dialog from two pixel
// fragments on opposite sides of an occluder. This is the pixel-only fallback
// for the split-dialog case when X11 geometry is not available.
func inferSplitLayers(o *Observation, m *LayerModel) {
	if m == nil || len(m.Layers) < 3 {
		return
	}
	var base []*Layer
	for _, l := range m.Layers {
		if (l.Kind == LayerWindow || l.Kind == LayerDialog) && l.Source == "pixels" && !l.Inferred {
			base = append(base, l)
		}
	}
	if len(base) < 2 {
		return
	}
	var occluders []*Layer
	for _, l := range m.Layers {
		if l.Kind == LayerWindow || l.Kind == LayerDialog || l.Kind == LayerMenu || l.Kind == LayerContextMenu || l.Kind == LayerWindowMenu || l.Kind == LayerPanel {
			occluders = append(occluders, l)
		}
	}
	used := map[string]bool{}
	added := false
	for _, a := range base {
		if used[a.ID] {
			continue
		}
		for _, b := range base {
			if b == a || used[b.ID] {
				continue
			}
			if a.Kind != b.Kind {
				continue
			}
			if abs64(a.Rect.Y0-b.Rect.Y0) > 8 || abs64(a.Rect.Y1-b.Rect.Y1) > 8 {
				continue
			}
			if a.Rect.H() < 60 || b.Rect.H() < 60 || a.Rect.W() < 20 || b.Rect.W() < 20 {
				continue
			}
			// a is left of b.
			if a.Rect.X1 > b.Rect.X0 {
				continue
			}
			ca, cb := layerRegionColor(o, a.Rect), layerRegionColor(o, b.Rect)
			if dist(ca, cb) > 22 {
				continue
			}
			var occ *Layer
			for _, oc := range occluders {
				if oc == a || oc == b || !oc.Opaque {
					continue
				}
				if abs64(oc.Rect.X0-a.Rect.X1) <= 8 && abs64(oc.Rect.X1-b.Rect.X0) <= 8 &&
					oc.Rect.Y0 <= min(a.Rect.Y0, b.Rect.Y0)+12 && oc.Rect.Y1 >= max(a.Rect.Y1, b.Rect.Y1)-12 &&
					oc.Rect.W() >= 20 {
					occ = oc
					break
				}
			}
			if occ == nil {
				continue
			}
			rect := Rect{X0: a.Rect.X0, Y0: min(a.Rect.Y0, b.Rect.Y0), X1: b.Rect.X1, Y1: max(a.Rect.Y1, b.Rect.Y1)}
			nl := &Layer{
				ID: "inferred:" + pixelLayerID(a.Kind, rect), Kind: a.Kind, ConceptID: a.ConceptID, Rect: rect,
				order: occ.order - 1, Source: "inferred", Confidence: min(a.Confidence, b.Confidence) * 0.8,
				Inferred: true, Opaque: true,
			}
			nl.evidence = append(nl.evidence, a.evidence...)
			nl.evidence = append(nl.evidence, b.evidence...)
			nl.concepts = append(nl.concepts, a.concepts...)
			nl.concepts = append(nl.concepts, b.concepts...)
			nl.probers = append(nl.probers, a.probers...)
			nl.probers = append(nl.probers, b.probers...)
			used[a.ID], used[b.ID] = true, true
			addModelLayer(m, nl)
			added = true
			break
		}
	}
	if added {
		kept := make([]*Layer, 0, len(m.Layers))
		for _, l := range m.Layers {
			if l == nil || used[l.ID] {
				continue
			}
			kept = append(kept, l)
		}
		m.Layers = kept
		m.ByID = make(map[string]*Layer, len(kept))
		for _, l := range kept {
			m.ByID[l.ID] = l
		}
	}
}

func layerRegionColor(o *Observation, r Rect) rgb {
	if o == nil || len(o.Pix) < o.W*o.H {
		return rgb{}
	}
	r = r.Clamp(o.W, o.H)
	if r.Area() == 0 {
		return rgb{}
	}
	const step = 8
	samples := make([]rgb, 0, 64)
	for y := r.Y0 + step/2; y < r.Y1; y += step {
		for x := r.X0 + step/2; x < r.X1; x += step {
			samples = append(samples, o.Pix[y*o.W+x])
		}
	}
	return dominantOf(samples, 24).Color
}

// inferOccludedFromPrev keeps a previously visible window/dialog that is now
// mostly covered by a current top layer. A covered dialog is not a closed
// dialog; its visible fragments are recomputed against the new occluder.
func inferOccludedFromPrev(o *Observation, m *LayerModel, prev *LayerModel) {
	if prev == nil || len(prev.Layers) == 0 {
		return
	}
	ref := o.Prev()
	if ref == nil || ref.W != o.W || ref.H != o.H {
		return
	}
	for _, pl := range prev.Layers {
		if pl.Kind != LayerWindow && pl.Kind != LayerDialog && pl.Kind != LayerIcon && pl.Kind != LayerPanel {
			continue
		}
		if pl.Inferred && pl.Kind != LayerIcon && pl.Kind != LayerPanel {
			continue // one frame of certainty for windows/dialogs, not a self-perpetuating ghost
		}
		if m.matchLayer(pl) != nil {
			continue
		}
		var covers []*Layer
		var rects []Rect
		for _, cl := range m.Layers {
			if !cl.Opaque || (cl.Kind != LayerWindow && cl.Kind != LayerDialog && cl.Kind != LayerMenu && cl.Kind != LayerContextMenu && cl.Kind != LayerWindowMenu && cl.Kind != LayerPanel) {
				continue
			}
			if cl.Rect.Overlaps(pl.Rect) {
				covers = append(covers, cl)
				rects = append(rects, cl.Rect)
			}
		}
		if len(covers) == 0 {
			continue
		}
		vis := subtractRects(pl.Rect, rects)
		visArea := 0
		for _, v := range vis {
			visArea += v.Area()
		}
		covered := 1 - float64(visArea)/float64(max(1, pl.Rect.Area()))
		if covered < 0.25 {
			continue // hardly covered: a real disappearance, not occlusion
		}
		// If some of the object is still visible, it must still look like the
		// same object on the uncovered fragments; otherwise it was closed or
		// replaced rather than merely covered.
		if visArea > 0 {
			visibleChanged := changedFractionRects(ref, o, vis, 6)
			if visibleChanged > 0.38 {
				continue
			}
		}
		minOrder := covers[0].order
		for _, c := range covers[1:] {
			if c.order < minOrder {
				minOrder = c.order
			}
		}
		nl := *pl
		nl.ID = "inferred:" + pl.ID
		nl.Source = "inferred"
		nl.Inferred = true
		nl.Confidence = pl.Confidence * 0.65
		nl.order = minOrder - 1
		nl.evidence = nil
		nl.concepts = append([]string(nil), pl.concepts...)
		nl.probers = append([]string(nil), pl.probers...)
		addModelLayer(m, &nl)
	}
}

// finalize sorts the stack, numbers Z from bottom to top and computes every
// layer's visible region and covering relationships.
func (m *LayerModel) finalize() {
	// Deduplicate by id, keeping the first (X11 layer) when an inference
	// collided with an existing one.
	seen := map[string]bool{}
	layers := m.Layers[:0]
	for _, l := range m.Layers {
		if l == nil || l.ID == "" || seen[l.ID] {
			continue
		}
		seen[l.ID] = true
		layers = append(layers, l)
	}
	m.Layers = layers
	m.ByID = make(map[string]*Layer, len(m.Layers))
	m.byWindow = make(map[uint32]*Layer)
	for _, l := range m.Layers {
		m.ByID[l.ID] = l
		if l.WindowID != 0 {
			m.byWindow[l.WindowID] = l
		}
	}
	m.sortByOrder()
	for i, l := range m.Layers {
		l.Z = i
		l.VisibleRects = nil
		l.VisibleFragments = nil
		l.VisibleArea = 0
		l.Occlusion = 0
		l.Split = false
		l.FullyOccluded = false
		l.Covers = nil
		l.CoveredBy = nil
	}
	// Occluders above each layer, subtracted from its full rectangle.
	for i, l := range m.Layers {
		var covers []Rect
		for j := len(m.Layers) - 1; j > i; j-- {
			up := m.Layers[j]
			if up.Opaque && up.Rect.Overlaps(l.Rect) {
				covers = append(covers, up.Rect)
			}
		}
		vis := subtractRects(l.Rect, covers)
		l.VisibleRects = vis
		area := 0
		for _, v := range vis {
			area += v.Area()
		}
		l.VisibleArea = area
		if a := l.Rect.Area(); a > 0 {
			l.Occlusion = round(clamp01(1-float64(area)/float64(a)), 4)
		}
		l.FullyOccluded = area == 0
		l.VisibleFragments = fragmentsOfVisible(vis)
		l.Split = len(l.VisibleFragments) >= 2
	}
	// Pairwise covering relations (only significant overlaps).
	for i := 0; i < len(m.Layers); i++ {
		lo := m.Layers[i]
		for j := i + 1; j < len(m.Layers); j++ {
			hi := m.Layers[j]
			inter := lo.Rect.Intersection(hi.Rect)
			if inter.Area() <= 0 {
				continue
			}
			if inter.Area()*50 < max(1, lo.Rect.Area()) { // less than 2%: noise
				continue
			}
			if !containsString(hi.Covers, lo.ID) {
				hi.Covers = append(hi.Covers, lo.ID)
			}
			if !containsString(lo.CoveredBy, hi.ID) {
				lo.CoveredBy = append(lo.CoveredBy, hi.ID)
			}
		}
	}
}

func (m *LayerModel) sortByOrder() {
	sort.SliceStable(m.Layers, func(i, j int) bool {
		a, b := m.Layers[i], m.Layers[j]
		if a.order != b.order {
			return a.order < b.order
		}
		if layerKindPriority(a.Kind) != layerKindPriority(b.Kind) {
			return layerKindPriority(a.Kind) < layerKindPriority(b.Kind)
		}
		if a.StackRank != b.StackRank {
			return a.StackRank < b.StackRank
		}
		return a.ID < b.ID
	})
}

// contentOnlyChange reports whether the changed rectangle r is inside an
// already-existing window and the change is a content/tab replacement rather
// than a newly opened window. The window's chrome (title bar, tab strip,
// address bar, toolbar) stayed the same while its working area changed.
func contentOnlyChange(obs, ref *Observation, r Rect) bool {
	if obs == nil || ref == nil || obs.W != ref.W || obs.H != ref.H || r.Empty() {
		return false
	}
	// The smallest X11 window containing r decides: if that window existed in
	// the previous frame, this is a change inside it; if it is new, it is a
	// new window (do not suppress).
	var cur *x11Window
	ws := x11WindowsOf(obs)
	for i := range ws {
		w := &ws[i]
		if !w.app() || w.Minimized || w.Width < 80 || w.Height < 60 {
			continue
		}
		wr := w.rect().Clamp(obs.W, obs.H)
		if !wr.ContainsRect(r) && wr.Intersection(r).Area()*10 < r.Area()*7 {
			continue
		}
		if cur == nil || wr.Area() < cur.rect().Area() {
			cur = w
		}
	}
	refWs := x11WindowsOf(ref)
	if cur != nil {
		same := false
		refIDs := map[uint32]bool{}
		for _, rw := range refWs {
			refIDs[rw.ID] = true
			if rw.ID == cur.ID || (rw.app() && rw.rect().IoU(cur.rect()) >= 0.8) {
				same = true
			}
		}
		if !same {
			return false // a new window appeared over an existing one
		}
		// The changed rectangle is inside a window that already existed. With
		// a WM list, a genuinely new window inside it would be listed with a
		// new id; without one, it would be a resize/content/menu change, not
		// a new window.
		for _, nw := range ws {
			if !nw.app() || nw.Minimized || refIDs[nw.ID] {
				continue
			}
			if nw.rect().Intersection(r).Area()*2 >= r.Area() {
				return false // a new window now overlaps the changed area
			}
		}
		return true
	}
	// No WM list: use static pixel window evidence present in both frames.
	refRects := map[Rect]bool{}
	for _, e := range ref.RawEvidence()[CWindow] {
		if e.ProberID != "pixel.delta-window" && e.ProberID != "pixel.desktop-delta" {
			refRects[e.Rect] = true
		}
	}
	for cid, evs := range obs.RawEvidence() {
		if cid != CWindow {
			continue
		}
		for _, e := range evs {
			if e.ProberID == "pixel.delta-window" || e.ProberID == "pixel.desktop-delta" {
				continue
			}
			if !e.Rect.ContainsRect(r) && e.Rect.Intersection(r).Area()*10 < r.Area()*7 {
				continue
			}
			existed := false
			for rr := range refRects {
				if rr.IoU(e.Rect) >= 0.8 {
					existed = true
					break
				}
			}
			if !existed {
				continue
			}
			l := &Layer{Kind: LayerWindow, Rect: e.Rect}
			ensureLayerWorkingArea(obs, l)
			if l.WorkingArea.Area() == 0 {
				continue
			}
			wa := changedFraction(obs, ref, l.WorkingArea, 5)
			ch := changedFraction(obs, ref, l.Chrome, 4)
			if wa >= 0.30 && ch <= 0.20 {
				return true
			}
		}
	}
	return false
}

// ---------- evidence annotation and publication ----------

// annotateLayerEvidence writes layer facts onto the existing prober evidence
// (window, dialog, menu, header, content, icons) without changing its rect or
// confidence.
func (o *Observation) annotateLayerEvidence(m *LayerModel) {
	if o == nil || m == nil {
		return
	}
	for _, e := range o.AllEvidence() {
		if e == nil || e.Rect.Empty() {
			continue
		}
		l := m.layerForEvidence(e)
		if l == nil {
			continue
		}
		if e.Details == nil {
			e.Details = map[string]any{}
		}
		e.Details["layerId"] = l.ID
		e.Details["layerKind"] = string(l.Kind)
		e.Details["z"] = l.Z
		e.Details["occlusion"] = l.Occlusion
		e.Details["visibleArea"] = l.VisibleArea
		e.Details["visibleFragments"] = len(l.VisibleFragments)
		e.Details["split"] = l.Split
		e.Details["fullyOccluded"] = l.FullyOccluded
		e.Details["opaque"] = l.Opaque
		if l.Overlay {
			e.Details["overlay"] = true
		}
		if l.Role != "" {
			e.Details["layerRole"] = l.Role
		}
		if len(l.CoveredBy) > 0 {
			e.Details["coveredBy"] = l.CoveredBy
		}
		if l.ParentID != "" {
			e.Details["parentLayer"] = l.ParentID
		}
		if l.CoversWorkingArea {
			e.Details["coversWorkingArea"] = true
			e.Details["workingAreaCoverage"] = l.WorkingAreaCoverage
		}
		if l.ContentChanged {
			e.Details["contentChanged"] = true
			e.Details["workingAreaChanged"] = l.WorkingAreaChanged
			e.Details["chromeChanged"] = l.ChromeChanged
		}
		if l.TabSwitch {
			e.Details["tabSwitch"] = true
		}
	}
}

func (m *LayerModel) layerForEvidence(e *Evidence) *Layer {
	if e == nil {
		return nil
	}
	cid := e.ConceptID
	kindOK := func(l *Layer) bool {
		switch cid {
		case CWindow:
			return l.Kind == LayerWindow || l.Kind == LayerDialog
		case "desktop.dialog":
			return l.Kind == LayerDialog
		case CMenu, "desktop.context-menu", "desktop.dropdown", "desktop.applications-menu":
			return l.Kind == LayerMenu || l.Kind == LayerContextMenu || l.Kind == LayerWindowMenu || l.Kind == LayerPopup
		case CPanel, "desktop.dock":
			return l.Kind == LayerPanel
		case CIcon:
			return l.Kind == LayerIcon
		case "desktop.window-header", "desktop.window-content", "desktop.window-button":
			return l.Kind == LayerWindow || l.Kind == LayerDialog
		case "desktop.cursor":
			return l.Kind == LayerCursor
		default:
			return l.Kind != LayerDesktop && l.Kind != LayerCursor
		}
	}
	var best *Layer
	bestScore := 0.0
	for _, l := range m.Layers {
		if !kindOK(l) {
			continue
		}
		score := l.Rect.IoU(e.Rect)
		if l.Rect.ContainsRect(e.Rect) {
			score = math.Max(score, 0.5+0.5*float64(e.Rect.Area())/float64(max(1, l.Rect.Area())))
		}
		if score < 0.35 {
			continue
		}
		// Stacked windows share one rectangle (a maximised browser over the
		// terminals it covers): their scores tie, and the pixels read there
		// are the topmost window's — what the evidence was read from. The
		// layer with the higher z wins a tie, never the first layer listed.
		if best == nil || score > bestScore+1e-9 || (score >= bestScore-1e-9 && l.Z > best.Z) {
			bestScore, best = score, l
		}
	}
	return best
}

// layerEvidence publishes what the layer model understands as concept-space
// evidence: layers, occlusion, visible fragments, overlays and content/tab
// changes. Existing evidence is annotated separately.
func (o *Observation) layerEvidence(m *LayerModel) []*Evidence {
	if m == nil {
		return nil
	}
	at := o.At
	if at.IsZero() {
		at = o.evidenceTime()
	}
	add := func(cid string, conf float64, r Rect, details map[string]any) *Evidence {
		if r.Empty() || conf <= 0 {
			return nil
		}
		return &Evidence{ConceptID: cid, ProberID: "pixel.layers", Conf: round(clamp(conf, 0.05, 0.98), 2), Rect: r.Clamp(o.W, o.H), At: at, Details: details}
	}
	var out []*Evidence
	for _, l := range m.Layers {
		if l.Kind == LayerDesktop && len(m.Layers) > 1 {
			// Keep the desktop layer itself in the model, but do not flood the
			// evidence list with a whole-screen layer on every frame.
			continue
		}
		base := map[string]any{
			"layerId": l.ID, "layerKind": string(l.Kind), "role": l.Role, "z": l.Z,
			"occlusion": l.Occlusion, "visibleArea": l.VisibleArea, "visibleFragments": len(l.VisibleFragments),
			"split": l.Split, "fullyOccluded": l.FullyOccluded, "overlay": l.Overlay,
			"source": l.Source, "opaque": l.Opaque, "parentId": l.ParentID,
			"windowId": l.WindowID, "title": l.Title, "class": l.Class,
			"workingAreaCoverage": l.WorkingAreaCoverage, "contentChanged": l.ContentChanged, "tabSwitch": l.TabSwitch,
		}
		if f := add("ui.layer", l.Confidence, l.Rect, base); f != nil {
			out = append(out, f)
		}
		if l.Occlusion > 0.02 {
			d := copyDetails(base, "coveredBy", l.CoveredBy)
			if f := add("ui.occluded", 0.55+0.4*l.Occlusion, l.Rect, d); f != nil {
				out = append(out, f)
			}
		}
		for i, fr := range l.VisibleFragments {
			if len(l.VisibleFragments) < 2 && !l.FullyOccluded {
				break
			}
			d := copyDetails(base, "fragment", i, "fragments", len(l.VisibleFragments), "of", l.ConceptID)
			if f := add("ui.visible-fragment", l.Confidence, fr, d); f != nil {
				out = append(out, f)
			}
		}
		if l.Overlay {
			d := copyDetails(base, "parentId", l.ParentID, "role", l.Role, "coversWorkingArea", l.CoversWorkingArea, "workingAreaCoverage", l.WorkingAreaCoverage)
			if f := add("ui.overlay", l.Confidence, l.Rect, d); f != nil {
				out = append(out, f)
			}
			if l.Kind == LayerWindowMenu || l.Role == "window-menu" {
				if f := add("ui.window-menu", l.Confidence, l.Rect, d); f != nil {
					out = append(out, f)
				}
			}
			if l.Kind == LayerContextMenu || l.Role == "context-menu" {
				// Annotate as a context menu when the pixel/other probers did
				// not already provide one at this rect.
				exists := false
				for _, e := range o.Evidence("desktop.context-menu") {
					if e.Rect.IoU(l.Rect) >= 0.5 {
						exists = true
						break
					}
				}
				if !exists {
					if f := add("desktop.context-menu", l.Confidence, l.Rect, d); f != nil {
						out = append(out, f)
					}
				}
			}
		}
		if l.ContentChanged || l.TabSwitch {
			d := copyDetails(base, "of", l.ID, "windowId", l.WindowID, "workingAreaChanged", l.WorkingAreaChanged, "chromeChanged", l.ChromeChanged)
			if f := add("desktop.window-content", l.Confidence, l.WorkingArea, d); f != nil {
				out = append(out, f)
			}
			if l.TabSwitch {
				if f := add("ui.tab-content", l.Confidence, l.WorkingArea, d); f != nil {
					out = append(out, f)
				}
			}
		}
		if l.Inferred && (l.Kind == LayerWindow || l.Kind == LayerDialog || l.Kind == LayerIcon || l.Kind == LayerPanel) {
			// Being covered is not being closed: keep the hidden window/dialog
			// (or covered desktop icon/panel) visible to the concept graph as
			// an inferred occluded instance.
			cid := CWindow
			conf := l.Confidence * 0.8
			switch l.Kind {
			case LayerDialog:
				cid = "desktop.dialog"
			case LayerIcon:
				cid = CIcon
			case LayerPanel:
				cid = CPanel
			}
			d := copyDetails(base, "inferred", true, "occluded", true, "visible", l.VisibleArea > 0)
			for i, fr := range l.VisibleFragments {
				d[fmt.Sprintf("fragment%d", i)] = rectDetails(fr)
			}
			if f := add(cid, conf, l.Rect, d); f != nil {
				out = append(out, f)
			}
		}
	}
	return out
}

func (o *Observation) evidenceTime() time.Time {
	return time.Now()
}

// layerProber exposes the layer model to the concept graph: when any layer
// concept (ui.layer, occlusion, overlay, split fragments, tab content) is
// looked for, the current evidence is gathered and the layer facts are
// published once. The model itself is also used directly by the engine for
// click points and verification, without needing this prober.
type layerProber struct{}

func (layerProber) ID() string   { return "pixel.layers" }
func (layerProber) Kind() string { return "pixel" }
func (layerProber) Desc() string {
	return "Builds the z-ordered layer model: which window/dialog/menu covers which, what remains visible (split fragments), working-area coverage and tab-content changes."
}
func (layerProber) Needs() []string { return nil }

func (p layerProber) Probe(ctx context.Context, obs *Observation, _ *Pixels, scope Scope) ([]*Evidence, error) {
	if obs == nil {
		return nil, nil
	}
	if scope.Space != nil {
		for _, cid := range []string{CWindow, "desktop.dialog", CMenu, "desktop.context-menu", CPanel, CIcon} {
			if err := scope.Space.ensureEvidence(ctx, obs, cid, 0); err != nil && ctx.Err() != nil {
				return nil, err
			}
		}
	}
	obs.RefreshLayers(scope.Space)
	return nil, nil
}
