package conceptspace

import (
	"context"
	"encoding/json"
	"image"
	"image/color"
	"strconv"
	"testing"
)

func layerTestX11(ws ...x11Window) string {
	for i := range ws {
		if ws[i].Desktop == 0 {
			ws[i].Desktop = -2
		}
	}
	b, _ := json.Marshal(map[string]any{"windows": ws, "desktop": 0, "desktops": 1})
	return string(b)
}

func layerTestObs(img image.Image, windows string, cursor image.Point) *Observation {
	obs := NewObservation(1, img, nil)
	obs.Windows = windows
	obs.CursorX, obs.CursorY, obs.HasCursor = cursor.X, cursor.Y, true
	return obs
}

func layerByWindow(t *testing.T, m *LayerModel, id uint32) *Layer {
	t.Helper()
	l := m.FindWindow(id)
	if l == nil {
		t.Fatalf("no layer for window %d; layers=%v", id, layerSummary(m))
	}
	return l
}

func layerSummary(m *LayerModel) []string {
	if m == nil {
		return nil
	}
	out := make([]string, 0, len(m.Layers))
	for _, l := range m.Layers {
		out = append(out, l.ID+"("+string(l.Kind)+",z="+strconv.Itoa(l.Z)+")")
	}
	return out
}

func TestLayerGeometryFragments(t *testing.T) {
	r := Rect{300, 200, 900, 600}
	// A window crossing the dialog from top to bottom leaves two pieces.
	occ := Rect{500, 150, 700, 650}
	vis := subtractRects(r, []Rect{occ})
	if len(vis) != 2 {
		t.Fatalf("visible rects = %v, want 2", vis)
	}
	frags := fragmentsOfVisible(vis)
	if len(frags) != 2 {
		t.Fatalf("fragments = %v, want 2", frags)
	}
	area := 0
	for _, v := range vis {
		area += v.Area()
	}
	if area != 160000 {
		t.Fatalf("visible area = %d, want 160000", area)
	}
	if vis[0].X0 != 300 || vis[0].X1 != 500 || vis[1].X0 != 700 || vis[1].X1 != 900 {
		t.Fatalf("fragments are not the left/right wings: %v", vis)
	}

	// An occluder inside the dialog leaves a connected ring, not a split.
	ringVis := subtractRects(r, []Rect{{500, 300, 700, 500}})
	ring := fragmentsOfVisible(ringVis)
	if len(ring) != 1 {
		t.Fatalf("ring fragments = %v, want one connected fragment", ring)
	}
	if area := 240000 - 40000; sumArea(ringVis) != area {
		t.Fatalf("ring visible area = %d, want %d", sumArea(ringVis), area)
	}

	// Fully covered.
	full := subtractRects(r, []Rect{{200, 100, 1000, 700}})
	if len(full) != 0 || len(fragmentsOfVisible(full)) != 0 {
		t.Fatalf("fully covered visible = %v", full)
	}
}

func sumArea(rs []Rect) int {
	n := 0
	for _, r := range rs {
		n += r.Area()
	}
	return n
}

