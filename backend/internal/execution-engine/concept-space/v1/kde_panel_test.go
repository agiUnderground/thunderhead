package conceptspace

import (
	"context"
	"fmt"
	"image"
	"testing"
)

// kdePanelX11 is a KDE-like window list: a bottom panel dock (window manager
// rect 1024..1080, shadow included), _NET_WORKAREA 0,0,1920,1040, and app
// windows maximized vertically into the work area (0..1040) above the panel in
// stacking order.
func kdePanelX11(windows ...string) string {
	ws := `{"id":100,"title":"plasmashell","class":"plasmashell","instance":"plasmashell","type":"dock","x":0,"y":1024,"width":1920,"height":56,"stackRank":1,"state":["_NET_WM_STATE_ABOVE","_NET_WM_STATE_STAYS_ON_TOP"]}`
	for _, w := range windows {
		ws += "," + w
	}
	return fmt.Sprintf(`{"workArea":{"x":0,"y":0,"width":1920,"height":1040},"windows":[%s]}`, ws)
}

func kdeAppWindow(id int, title, class string, stackRank int, r Rect) string {
	return fmt.Sprintf(`{"id":%d,"title":%q,"class":%q,"instance":%q,"type":"normal","x":%d,"y":%d,"width":%d,"height":%d,"stackRank":%d,"state":[]}`,
		id, title, class, class, r.X0, r.Y0, r.W(), r.H(), stackRank)
}

// A window touching the screen edge (its title bar along the top of the
// screen) is not a panel/dock: the panel prober must not anchor on it (the
// clock prober then never looks inside a window's title bar).
func TestPanelAnchorsRejectWindowStrips(t *testing.T) {
	raw := crashPageTestFont(t)
	s := newTestSpace(t)
	img := newSynthScreen(1920, 1080).img
	// A terminal window at the top-left of the screen, its title bar on the
	// top edge.
	term := Rect{16, 0, 303, 530}
	fill(img, Rect{term.X0, term.Y0, term.X1, term.Y1}, windowBody)
	fill(img, Rect{term.X0, term.Y0, term.X1, term.Y0 + 28}, windowHeader)
	drawTestLine(t, raw, img, 14, "12:34 Terminal", term.X0+10, term.Y0+4)
	// The real bottom panel with its clock.
	fill(img, Rect{0, 1032, 1920, 1080}, panelColor)
	drawTestLine(t, raw, img, 14, "16:09", 1740, 1038)

	// With the window manager list: the window covers the top strip.
	wj := `{"windows":[` + kdeAppWindow(7, "12:34 Terminal", "xterm", 5, term) + `]}`
	obs := s.NewObservation(img, wj, image.Pt(960, 540), true, 0)
	obs.ReadText = true
	evs := probe(t, &panelProber{}, obs, Scope{Space: s})
	for _, e := range evs {
		if e.Rect.Y0 <= 4 && e.Rect.X0 < term.X1 && e.Rect.X1 > term.X0 {
			t.Fatalf("a window title bar at the top edge was taken for a panel: %+v", e.Rect)
		}
	}
	foundBottom := false
	for _, e := range evs {
		if e.Rect.Y0 >= 1000 && e.Rect.W() >= 800 {
			foundBottom = true
		}
	}
	if !foundBottom {
		t.Fatalf("the real bottom panel was not found: %+v", evs)
	}

	// Without a WM list: the pixel window header (pixel.titlebar/header)
	// still marks the strip as a window's own.
	obs2 := s.NewObservation(img, "", image.Pt(960, 540), true, 0)
	obs2.ReadText = true
	_ = s.ensureEvidence(context.Background(), obs2, "desktop.window-header", 0)
	evs2 := probe(t, &panelProber{}, obs2, Scope{Space: s})
	for _, e := range evs2 {
		if e.Rect.Y0 <= 4 && e.Rect.X0 < term.X1 && e.Rect.X1 > term.X0 {
			t.Fatalf("a window title bar at the top edge was taken for a panel (no WM list): %+v", e.Rect)
		}
	}
}