func TestLayerModelSplitDialogFromX11Stacking(t *testing.T) {
	img := newSynthScreen(1920, 1080).img
	wj := layerTestX11(
		x11Window{ID: 10, Title: "Dialog", Class: "app", Type: "dialog", X: 300, Y: 200, Width: 600, Height: 400, StackRank: 1},
		x11Window{ID: 11, Title: "Covering window", Class: "app", Type: "normal", X: 500, Y: 100, Width: 200, Height: 600, StackRank: 2},
	)
	obs := layerTestObs(img, wj, image.Pt(10, 10))
	m := obs.Layers()
	dialog := layerByWindow(t, m, 10)
	cover := layerByWindow(t, m, 11)
	if dialog.Kind != LayerDialog {
		t.Fatalf("dialog kind = %s", dialog.Kind)
	}
	if !dialog.Split || len(dialog.VisibleFragments) != 2 {
		t.Fatalf("dialog should be split into 2 visible parts: split=%v fragments=%v", dialog.Split, dialog.VisibleFragments)
	}
	if dialog.FullyOccluded {
		t.Fatalf("dialog must not be fully occluded")
	}
	if dialog.Occlusion < 0.32 || dialog.Occlusion > 0.35 {
		t.Fatalf("dialog occlusion = %.3f, want ~0.333", dialog.Occlusion)
	}
	if !containsString(dialog.CoveredBy, cover.ID) || !containsString(cover.Covers, dialog.ID) {
		t.Fatalf("covering relation missing: dialog coveredBy=%v cover covers=%v", dialog.CoveredBy, cover.Covers)
	}
	if cover.Z <= dialog.Z {
		t.Fatalf("stacking wrong: dialog z=%d cover z=%d", dialog.Z, cover.Z)
	}

	// The centre of the dialog (and a control in the covered middle) must not
	// be clicked through the covering window.
	center := image.Pt(600, 400)
	if cover.Rect.ContainsPoint(center.X, center.Y) {
		pt, ok := m.ClickPointFor(dialog.Rect, dialog, center, true)
		if !ok {
			t.Fatalf("no clickable point in the split dialog")
		}
		if cover.Rect.ContainsPoint(pt.X, pt.Y) || !dialog.Rect.ContainsPoint(pt.X, pt.Y) {
			t.Fatalf("click point %v is not in a visible dialog wing (cover %v, dialog %v)", pt, cover.Rect, dialog.Rect)
		}
	}
	hiddenButton := Rect{520, 300, 680, 500}
	if pt, ok := m.ClickPointFor(hiddenButton, dialog, image.Pt(600, 400), true); ok {
		t.Fatalf("clicked hidden button at %v", pt)
	}

	// Reversing the stacking order puts the dialog above the window: it is
	// fully visible again.
	wj2 := layerTestX11(
		x11Window{ID: 10, Title: "Dialog", Class: "app", Type: "dialog", X: 300, Y: 200, Width: 600, Height: 400, StackRank: 2},
		x11Window{ID: 11, Title: "Covering window", Class: "app", Type: "normal", X: 500, Y: 100, Width: 200, Height: 600, StackRank: 1},
	)
	obs2 := layerTestObs(img, wj2, image.Pt(10, 10))
	m2 := obs2.Layers()
	d2 := layerByWindow(t, m2, 10)
	if d2.Occlusion != 0 || d2.Split || !d2.Opaque {
		t.Fatalf("dialog above window should be fully visible: occlusion=%.3f split=%v", d2.Occlusion, d2.Split)
	}
	if d2.Z <= layerByWindow(t, m2, 11).Z {
		t.Fatalf("dialog should be above window in stack")
	}

	// A window covering the whole dialog hides it completely, but it still
	// exists in the model.
	wj3 := layerTestX11(
		x11Window{ID: 10, Title: "Dialog", Class: "app", Type: "dialog", X: 300, Y: 200, Width: 600, Height: 400, StackRank: 1},
		x11Window{ID: 11, Title: "Big window", Class: "app", Type: "normal", X: 200, Y: 100, Width: 800, Height: 700, StackRank: 2},
	)
	m3 := layerTestObs(img, wj3, image.Pt(10, 10)).Layers()
	d3 := layerByWindow(t, m3, 10)
	if !d3.FullyOccluded || d3.VisibleArea != 0 || len(d3.VisibleFragments) != 0 {
		t.Fatalf("fully covered dialog: fully=%v area=%d frags=%v", d3.FullyOccluded, d3.VisibleArea, d3.VisibleFragments)
	}
	if pt, ok := m3.ClickPointFor(d3.Rect, d3, image.Pt(600, 400), true); ok {
		t.Fatalf("fully covered dialog got click point %v", pt)
	}
}

func TestLayerWindowMenuCoversWorkingAreaAndContextMenuCoversIcons(t *testing.T) {
	img := newSynthScreen(1920, 1080).withPanel().withWindow(Rect{200, 100, 1200, 900}).img
	wj := layerTestX11(x11Window{ID: 20, Title: "File Manager", Class: "thunar", Type: "normal", X: 200, Y: 100, Width: 1000, Height: 800, StackRank: 1})
	obs := layerTestObs(img, wj, image.Pt(300, 150))
	obs.Add(&Evidence{ConceptID: "desktop.window-header", ProberID: "pixel.header", Conf: 0.9, Rect: Rect{200, 100, 1200, 132}})
	obs.Add(&Evidence{ConceptID: CMenu, ProberID: "pixel.menu", Conf: 0.85, Rect: Rect{250, 200, 550, 600}, Details: map[string]any{"static": true, "lines": 8}})

	m := obs.Layers()
	win := layerByWindow(t, m, 20)
	if win.WorkingArea.Y0 < 150 || win.WorkingArea.Y1 != 900 {
		t.Fatalf("working area = %v, want below chrome to window bottom", win.WorkingArea)
	}
	menu := m.LayerAt(Rect{250, 200, 550, 600}, 0.5)
	if menu == nil {
		t.Fatalf("menu layer not found; layers=%v", layerSummary(m))
	}
	if menu.Kind != LayerWindowMenu || menu.Role != "window-menu" {
		t.Fatalf("menu kind=%s role=%s, want window-menu", menu.Kind, menu.Role)
	}
	if menu.ParentID != win.ID || !menu.Overlay {
		t.Fatalf("menu parent=%q overlay=%v, want %s", menu.ParentID, menu.Overlay, win.ID)
	}
	if !menu.CoversWorkingArea || menu.WorkingAreaCoverage < 0.15 {
		t.Fatalf("menu should cover working area: covers=%v coverage=%.3f", menu.CoversWorkingArea, menu.WorkingAreaCoverage)
	}
	// A right-click point under the menu must move to a visible part of the
	// working area, not click the menu.
	pt, ok := m.ClickPointFor(win.WorkingArea, win, image.Pt(400, 400), true)
	if !ok {
		t.Fatalf("no visible point in working area")
	}
	if menu.Rect.ContainsPoint(pt.X, pt.Y) || !win.WorkingArea.ContainsPoint(pt.X, pt.Y) {
		t.Fatalf("working-area click point %v landed under the menu %v", pt, menu.Rect)
	}

	// Context menu over desktop icons.
	obs2 := layerTestObs(newSynthScreen(1920, 1080).img, "", image.Pt(140, 140))
	obs2.Add(&Evidence{ConceptID: CIcon, ProberID: "pixel.desktop-icon", Conf: 0.8, Rect: Rect{100, 220, 148, 268}})
	obs2.Add(&Evidence{ConceptID: CIcon, ProberID: "pixel.desktop-icon", Conf: 0.8, Rect: Rect{150, 200, 190, 240}}) // fully under menu
	obs2.Add(&Evidence{ConceptID: "desktop.context-menu", ProberID: "pixel.menu", Conf: 0.9, Rect: Rect{140, 140, 400, 500}})
	m2 := obs2.Layers()
	ctx := m2.LayerAt(Rect{140, 140, 400, 500}, 0.5)
	if ctx == nil || ctx.Kind != LayerContextMenu || ctx.Role != "context-menu" {
		t.Fatalf("context menu layer = %+v", ctx)
	}
	icons := m2.LayersOfKind(LayerIcon)
	if len(icons) != 2 {
		t.Fatalf("icons = %v", layerSummary(m2))
	}
	for _, ic := range icons {
		if !containsString(ctx.Covers, ic.ID) {
			t.Fatalf("context menu should cover icon %s: covers=%v", ic.ID, ctx.Covers)
		}
		if ic.Rect.X0 == 150 {
			if !ic.FullyOccluded || ic.VisibleArea != 0 {
				t.Fatalf("icon under menu should be fully occluded: %+v", ic)
			}
			if _, ok := m2.ClickPointFor(ic.Rect, ic, image.Point{}, false); ok {
				t.Fatalf("fully covered icon got a click point")
			}
		} else if ic.VisibleArea == 0 {
			t.Fatalf("partially covered icon should keep a visible part: %+v", ic)
		}
	}
}

func TestLayerBrowserTabSwitchReplacesWorkingAreaOnly(t *testing.T) {
	win := Rect{200, 100, 1400, 900}
	ref := newSynthScreen(1920, 1080).withPanel().withWindow(win)
	cur := newSynthScreen(1920, 1080).withPanel().withWindow(win)
	// Same chrome (top 90px), completely different page body.
	fill(ref.img, Rect{210, 200, 1390, 890}, color.RGBA{30, 60, 150, 255})
	fill(cur.img, Rect{210, 200, 1390, 890}, color.RGBA{40, 150, 70, 255})
	for i := 0; i < 8; i++ {
		y := 260 + i*60
		fill(ref.img, Rect{260, y, 900, y + 18}, color.RGBA{220, 220, 240, 255})
		fill(cur.img, Rect{300, y, 1100, y + 18}, color.RGBA{230, 240, 200, 255})
	}
	wj := layerTestX11(x11Window{ID: 30, Title: "Mozilla Firefox", Class: "firefox", Type: "normal", X: 200, Y: 100, Width: 1200, Height: 800, StackRank: 1})
	refObs := layerTestObs(ref.img, wj, image.Pt(10, 10))
	curObs := NewObservation(2, cur.img, refObs)
	curObs.Windows = wj
	curObs.CursorX, curObs.CursorY, curObs.HasCursor = 10, 10, true
	m := curObs.Layers()
	winLayer := layerByWindow(t, m, 30)
	if !winLayer.ContentChanged || !winLayer.TabSwitch {
		t.Fatalf("tab switch not detected: content=%v tab=%v wa=%.3f chrome=%.3f", winLayer.ContentChanged, winLayer.TabSwitch, winLayer.WorkingAreaChanged, winLayer.ChromeChanged)
	}
	if winLayer.WorkingAreaChanged < 0.5 || winLayer.ChromeChanged > 0.12 {
		t.Fatalf("change stats: working=%.3f chrome=%.3f", winLayer.WorkingAreaChanged, winLayer.ChromeChanged)
	}
	if n := len(m.LayersOfKind(LayerWindow)); n != 1 {
		t.Fatalf("tab switch created extra window layers: %v", layerSummary(m))
	}
}

func TestLayerPixelSplitInferenceAroundOccluder(t *testing.T) {
	img := newSynthScreen(1920, 1080).img
	// Two same-colored visible wings of a dialog behind a central window.
	fill(img, Rect{300, 200, 500, 600}, color.RGBA{210, 220, 235, 255})
	fill(img, Rect{700, 200, 900, 600}, color.RGBA{210, 220, 235, 255})
	fill(img, Rect{500, 150, 700, 650}, color.RGBA{90, 120, 160, 255})
	obs := layerTestObs(img, "", image.Pt(10, 10))
	obs.Add(&Evidence{ConceptID: CWindow, ProberID: "pixel.frame", Conf: 0.65, Rect: Rect{300, 200, 500, 600}})
	obs.Add(&Evidence{ConceptID: CWindow, ProberID: "pixel.frame", Conf: 0.65, Rect: Rect{700, 200, 900, 600}})
	obs.Add(&Evidence{ConceptID: CWindow, ProberID: "pixel.frame", Conf: 0.8, Rect: Rect{500, 150, 700, 650}})
	m := obs.Layers()
	var inferred *Layer
	for _, l := range m.Layers {
		if l.Inferred && l.Rect == (Rect{300, 200, 900, 600}) {
			inferred = l
		}
	}
	if inferred == nil {
		t.Fatalf("split object was not reconstructed; layers=%v", layerSummary(m))
	}
	if !inferred.Split || len(inferred.VisibleFragments) != 2 || inferred.FullyOccluded {
		t.Fatalf("inferred split layer = %+v", inferred)
	}
	if inferred.Occlusion < 0.30 || inferred.Occlusion > 0.40 {
		t.Fatalf("inferred occlusion = %.3f, want ~0.333", inferred.Occlusion)
	}
}