// The clock is looked for on the real panel: a window strip that shows
// clock-like text is not the panel clock.
func TestClockFoundOnRealPanelNotWindowTitle(t *testing.T) {
	raw := crashPageTestFont(t)
	s := newTestSpace(t)
	img := newSynthScreen(1920, 1080).img
	term := Rect{16, 0, 303, 530}
	fill(img, Rect{term.X0, term.Y0, term.X1, term.Y1}, windowBody)
	fill(img, Rect{term.X0, term.Y0, term.X1, term.Y0 + 28}, windowHeader)
	drawTestLine(t, raw, img, 14, "12:34 Terminal", term.X0+10, term.Y0+4)
	fill(img, Rect{0, 1032, 1920, 1080}, panelColor)
	drawTestLine(t, raw, img, 14, "16:09", 1740, 1038)

	wj := `{"windows":[` + kdeAppWindow(7, "12:34 Terminal", "xterm", 5, term) + `]}`
	obs := s.NewObservation(img, wj, image.Pt(960, 540), true, 0)
	obs.ReadText = true
	_ = s.ensureEvidence(context.Background(), obs, "desktop.panel", 0)
	_ = s.ensureProber(context.Background(), obs, "pixel.panel-items", "desktop.panel-button", "desktop.panel")
	ctx := context.Background()
	var clock *Instance
	for _, inst := range s.NewEvaluator(obs).Evaluate(ctx, "de.panel-clock", 8) {
		if inst.Identified {
			clock = inst
			break
		}
	}
	if clock == nil {
		t.Fatalf("no panel clock identified (evidence: %+v, panels: %+v)", obs.Evidence("de.panel-clock"), obs.Evidence("desktop.panel"))
	}
	_, cy := clock.Rect.Center()
	if cy < 1000 {
		t.Fatalf("clock at %v: picked a window title strip, not the panel clock", clock.Rect)
	}
	// The runner's own selection also prefers the real panel clock.
	r := NewRunner(RunnerDeps{Space: s})
	got := r.panelClockOnPanel(ctx, obs)
	if got == nil {
		t.Fatal("panelClockOnPanel found nothing")
	}
	if _, gy := got.Rect.Center(); gy < 1000 {
		t.Fatalf("panelClockOnPanel picked %v (window strip), not the panel clock", got.Rect)
	}
}

// The KDE panel's window-manager rect (1024..1080, shadow included) is cut to
// the work area edge (1040..1080) and the panel layer stays above the windows
// (a window maximized to the work area never covers the applications button).
func TestPanelLayerAboveWindowsAndOnWorkAreaEdge(t *testing.T) {
	img := newSynthScreen(1920, 1080).img
	// Three app windows maximized vertically into the work area (0..1040),
	// stacked above the panel in the WM's stacking order.
	wj := kdePanelX11(
		kdeAppWindow(11, "Dolphin", "dolphin", 3, Rect{0, 0, 1920, 1040}),
		kdeAppWindow(12, "Terminal - root@th-merge-1: ~/Downloads", "xterm", 4, Rect{0, 0, 1920, 1040}),
		kdeAppWindow(13, "Calculator", "galculator", 5, Rect{0, 0, 1920, 1040}),
	)
	obs := layerTestObs(img, wj, image.Pt(960, 540))
	obs.Add(&Evidence{ConceptID: CPanel, ProberID: "pixel.panel", Conf: 0.95, Rect: Rect{0, 1032, 1920, 1072},
		Details: map[string]any{"edge": "bottom"}})
	lm := obs.Layers()
	var panel *Layer
	for _, l := range lm.Layers {
		if l.Kind == LayerPanel {
			panel = l
		}
	}
	if panel == nil {
		t.Fatalf("no panel layer: %v", layerSummary(lm))
	}
	if panel.Rect.Y0 != 1040 || panel.Rect.Y1 != 1080 {
		t.Fatalf("panel rect = %v, want it cut to the work area edge (1040..1080)", panel.Rect)
	}
	for _, l := range lm.Layers {
		if (l.Kind == LayerWindow || l.Kind == LayerDialog) && l.Z >= panel.Z {
			t.Fatalf("window layer %s z=%d is above the panel z=%d", l.ID, l.Z, panel.Z)
		}
	}
	// The applications button in the panel's top band is clickable: no window
	// covers it.
	btn := &Instance{ConceptID: CApplicationsButton, ConceptName: "applications button", Rect: Rect{17, 1040, 44, 1072}}
	pt, note, ok := (&Runner{}).visibleTargetPoint(obs, btn, nil, btn, btn.Rect, 30, 1056)
	if !ok || note != "" {
		t.Fatalf("the applications button was reported covered: %q", note)
	}
	if !btn.Rect.ContainsPoint(pt.X, pt.Y) {
		t.Fatalf("click point %v is outside the button %v", pt, btn.Rect)
	}
}