func TestLayerTemporalOcclusionKeepsSplitDialog(t *testing.T) {
	prevImg := newSynthScreen(1920, 1080).img
	curImg := newSynthScreen(1920, 1080).img
	// A dialog is visible in the previous frame.
	fill(prevImg, Rect{300, 200, 900, 600}, color.RGBA{215, 220, 230, 255})
	fill(curImg, Rect{300, 200, 500, 600}, color.RGBA{215, 220, 230, 255})
	fill(curImg, Rect{700, 200, 900, 600}, color.RGBA{215, 220, 230, 255})
	fill(curImg, Rect{500, 150, 700, 650}, color.RGBA{60, 80, 120, 255})

	prev := layerTestObs(prevImg, "", image.Pt(10, 10))
	prev.Add(&Evidence{ConceptID: CWindow, ProberID: "pixel.frame", Conf: 0.7, Rect: Rect{300, 200, 900, 600}})
	cur := NewObservation(2, curImg, prev)
	cur.CursorX, cur.CursorY, cur.HasCursor = 10, 10, true
	// Only the covering window is detected by the pixels now.
	cur.Add(&Evidence{ConceptID: CWindow, ProberID: "pixel.frame", Conf: 0.8, Rect: Rect{500, 150, 700, 650}})

	m := cur.Layers()
	var kept *Layer
	for _, l := range m.Layers {
		if l.Inferred && l.Rect == (Rect{300, 200, 900, 600}) {
			kept = l
		}
	}
	if kept == nil {
		t.Fatalf("covered dialog was forgotten; layers=%v", layerSummary(m))
	}
	if !kept.Split || len(kept.VisibleFragments) != 2 {
		t.Fatalf("temporally preserved dialog should still be split: %+v", kept)
	}
	if kept.FullyOccluded {
		t.Fatalf("dialog with two wings marked fully occluded")
	}
}

func TestX11WindowParsingStackingMetadata(t *testing.T) {
	wj := `{"windows":[{"id":7,"title":"Dlg","class":"app","type":"dialog","x":10,"y":20,"width":300,"height":200,"stackRank":4,"transientFor":3,"desktop":1,"modal":true,"opacity":0.8}],"desktop":1}`
	obs := &Observation{Windows: wj, W: 1000, H: 800}
	ws := x11WindowsOf(obs)
	if len(ws) != 1 {
		t.Fatalf("windows = %+v", ws)
	}
	w := ws[0]
	if w.StackRank != 4 || w.TransientFor != 3 || w.Desktop != 1 || !w.Modal || w.Opacity != 0.8 {
		t.Fatalf("parsed metadata = %+v", w)
	}
	if w.rect() != (Rect{10, 20, 310, 220}) {
		t.Fatalf("rect = %+v", w.rect())
	}
	if x11LayerKind(w) != LayerDialog {
		t.Fatalf("kind = %s", x11LayerKind(w))
	}
}

func TestDeltaWindowSuppressedOnTabSwitch(t *testing.T) {
	s := newTestSpace(t)
	win := Rect{200, 100, 1400, 900}
	makeFrame := func(body color.RGBA, barX int) image.Image {
		sc := newSynthScreen(1920, 1080).withPanel().withWindow(win)
		fill(sc.img, Rect{210, 190, 1390, 890}, body)
		for i := 0; i < 8; i++ {
			y := 250 + i*60
			fill(sc.img, Rect{barX, y, barX + 500, y + 18}, color.RGBA{240, 240, 240, 255})
		}
		return sc.img
	}
	refImg := makeFrame(color.RGBA{30, 60, 150, 255}, 260)
	curImg := makeFrame(color.RGBA{40, 150, 70, 255}, 300)
	wj := layerTestX11(x11Window{ID: 30, Title: "Mozilla Firefox", Class: "firefox", Type: "normal", X: 200, Y: 100, Width: 1200, Height: 800, StackRank: 1})
	ref := s.NewObservation(refImg, wj, image.Pt(10, 10), true, 0)
	cur := s.NewObservation(curImg, wj, image.Pt(10, 10), true, 0)
	_ = ref
	if !contentOnlyChange(cur, ref, Rect{210, 190, 1390, 890}) {
		t.Fatalf("contentOnlyChange did not see the tab switch")
	}
	px := &Pixels{obs: cur, prober: (deltaWindowProber{}).ID()}
	evs, err := (deltaWindowProber{}).Probe(context.Background(), cur, px, Scope{Space: s})
	if err != nil {
		t.Fatal(err)
	}
	for _, e := range evs {
		if e.ConceptID == CWindow {
			t.Fatalf("tab switch produced a ghost window: %+v", e.Rect)
		}
	}
	// The same change with no window present in the previous frame IS a new
	// window and must not be suppressed.
	empty := s.NewObservation(newSynthScreen(1920, 1080).withPanel().img, "", image.Pt(10, 10), true, 0)
	fresh := s.NewObservation(curImg, "", image.Pt(10, 10), true, 0)
	l := &Layer{Kind: LayerWindow, Rect: win}
	ensureLayerWorkingArea(fresh, l)
	if contentOnlyChange(fresh, empty, Rect{210, 190, 1390, 890}) {
		t.Fatalf("new window change was misclassified as content-only")
	}

	// Pixel-only fallback: static window evidence exists in both frames.
	pxRef := layerTestObs(refImg, "", image.Pt(10, 10))
	pxCur := NewObservation(2, curImg, pxRef)
	pxRef.Add(&Evidence{ConceptID: CWindow, ProberID: "pixel.frame", Conf: 0.7, Rect: win})
	pxCur.Add(&Evidence{ConceptID: CWindow, ProberID: "pixel.frame", Conf: 0.7, Rect: win})
	if !contentOnlyChange(pxCur, pxRef, Rect{210, 190, 1390, 890}) {
		t.Fatalf("pixel-only contentOnlyChange failed")
	}
}

func TestMenuProberOverWindowIsWindowMenuOverWorkingArea(t *testing.T) {
	s := newTestSpace(t)
	win := Rect{200, 100, 1200, 900}
	draw := func(withMenu bool) image.Image {
		sc := newSynthScreen(1920, 1080).withPanel().withWindow(win)
		// Give the body a color clearly different from the menu surface.
		fill(sc.img, Rect{win.X0 + 2, win.Y0 + 30, win.X1 - 2, win.Y1 - 2}, color.RGBA{182, 196, 214, 255})
		if withMenu {
			m := Rect{260, 220, 560, 620}
			fill(sc.img, m, color.RGBA{248, 248, 248, 255})
			for i := 0; i < 8; i++ {
				y := m.Y0 + 32 + i*40
				fill(sc.img, Rect{m.X0 + 12, y, m.X0 + 26, y + 14}, color.RGBA{40, 110, 190, 255})
				fill(sc.img, Rect{m.X0 + 40, y + 3, m.X0 + 180 + (i%3)*30, y + 13}, color.RGBA{35, 35, 35, 255})
			}
		}
		return sc.img
	}
	wj := layerTestX11(x11Window{ID: 20, Title: "File Manager", Class: "thunar", Type: "normal", X: 200, Y: 100, Width: 1000, Height: 800, StackRank: 1})
	_ = s.NewObservation(draw(false), wj, image.Pt(300, 150), true, 0)
	cur := s.NewObservation(draw(true), wj, image.Pt(300, 150), true, 0)
	px := &Pixels{obs: cur, prober: (menuProber{}).ID()}
	evs, err := (menuProber{}).Probe(context.Background(), cur, px, Scope{Space: s, ConceptID: CMenu})
	if err != nil {
		t.Fatal(err)
	}
	found := false
	for _, e := range evs {
		if e.ConceptID == CMenu && e.Rect.IoU(Rect{260, 220, 560, 620}) >= 0.5 {
			found = true
		}
	}
	if !found {
		t.Fatalf("menuProber found no menu at the overlay; got %v", func() []Rect {
			var rs []Rect
			for _, e := range evs {
				rs = append(rs, e.Rect)
			}
			return rs
		}())
	}
	for _, e := range evs {
		cur.Add(e)
	}
	m := cur.Layers()
	menu := m.LayerAt(Rect{260, 220, 560, 620}, 0.5)
	if menu == nil {
		t.Fatalf("layer model has no menu: %v", layerSummary(m))
	}
	if menu.Kind != LayerWindowMenu || menu.Role != "window-menu" || !menu.CoversWorkingArea {
		t.Fatalf("menu layer = %+v", menu)
	}
	winLayer := layerByWindow(t, m, 20)
	if menu.ParentID != winLayer.ID {
		t.Fatalf("menu parent = %q, want %q", menu.ParentID, winLayer.ID)
	}
}