// A vertically-maximized window ending at the work area edge (1040) does not
// cover a panel whose WM rect includes the shadow band (1024..1080): the
// button is reachable even before the panel's rect is trimmed.
func TestApplicationsButtonReachableWithVerticallyMaximizedWindow(t *testing.T) {
	img := newSynthScreen(1920, 1080).img
	wj := kdePanelX11(kdeAppWindow(12, "Terminal - root@th-merge-1: ~/Downloads", "xterm", 4, Rect{0, 0, 1920, 1040}))
	obs := layerTestObs(img, wj, image.Pt(960, 540))
	obs.Add(&Evidence{ConceptID: CPanel, ProberID: "pixel.panel", Conf: 0.95, Rect: Rect{0, 1032, 1920, 1072}, Details: map[string]any{"edge": "bottom"}})
	obs.Add(&Evidence{ConceptID: CApplicationsButton, ProberID: "pixel.panel-end", Conf: 0.85, Rect: Rect{17, 1040, 44, 1072},
		Details: map[string]any{"byPlace": true}})
	btn := &Instance{ID: "b", ConceptID: CApplicationsButton, ConceptName: "applications button", Rect: Rect{17, 1040, 44, 1072}, Identified: true}
	pt, note, ok := (&Runner{}).visibleTargetPoint(obs, btn, nil, btn, btn.Rect, 30, 1056)
	if !ok || note != "" {
		t.Fatalf("the applications button was reported covered by a window: %q", note)
	}
	if !btn.Rect.ContainsPoint(pt.X, pt.Y) {
		t.Fatalf("click point %v is outside the button", pt)
	}
}

// A KDE applet-popup launcher window (an X11 window typed
// _kde_net_wm_window_type_applet_popup, transient for the panel) is a menu
// surface: the menu-entry step sees it as an open menu.
func TestKDEPopupLauncherIsAMenuSurface(t *testing.T) {
	img := newSynthScreen(1920, 1080).img
	wj := `{"windows":[` +
		`{"id":1,"title":"plasmashell","class":"plasmashell","instance":"plasmashell","type":"desktop","x":0,"y":0,"width":1920,"height":1080,"stackRank":1},` +
		`{"id":2,"title":"plasmashell","class":"plasmashell","instance":"plasmashell","type":"dock","x":0,"y":1024,"width":1920,"height":56,"stackRank":4,"state":["_NET_WM_STATE_ABOVE"]},` +
		`{"id":3,"title":"plasmashell","class":"plasmashell","instance":"plasmashell","type":"_kde_net_wm_window_type_applet_popup","x":8,"y":523,"width":649,"height":501,"stackRank":5,"transientFor":2,"state":["_NET_WM_STATE_ABOVE"]}` +
		`]}`
	obs := layerTestObs(img, wj, image.Pt(960, 540))
	lm := obs.Layers()
	menu := lm.FindWindow(3)
	if menu == nil {
		t.Fatalf("no layer for the launcher popup")
	}
	if menu.Kind != LayerMenu && menu.Kind != LayerPopup {
		t.Fatalf("launcher popup layer kind = %s, want a menu layer", menu.Kind)
	}
	rects := menuRectsOf(obs)
	found := false
	for _, r := range rects {
		if r.IoU(Rect{8, 523, 657, 1024}) >= 0.8 {
			found = true
		}
	}
	if !found {
		t.Fatalf("menuRectsOf = %v, want the launcher popup %v", rects, menu.Rect)
	}
}