func TestLayerProberPublishesOcclusionEvidence(t *testing.T) {
	s := newTestSpace(t)
	img := newSynthScreen(1920, 1080).img
	wj := layerTestX11(
		x11Window{ID: 10, Title: "Dialog", Class: "app", Type: "dialog", X: 300, Y: 200, Width: 600, Height: 400, StackRank: 1},
		x11Window{ID: 11, Title: "Cover", Class: "app", Type: "normal", X: 500, Y: 100, Width: 200, Height: 600, StackRank: 2},
	)
	obs := s.NewObservation(img, wj, image.Pt(10, 10), true, 0)
	if err := s.ensureEvidence(context.Background(), obs, "ui.occluded", 0); err != nil {
		t.Fatal(err)
	}
	occluded := obs.Evidence("ui.occluded")
	if len(occluded) == 0 {
		t.Fatalf("no ui.occluded evidence published")
	}
	var dialogOcc *Evidence
	for _, e := range occluded {
		if e.Details["windowId"] == uint32(10) {
			dialogOcc = e
		}
	}
	if dialogOcc == nil {
		t.Fatalf("dialog occlusion evidence missing: %+v", occluded)
	}
	if v, _ := dialogOcc.Details["split"].(bool); !v {
		t.Fatalf("occluded dialog not marked split: %+v", dialogOcc.Details)
	}
	if v, _ := dialogOcc.Details["visibleFragments"].(int); v != 2 {
		t.Fatalf("visibleFragments = %v, want 2", dialogOcc.Details["visibleFragments"])
	}
	layers := obs.Evidence("ui.layer")
	if len(layers) < 2 {
		t.Fatalf("ui.layer evidence = %d", len(layers))
	}
	// The concept graph can evaluate the split fragments: two identified
	// visible-fragment instances at the two wings of the dialog.
	frags := s.NewEvaluator(obs).Evaluate(context.Background(), "ui.visible-fragment", 8)
	identified := 0
	for _, inst := range frags {
		if inst.Identified && inst.Rect.X1 <= 500 || inst.Identified && inst.Rect.X0 >= 700 {
			identified++
		}
	}
	if identified < 2 {
		t.Fatalf("identified visible fragments = %d, want 2 (%+v)", identified, frags)
	}
}

func TestOccludedNotGoneHelper(t *testing.T) {
	img := newSynthScreen(1920, 1080).img
	before := layerTestObs(img, layerTestX11(
		x11Window{ID: 10, Title: "Dialog", Class: "app", Type: "dialog", X: 300, Y: 200, Width: 600, Height: 400, StackRank: 1},
		x11Window{ID: 11, Title: "Cover", Class: "app", Type: "normal", X: 500, Y: 100, Width: 200, Height: 600, StackRank: 2},
	), image.Pt(10, 10))
	after := layerTestObs(img, before.Windows, image.Pt(10, 10))
	r := &Runner{x11Before: x11WindowsOf(before)}
	inst := &Instance{ConceptID: "desktop.dialog", Rect: Rect{300, 200, 900, 600}, Identified: true}
	if !r.occludedNotGone(after, inst, "desktop.dialog") {
		t.Fatalf("dialog still listed in X11 but occludedNotGone=false")
	}
	// Once the WM no longer lists the dialog, it really is gone even if the
	// covering window still lies over its old rect.
	goneWin := layerTestX11(x11Window{ID: 11, Title: "Cover", Class: "app", Type: "normal", X: 500, Y: 100, Width: 200, Height: 600, StackRank: 2})
	afterGone := layerTestObs(img, goneWin, image.Pt(10, 10))
	if r.occludedNotGone(afterGone, inst, "desktop.dialog") {
		t.Fatalf("closed dialog was treated as still present")
	}
}

// A panel's item belongs to the panel layer: the panel is not a cover over
// its own buttons (the applications button is clickable even when a bogus
// "window" layer lies across the bottom of the desktop).
func TestPanelItemOwnerIsItsPanel(t *testing.T) {
	img := newSynthScreen(1920, 1080).img
	wj := layerTestX11(x11Window{ID: 3, Title: "plasmashell", Class: "plasmashell", Type: "dock", X: 0, Y: 1024, Width: 1920, Height: 56})
	obs := layerTestObs(img, wj, image.Pt(10, 10))
	obs.Add(&Evidence{ConceptID: CPanel, ProberID: "pixel.panel", Conf: 0.9, Rect: Rect{0, 1024, 1920, 1080}})
	obs.Add(&Evidence{ConceptID: CWindow, ProberID: "pixel.regions", Conf: 0.8, Rect: Rect{24, 536, 1920, 1080}})
	lm := obs.Layers()
	owner := lm.OwnerForConcept(Rect{17, 1032, 44, 1072}, CApplicationsButton)
	if owner == nil || owner.Kind != LayerPanel {
		t.Fatalf("applications button owner = %+v, want the panel layer", owner)
	}
	pt, note, ok := (&Runner{}).visibleTargetPoint(obs, &Instance{ConceptID: CApplicationsButton, Rect: Rect{17, 1032, 44, 1072}}, nil, nil, Rect{17, 1032, 44, 1072}, 30, 1052)
	if !ok || note != "" {
		t.Fatalf("panel button reported covered: %q", note)
	}
	if !(Rect{17, 1032, 44, 1072}).ContainsPoint(pt.X, pt.Y) {
		t.Fatalf("click point %v is outside the button", pt)
	}
}

func TestVisibleTargetPointRespectsLayers(t *testing.T) {
	img := newSynthScreen(1920, 1080).img
	wj := layerTestX11(
		x11Window{ID: 10, Title: "Dialog", Class: "app", Type: "dialog", X: 300, Y: 200, Width: 600, Height: 400, StackRank: 1},
		x11Window{ID: 11, Title: "Cover", Class: "app", Type: "normal", X: 500, Y: 100, Width: 200, Height: 600, StackRank: 2},
	)
	obs := layerTestObs(img, wj, image.Pt(10, 10))
	r := &Runner{}
	dialog := &Instance{ConceptID: "desktop.dialog", ConceptName: "dialog", Rect: Rect{300, 200, 900, 600}}
	pt, note, ok := r.visibleTargetPoint(obs, dialog, nil, dialog, dialog.Rect, 600, 400)
	if !ok || note != "" {
		t.Fatalf("split dialog has no visible target: %q", note)
	}
	coverRect := Rect{500, 100, 700, 700}
	if coverRect.ContainsPoint(pt.X, pt.Y) || !dialog.Rect.ContainsPoint(pt.X, pt.Y) {
		t.Fatalf("target point %v is under the cover", pt)
	}
	hidden := Rect{520, 300, 680, 500}
	pt, note, ok = r.visibleTargetPoint(obs, dialog, nil, dialog, hidden, 600, 400)
	if ok || note == "" {
		t.Fatalf("covered control was not refused: ok=%v note=%q pt=%v", ok, note, pt)
	}

	// A menu entry belongs to the menu (the menu is not an occluder of its
	// own entry), while an icon under a context menu has no visible part.
	obs2 := layerTestObs(newSynthScreen(1920, 1080).img, layerTestX11(x11Window{ID: 20, Title: "App", Class: "app", Type: "normal", X: 200, Y: 100, Width: 1000, Height: 800, StackRank: 1}), image.Pt(300, 250))
	obs2.Add(&Evidence{ConceptID: CMenu, ProberID: "pixel.menu", Conf: 0.9, Rect: Rect{260, 220, 560, 620}})
	entry := &Instance{ConceptID: "desktop.menu-entry", ConceptName: "menu entry", Rect: Rect{290, 300, 520, 340}}
	pt, note, ok = r.visibleTargetPoint(obs2, entry, nil, entry, entry.Rect, 405, 320)
	if !ok || note != "" || !entry.Rect.ContainsPoint(pt.X, pt.Y) {
		t.Fatalf("menu entry should be clickable through its own menu: ok=%v note=%q pt=%v", ok, note, pt)
	}

	obs3 := layerTestObs(newSynthScreen(1920, 1080).img, "", image.Pt(200, 260))
	obs3.Add(&Evidence{ConceptID: CIcon, ProberID: "pixel.desktop-icon", Conf: 0.8, Rect: Rect{180, 240, 220, 300}})
	obs3.Add(&Evidence{ConceptID: "desktop.context-menu", ProberID: "pixel.menu", Conf: 0.9, Rect: Rect{150, 140, 450, 500}})
	icon := &Instance{ConceptID: CIcon, ConceptName: "icon", Rect: Rect{180, 240, 220, 300}}
	if _, note, ok := r.visibleTargetPoint(obs3, icon, nil, icon, icon.Rect, 200, 270); ok || note == "" {
		t.Fatalf("icon under context menu was not refused: ok=%v note=%q", ok, note)
	}
}

func TestContextMenuOverDesktopProbers(t *testing.T) {
	s := newTestSpace(t)
	icon := Rect{100, 100, 148, 148}
	before := newSynthScreen(1920, 1080).withDesktopIcon(icon).img
	after := newSynthScreen(1920, 1080).withDesktopIcon(icon).img
	// The context menu opens over the icon (covering its lower-right part).
	drawMenu(after, Rect{110, 110, 380, 450})
	ref := s.NewObservation(before, "", image.Pt(150, 130), true, 0)
	cur := s.NewObservation(after, "", image.Pt(150, 130), true, 0)
	ctx := context.Background()
	for _, cid := range []string{CMenu, CWindow, CIcon} {
		if err := s.ensureEvidence(ctx, cur, cid, 0); err != nil {
			t.Fatal(err)
		}
	}
	m := cur.RefreshLayers(s)
	var menu *Layer
	for _, l := range m.Layers {
		if (l.Kind == LayerContextMenu || l.Kind == LayerMenu) && l.Rect.IoU(Rect{110, 110, 380, 450}) >= 0.5 {
			menu = l
			break
		}
	}
	if menu == nil {
		t.Fatalf("no context menu layer; layers=%v", layerSummary(m))
	}
	if menu.Kind != LayerContextMenu || menu.Role != "context-menu" {
		t.Fatalf("menu classified as %s/%s, want context-menu", menu.Kind, menu.Role)
	}
	// A menu over the desktop must not produce a phantom window layer of its
	// own size.
	for _, w := range m.LayersOfKind(LayerWindow) {
		if w.Rect.IoU(menu.Rect) >= 0.45 {
			t.Fatalf("context menu produced a phantom window layer: %+v", w)
		}
	}
	if menu.ParentID == "" || m.Find(menu.ParentID) == nil || m.Find(menu.ParentID).Kind != LayerDesktop {
		t.Fatalf("context menu parent = %q, want desktop", menu.ParentID)
	}
	_ = ref
}