// The host session's window list (the shape the task session returns: position/
// size, windowType, desktop 0xFFFFFFFF for sticky windows, no stackRank) is
// read the same way: the KDE launcher popup is a menu surface and the panel
// dock is a panel layer even though both are on "all desktops".
func TestHostWindowsJSONStickyPopupAndPanel(t *testing.T) {
	img := newSynthScreen(1920, 1080).img
	wj := `{
  "workArea": {"x": 0, "y": 0, "width": 1920, "height": 1040},
  "windows": [
    {"id": 10, "title": "Desktop @ QRect(0,0 1920x1080) ", "class": "plasmashell", "name": "plasmashell",
     "position": {"x": 0, "y": 0}, "size": {"width": 1920, "height": 1080}, "visible": true,
     "desktop": 4294967295, "state": ["_NET_WM_STATE_BELOW"], "windowType": "_NET_WM_WINDOW_TYPE_DESKTOP"},
    {"id": 11, "title": "plasmashell", "class": "plasmashell", "name": "plasmashell",
     "position": {"x": 0, "y": 1024}, "size": {"width": 1920, "height": 56}, "visible": true,
     "desktop": 4294967295, "state": ["_NET_WM_STATE_ABOVE"], "windowType": "_NET_WM_WINDOW_TYPE_DOCK"},
    {"id": 12, "title": "plasmashell", "class": "plasmashell", "name": "plasmashell",
     "position": {"x": 8, "y": 523}, "size": {"width": 649, "height": 501}, "visible": true,
     "desktop": 4294967295, "state": ["_NET_WM_STATE_ABOVE", "_NET_WM_STATE_FOCUSED"],
     "windowType": "_KDE_NET_WM_WINDOW_TYPE_APPLET_POPUP"},
    {"id": 13, "title": "Terminal - root@kde: ~", "class": "konsole", "name": "konsole",
     "position": {"x": 0, "y": 0}, "size": {"width": 1920, "height": 1040}, "visible": true,
     "desktop": 0, "state": ["_NET_WM_STATE_MAXIMIZED_VERT"], "windowType": "_NET_WM_WINDOW_TYPE_NORMAL"}
  ]
}`
	obs := layerTestObs(img, wj, image.Pt(960, 540))
	lm := obs.Layers()
	menu := lm.FindWindow(12)
	if menu == nil {
		t.Fatalf("launcher popup missing from the layer model: %v", layerSummary(lm))
	}
	if menu.Kind != LayerMenu && menu.Kind != LayerContextMenu && menu.Kind != LayerPopup {
		t.Fatalf("launcher popup layer kind = %s, want a menu layer", menu.Kind)
	}
	panel := lm.FindWindow(11)
	if panel == nil {
		t.Fatalf("panel dock missing from the layer model: %v", layerSummary(lm))
	}
	if panel.Kind != LayerPanel || panel.Rect.Y0 != 1040 {
		t.Fatalf("panel layer = %s %v, want a panel cut to the work area edge (1040..1080)", panel.Kind, panel.Rect)
	}
	win := lm.FindWindow(13)
	if win == nil || win.Kind != LayerWindow {
		t.Fatalf("terminal window missing: %v", layerSummary(lm))
	}
	if win.Z >= panel.Z {
		t.Fatalf("the vertically-maximized window z=%d is above the panel z=%d", win.Z, panel.Z)
	}
	rects := menuRectsOf(obs)
	found := false
	for _, r := range rects {
		if r.IoU(Rect{8, 523, 657, 1024}) >= 0.8 {
			found = true
		}
	}
	if !found {
		t.Fatalf("menuRectsOf = %v, want the launcher popup rect", rects)
	}
}