func TestTemporalOcclusionRetainsIconUnderContextMenu(t *testing.T) {
	s := newTestSpace(t)
	icon := Rect{100, 100, 148, 148}
	before := newSynthScreen(1920, 1080).withDesktopIcon(icon).img
	after := newSynthScreen(1920, 1080).withDesktopIcon(icon).img
	// A context menu opens directly over the icon, hiding all of it.
	drawMenu(after, Rect{80, 80, 400, 400})
	ctx := context.Background()
	ref := s.NewObservation(before, "", image.Pt(150, 150), true, 0)
	if err := s.ensureEvidence(ctx, ref, CIcon, 0); err != nil {
		t.Fatal(err)
	}
	cur := s.NewObservation(after, "", image.Pt(150, 150), true, 0)
	if err := s.ensureEvidence(ctx, cur, CMenu, 0); err != nil {
		t.Fatal(err)
	}
	m := cur.Layers()
	menu := m.LayerAt(Rect{80, 80, 400, 400}, 0.5)
	if menu == nil || menu.Kind != LayerContextMenu {
		t.Fatalf("context menu layer = %+v (layers=%v)", menu, layerSummary(m))
	}
	var iconLayer *Layer
	for _, l := range m.Layers {
		if l.Kind == LayerIcon && l.Rect.IoU(icon) >= 0.6 {
			iconLayer = l
		}
	}
	if iconLayer == nil {
		t.Fatalf("icon under the context menu was forgotten; layers=%v", layerSummary(m))
	}
	if !iconLayer.FullyOccluded && iconLayer.Occlusion < 0.9 {
		t.Fatalf("icon should be (almost) fully covered: %+v", iconLayer)
	}
	if !containsString(menu.Covers, iconLayer.ID) && !containsString(iconLayer.CoveredBy, menu.ID) {
		t.Fatalf("covering relation missing: menu covers=%v icon coveredBy=%v", menu.Covers, iconLayer.CoveredBy)
	}
}

func TestLayerSeedConcepts(t *testing.T) {
	g := SeedGraph()
	for _, id := range []string{"ui.layer", "ui.occluded", "ui.fully-occluded", "ui.visible-fragment", "ui.overlay", "ui.window-menu", "ui.tab-content"} {
		c, ok := g.Get(id)
		if !ok {
			t.Fatalf("layer concept %q missing", id)
		}
		if !containsString(c.Probers, "pixel.layers") {
			t.Fatalf("%s has probers %v, want pixel.layers", id, c.Probers)
		}
	}
	if !g.IsA("ui.window-menu", CMenu) || !g.IsA("ui.overlay", "ui.layer") || !g.IsA("ui.fully-occluded", "ui.occluded") {
		t.Fatalf("layer is-a relations wrong")
	}
	if !g.IsA("ui.tab-content", "desktop.window-content") {
		t.Fatalf("tab content should be a kind of window content")
	}
	if c, _ := g.Get("desktop.window-content"); !containsString(c.Probers, "pixel.layers") {
		t.Fatalf("desktop.window-content must run pixel.layers for tab switches: %v", c.Probers)
	}
}

func TestLayerEvidenceDoesNotFeedBackIntoTheModel(t *testing.T) {
	s := newTestSpace(t)
	prevImg := newSynthScreen(1920, 1080).img
	curImg := newSynthScreen(1920, 1080).img
	fill(prevImg, Rect{300, 200, 900, 600}, color.RGBA{215, 220, 230, 255})
	fill(curImg, Rect{300, 200, 500, 600}, color.RGBA{215, 220, 230, 255})
	fill(curImg, Rect{700, 200, 900, 600}, color.RGBA{215, 220, 230, 255})
	fill(curImg, Rect{500, 150, 700, 650}, color.RGBA{60, 80, 120, 255})
	ref := layerTestObs(prevImg, "", image.Pt(10, 10))
	ref.Add(&Evidence{ConceptID: CWindow, ProberID: "pixel.frame", Conf: 0.7, Rect: Rect{300, 200, 900, 600}})
	cur := NewObservation(2, curImg, ref)
	cur.Add(&Evidence{ConceptID: CWindow, ProberID: "pixel.frame", Conf: 0.8, Rect: Rect{500, 150, 700, 650}})
	cur.RefreshLayers(s)
	// Adding any evidence invalidates the model cache; the derived inferred
	// window published by RefreshLayers must not be re-read as a pixel window.
	cur.Add(&Evidence{ConceptID: "desktop.label", ProberID: "pixel.text", Conf: 0.6, Rect: Rect{10, 10, 100, 30}})
	m := cur.Layers()
	inferred, real := 0, 0
	for _, l := range m.Layers {
		if l.Kind != LayerWindow {
			continue
		}
		if l.Inferred {
			inferred++
		} else {
			real++
		}
	}
	if inferred != 1 || real != 1 {
		t.Fatalf("inferred=%d real=%d layers=%v", inferred, real, layerSummary(m))
	}
}
