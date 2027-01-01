package conceptspace

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"regexp"
	"sort"
	"strings"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// ---- Window geometry through the window manager ---------------------------------
//
// Where a window goes (centered, a corner/edge of the work area, a half of
// the screen, a size, one-axis maximized) is read from the request against
// the window's real frame — what the window manager lists, or the whole
// window the recognized fragment lies in — and kept whole inside the work
// area (the screen minus panels/taskbars). The window manager applies it
// (wmctrl, the same operation as dragging its frame, done exactly), and the
// resulting frame is read back and verified. The pointer drag stays the way
// for everything the window manager does not list (a desktop icon, a bare X
// server).

// geomTolerance is how far a window's frame may sit from the place it was
// asked to be and still be there: the window manager's frame, its
// decorations and its own constraints move the frame a few pixels.
const geomTolerance = 24

var (
	errNoTarget       = errors.New("no geometry target")
	errGeometryFailed = errors.New("the window manager did not apply the geometry")
)

// desktopWorkArea returns the part of the screen a person keeps a whole
// window in: the screen minus the panels/docks at its edges. Panels are
// taken from the pixels (desktop.panel) and from the window manager's list
// (dock/panel windows), so the taskbar is accounted for either way.
func desktopWorkArea(obs *Observation) Rect {
	if obs == nil || obs.W <= 0 || obs.H <= 0 {
		return Rect{}
	}
	// The window manager's own work area (_NET_WORKAREA) is authoritative:
	// it already has the panels/struts excluded, the same area the window
	// manager keeps windows inside.
	if wa, ok := x11WorkArea(obs); ok {
		return wa
	}
	area := Rect{X0: 0, Y0: 0, X1: obs.W, Y1: obs.H}
	// Panels/docks from the window manager's own list first: they are exact.
	dockEdge := map[string]bool{}
	for _, w := range x11WindowsOf(obs) {
		if w.Minimized || w.OverrideRedirect {
			continue
		}
		t := strings.ToLower(w.Type)
		if w.app() || !(t == "dock" || t == "panel" || strings.Contains(t, "dock") || strings.Contains(t, "panel")) {
			continue
		}
		r := w.rect().Clamp(obs.W, obs.H)
		if r.Empty() || r.H() > obs.H/3 && r.W() > obs.W/3 {
			continue
		}
		switch {
		case r.Y0 <= 8 && r.H() <= obs.H/3:
			if r.Y1 > area.Y0 {
				area.Y0 = r.Y1
			}
			dockEdge["top"] = true
		case r.Y1 >= obs.H-8 && r.H() <= obs.H/3:
			if r.Y0 < area.Y1 {
				area.Y1 = r.Y0
			}
			dockEdge["bottom"] = true
		case r.X0 <= 8 && r.W() <= obs.W/3:
			if r.X1 > area.X0 {
				area.X0 = r.X1
			}
			dockEdge["left"] = true
		case r.X1 >= obs.W-8 && r.W() <= obs.W/3:
			if r.X0 < area.X1 {
				area.X1 = r.X0
			}
			dockEdge["right"] = true
		}
	}
	// Pixel panels for the edges the window manager did not name (a panel it
	// does not list). The pixel segments of one panel are of the panel's own
	// height; a segment that swallowed the title bar of a maximized window
	// below it is an outlier, so the median band is taken.
	bands := map[string][]int{}
	for _, e := range obs.Evidence("desktop.panel") {
		r := e.Rect.Clamp(obs.W, obs.H)
		if r.Empty() {
			continue
		}
		switch {
		case r.Y0 <= 8 && r.H() <= obs.H/3:
			bands["top"] = append(bands["top"], r.Y1)
		case r.Y1 >= obs.H-8 && r.H() <= obs.H/3:
			bands["bottom"] = append(bands["bottom"], r.Y0)
		case r.X0 <= 8 && r.W() <= obs.W/3:
			bands["left"] = append(bands["left"], r.X1)
		case r.X1 >= obs.W-8 && r.W() <= obs.W/3:
			bands["right"] = append(bands["right"], r.X0)
		}
	}
	for edge, vals := range bands {
		if dockEdge[edge] || len(vals) == 0 {
			continue
		}
		sort.Ints(vals)
		band := vals[len(vals)/2]
		switch edge {
		case "top":
			if band > area.Y0 {
				area.Y0 = band
			}
		case "bottom":
			if band < area.Y1 {
				area.Y1 = band
			}
		case "left":
			if band > area.X0 {
				area.X0 = band
			}
		case "right":
			if band < area.X1 {
				area.X1 = band
			}
		}
	}
	if area.W() <= 40 || area.H() <= 40 {
		return Rect{X0: 0, Y0: 0, X1: obs.W, Y1: obs.H}
	}
	return area
}

// x11WorkArea is the window manager's own work area, published with the
// window list (_NET_WORKAREA): the desktop with its panels/struts excluded.
func x11WorkArea(obs *Observation) (Rect, bool) {
	if obs == nil || obs.Windows == "" {
		return Rect{}, false
	}
	var snap struct {
		WorkArea *struct {
			X      int `json:"x"`
			Y      int `json:"y"`
			Width  int `json:"width"`
			Height int `json:"height"`
		} `json:"workArea"`
	}
	if err := json.Unmarshal([]byte(obs.Windows), &snap); err != nil || snap.WorkArea == nil {
		return Rect{}, false
	}
	wa := snap.WorkArea
	if wa.Width <= 0 || wa.Height <= 0 {
		return Rect{}, false
	}
	r := Rect{X0: wa.X, Y0: wa.Y, X1: wa.X + wa.Width, Y1: wa.Y + wa.Height}
	if obs.W > 0 && obs.H > 0 {
		r = r.Clamp(obs.W, obs.H)
		if r.Empty() {
			return Rect{}, false
		}
	}
	return r, true
}

// clampInto keeps a rectangle whole inside work: its top-left moves into
// [work.X0, work.X1-W] x [work.Y0, work.Y1-H]; a rectangle bigger than the
// work area keeps its top-left at the work area's origin (and, with
// fixSize, is shrunk to it).
func clampInto(r, work Rect, fixSize bool) Rect {
	if fixSize {
		if r.W() > work.W() {
			r.X1 = r.X0 + work.W()
		}
		if r.H() > work.H() {
			r.Y1 = r.Y0 + work.H()
		}
	}
	maxX := work.X1 - r.W()
	if maxX < work.X0 {
		maxX = work.X0
	}
	maxY := work.Y1 - r.H()
	if maxY < work.Y0 {
		maxY = work.Y0
	}
	x, y := r.X0, r.Y0
	if x < work.X0 {
		x = work.X0
	}
	if x > maxX {
		x = maxX
	}
	if y < work.Y0 {
		y = work.Y0
	}
	if y > maxY {
		y = maxY
	}
	return Rect{X0: x, Y0: y, X1: x + r.W(), Y1: y + r.H()}
}

// tileRect is the half of the work area a window is tiled to.
// halfSideFor picks the half of the work area a window is mostly on: the
// larger of its overlaps with the left and right halves (a window centred
// with equal overlap takes the side its centre lies on, left by default).
func halfSideFor(w Rect, work Rect) string {
	mid := work.X0 + work.W()/2
	left := min(w.X1, mid) - max(w.X0, work.X0)
	right := min(w.X1, work.X1) - max(w.X0, mid)
	switch {
	case left > right:
		return "left"
	case right > left:
		return "right"
	}
	if cx, _ := w.Center(); cx < mid {
		return "left"
	}
	return "right"
}

func tileRect(work Rect, side string) Rect {
	midX, midY := work.X0+work.W()/2, work.Y0+work.H()/2
	switch side {
	case "right":
		return Rect{X0: midX, Y0: work.Y0, X1: work.X1, Y1: work.Y1}
	case "top":
		return Rect{X0: work.X0, Y0: work.Y0, X1: work.X1, Y1: midY}
	case "bottom":
		return Rect{X0: work.X0, Y0: midY, X1: work.X1, Y1: work.Y1}
	default: // left
		return Rect{X0: work.X0, Y0: work.Y0, X1: midX, Y1: work.Y1}
	}
}

// geometryParams merges the way's parameters with the request's: the
// request names the destination/size, the way only what it does to reach it.
func geometryParams(res *Resolution, plan Plan) map[string]any {
	m := map[string]any{}
	for k, v := range plan.Params {
		switch k {
		case "target", "scope", "requires", "grab", "note", "thenClick", "thenType", "text", "enter", "cmd", "host", "command", "verify", "keys":
			continue
		}
		m[k] = v
	}
	if res != nil {
		for _, k := range []string{"corner", "toX", "toY", "dx", "dy", "fx", "fy", "toFx", "toFy", "width", "height", "direction", "axis", "side", "fraction", "left", "right", "next-to", "with"} {
			if v, ok := res.Params[k]; ok && v != nil {
				if s, isStr := v.(string); isStr && s == "" {
					continue
				}
				m[k] = v
			}
		}
	}
	return m
}

// placeTarget computes where a window's frame should end up for a request:
// centered, a corner/edge of the work area, a point, a size, one half of
// the work area, or maximized along one axis — always kept whole inside the
// work area (unless the request explicitly asks for it off screen).
func placeTarget(res *Resolution, plan Plan, cur, work Rect) (Rect, error) {
	if cur.Empty() || work.Empty() || res == nil {
		return Rect{}, errNoTarget
	}
	params := geometryParams(res, plan)
	// A one-axis maximize: the work area's height (or width) is taken, the
	// other axis stays as it was.
	if res.ActionID == "act.maximize" {
		if ax, _ := params["axis"].(string); ax != "" {
			switch ax {
			case "vertical":
				return clampInto(Rect{X0: cur.X0, Y0: work.Y0, X1: cur.X1, Y1: work.Y1}, work, true), nil
			case "horizontal":
				return clampInto(Rect{X0: work.X0, Y0: cur.Y0, X1: work.X1, Y1: cur.Y1}, work, true), nil
			}
		}
	}
	// Resizing: a size (width/height, or the two numbers written), a
	// difference (dx/dy), or a fraction.
	if res.ActionID == "act.resize" || params["grab"] == "bottom-right" {
		W, H := cur.W(), cur.H()
		wantW, wantH := intParam(params, "width"), intParam(params, "height")
		if wantW <= 0 {
			wantW = intParam(params, "toX")
		}
		if wantH <= 0 {
			wantH = intParam(params, "toY")
		}
		dx, dy := intParam(params, "dx"), intParam(params, "dy")
		if f, ok := params["fx"].(float64); ok && f != 0 {
			dx = int(f * float64(cur.W()))
		}
		if f, ok := params["fy"].(float64); ok && f != 0 {
			dy = int(f * float64(cur.H()))
		}
		if f, ok := params["toFx"].(float64); ok && f != 0 && wantW <= 0 && dx == 0 {
			dx = int(f * float64(cur.W()))
		}
		if f, ok := params["toFy"].(float64); ok && f != 0 && wantH <= 0 && dy == 0 {
			dy = int(f * float64(cur.H()))
		}
		if wantW <= 0 && wantH <= 0 && dx == 0 && dy == 0 {
			if d, _ := params["direction"].(string); d == "smaller" {
				dx, dy = -120, -90
			} else {
				dx, dy = 160, 120 // a plain "resize" grows a little
			}
		}
		if wantW > 0 {
			W = wantW
		} else if dx != 0 {
			W = cur.W() + dx
		}
		if wantH > 0 {
			H = wantH
		} else if dy != 0 {
			H = cur.H() + dy
		}
		if W < 1 {
			W = 1
		}
		if H < 1 {
			H = 1
		}
		if !explicitlyOffscreen(res) {
			if W > work.W() {
				W = work.W()
			}
			if H > work.H() {
				H = work.H()
			}
		}
		out := Rect{X0: cur.X0, Y0: cur.Y0, X1: cur.X0 + W, Y1: cur.Y0 + H}
		if !explicitlyOffscreen(res) {
			// Growing a window at the right (or bottom) edge of the work
			// area shifts it in so the new frame stays whole on screen: a
			// calculator at the top right corner made wider must not run off
			// the screen.
			out = clampInto(out, work, false)
		}
		return out, nil
	}
	// A half of the work area: tiling one window to a side.
	if res.ActionID == "act.tile" {
		side, _ := params["side"].(string)
		if side == "" {
			side, _ = params["corner"].(string)
		}
		return tileRect(work, side), nil
	}
	// Moving: where the frame's top-left corner goes.
	x, y := cur.X0, cur.Y0
	corner, _ := params["corner"].(string)
	if res.ActionID == "act.center" && corner == "" {
		corner = "center"
	}
	const m = 16
	switch corner {
	case "top-left":
		x, y = work.X0+m, work.Y0+m
	case "top-right":
		x, y = work.X1-cur.W()-m, work.Y0+m
	case "bottom-left":
		x, y = work.X0+m, work.Y1-cur.H()-m
	case "bottom-right":
		x, y = work.X1-cur.W()-m, work.Y1-cur.H()-m
	case "center", "middle":
		x, y = work.X0+(work.W()-cur.W())/2, work.Y0+(work.H()-cur.H())/2
	case "top-center":
		x, y = work.X0+(work.W()-cur.W())/2, work.Y0+m
	case "bottom-center":
		x, y = work.X0+(work.W()-cur.W())/2, work.Y1-cur.H()-m
	case "left-center":
		x, y = work.X0+m, work.Y0+(work.H()-cur.H())/2
	case "right-center":
		x, y = work.X1-cur.W()-m, work.Y0+(work.H()-cur.H())/2
	}
	if tx, ty := intParam(params, "toX"), intParam(params, "toY"); tx != 0 && ty != 0 {
		x, y = tx, ty
	}
	if dx, dy := intParam(params, "dx"), intParam(params, "dy"); dx != 0 || dy != 0 {
		x, y = cur.X0+dx, cur.Y0+dy
	}
	if f, ok := params["fx"].(float64); ok && f != 0 {
		x = cur.X0 + int(f*float64(work.W()))
	}
	if f, ok := params["fy"].(float64); ok && f != 0 {
		y = cur.Y0 + int(f*float64(work.H()))
	}
	if f, ok := params["toFx"].(float64); ok && f != 0 {
		if f < 0 {
			x = work.X0 + int(-f*float64(work.W()))
		} else {
			x = work.X0 + int((1-f)*float64(work.W())) - cur.W()
		}
	}
	if f, ok := params["toFy"].(float64); ok && f != 0 {
		if f < 0 {
			y = work.Y0 + int(-f*float64(work.H()))
		} else {
			y = work.Y0 + int((1-f)*float64(work.H())) - cur.H()
		}
	}
	out := Rect{X0: x, Y0: y, X1: x + cur.W(), Y1: y + cur.H()}
	if !explicitlyOffscreen(res) {
		out = clampInto(out, work, false)
	}
	if abs64(out.X0-cur.X0) <= 4 && abs64(out.Y0-cur.Y0) <= 4 && abs64(out.W()-cur.W()) <= 4 && abs64(out.H()-cur.H()) <= 4 {
		return cur, errAlreadyThere
	}
	return out, nil
}

// freePlaceRe matches a placement condition: the place a window goes to must
// be a free/empty part of the screen ("where there is space", "where it's
// empty", "where entropy is low", "on a free spot").
var freePlaceRe = regexp.MustCompile(`(?i)\b(?:where\s+(?:there\s+is\s+|there's\s+|there\s+is\s+|it\s+is\s+|it's\s+|the\s+screen\s+is\s+)?(?:free\s+space|space|room|empty|clear|quiet|low\s+entropy|entropy\s+is\s+low)|(?:in|into|on|at|to)\s+(?:a\s+|the\s+)?(?:free|empty|quiet|clear|unoccupied|blank|open)\s+(?:space|spot|area|region|part|place)|empty\s+(?:space|spot|area|region|place))\b`)

// freePlaceRequested reports whether the request says the place must be free
// or quiet ("where there is space", "where entropy is low").
func freePlaceRequested(text string) bool { return freePlaceRe.MatchString(text) }

// freePlaceClause reports whether a clause only states where a window is to
// be placed ("where there is space", "where it's empty", "where entropy is
// low"): a condition on the placement before it, not a task of its own.
func freePlaceClause(text string) bool {
	t := strings.TrimSpace(strings.ToLower(text))
	t = strings.Trim(t, " .!?,")
	if t == "" || len(strings.Fields(t)) > 10 || !freePlaceRe.MatchString(t) {
		return false
	}
	// The condition must be the whole clause ("where there is space"), not
	// part of a task of its own ("move the calculator to where there is space"
	// is a move, not a bare condition).
	rest := strings.Trim(strings.TrimSpace(freePlaceRe.ReplaceAllString(t, "")), " .!?,")
	for _, w := range strings.Fields(rest) {
		switch w {
		case "on", "in", "at", "to", "the", "a", "an", "side", "of", "screen", "desktop", "it", "is", "be", "placed", "put", "there":
		default:
			return false
		}
	}
	return true
}

// placeTargetFree is placeTarget with the placement's condition: when the
// request says the place must be free ("where there is space", "where it's
// empty", "where entropy is low"), the window is slid within the named side
// to the part of it that no other window covers and where the screen is the
// quietest (the lowest visual entropy — the bare desktop, not another
// window's keys and text). When the named side is wholly taken, the freest
// spot of the whole work area is used.
func placeTargetFree(res *Resolution, plan Plan, cur, work Rect, obs *Observation, selfID uint32) (Rect, error) {
	out, err := placeTarget(res, plan, cur, work)
	if err != nil || obs == nil || res == nil || res.Params == nil {
		return out, err
	}
	if f, _ := res.Params["free"].(bool); !f {
		return out, err
	}
	region := freePlaceRegion(res, work, obs)
	if region.Empty() || region.W() < out.W() || region.H() < out.H() {
		region = work
	}
	if region.Empty() || region.W() < out.W() || region.H() < out.H() {
		return out, err
	}
	if spot, ov := quietFreeSpot(obs, region, out.W(), out.H(), selfID, out); ov == 0 {
		return spot, nil
	} else if cand, ov2 := quietFreeSpot(obs, work, out.W(), out.H(), selfID, out); ov2 == 0 {
		return cand, nil
	}
	// Nothing on the screen is free: the quietest spot of the named side,
	// which overlaps the other window the least.
	spot, _ := quietFreeSpot(obs, region, out.W(), out.H(), selfID, out)
	return spot, nil
}

// freePlaceRegion is the part of the work area the request names as the
// place's side ("right" -> the right half of the work area); the whole work
// area when no side is named.
func freePlaceRegion(res *Resolution, work Rect, obs *Observation) Rect {
	if work.Empty() {
		return work
	}
	side := ""
	if res != nil && res.Params != nil {
		for _, k := range []string{"corner", "side", "where"} {
			if v, _ := res.Params[k].(string); v != "" {
				side = side + " " + strings.ToLower(v)
			}
		}
	}
	midX := work.X0 + work.W()/2
	midY := work.Y0 + work.H()/2
	has := func(w string) bool { return strings.Contains(side, w) }
	switch {
	case has("right"):
		return Rect{X0: midX, Y0: work.Y0, X1: work.X1, Y1: work.Y1}
	case has("left"):
		return Rect{X0: work.X0, Y0: work.Y0, X1: midX, Y1: work.Y1}
	case has("bottom"):
		return Rect{X0: work.X0, Y0: midY, X1: work.X1, Y1: work.Y1}
	case has("top"):
		return Rect{X0: work.X0, Y0: work.Y0, X1: work.X1, Y1: midY}
	}
	return work
}

// quietFreeSpot finds where a w×h window should go inside region: the place
// that no other window covers and where the screen is quietest (lowest visual
// entropy), nearest to the ideal place among equally quiet ones. It returns
// the spot and the share of it covered by other windows (0 = wholly free).
func quietFreeSpot(obs *Observation, region Rect, w, h int, selfID uint32, ideal Rect) (Rect, float64) {
	if obs == nil || w <= 0 || h <= 0 || region.W() < w || region.H() < h {
		return ideal, 1
	}
	const cell = 24
	cols, rows := max(1, region.W()/cell), max(1, region.H()/cell)
	others := make([]Rect, 0, 8)
	for _, ow := range x11WindowsOf(obs) {
		if ow.ID == selfID || ow.Minimized || ow.Width <= 40 || ow.Height <= 40 || !ow.app() {
			continue
		}
		others = append(others, ow.rect())
	}
	cost := make([]float64, cols*rows)
	for cy := 0; cy < rows; cy++ {
		for cx := 0; cx < cols; cx++ {
			cellR := Rect{X0: region.X0 + cx*cell, Y0: region.Y0 + cy*cell,
				X1: min(obs.W, region.X0+(cx+1)*cell), Y1: min(obs.H, region.Y0+(cy+1)*cell)}
			c := RegionEntropy(obs, cellR, 4)
			for _, o := range others {
				if o.Overlaps(cellR) {
					c += 6 // another window's pixels are not empty desktop
				}
			}
			cost[cy*cols+cx] = c
		}
	}
	bw, bh := (w+cell-1)/cell, (h+cell-1)/cell
	best, bx, by := math.Inf(1), -1, -1
	for cy := 0; cy+bh <= rows; cy++ {
		for cx := 0; cx+bw <= cols; cx++ {
			sum := 0.0
			for y := cy; y < cy+bh; y++ {
				for x := cx; x < cx+bw; x++ {
					sum += cost[y*cols+x]
				}
			}
			cand := Rect{X0: region.X0 + cx*cell, Y0: region.Y0 + cy*cell,
				X1: region.X0 + cx*cell + w, Y1: region.Y0 + cy*cell + h}
			ov := 0.0
			for _, o := range others {
				if a := cand.Intersection(o).Area(); a > 0 {
					ov += float64(a)
				}
			}
			sum += ov / float64(max(1, w*h)) * 100
			// Among equally quiet, free places the one nearest the ideal
			// (where the plain placement would have put it).
			ccx, ccy := cand.Center()
			icx, icy := ideal.Center()
			sum += 0.002 * float64(abs64(ccx-icx)+abs64(ccy-icy))
			if sum < best {
				best, bx, by = sum, region.X0+cx*cell, region.Y0+cy*cell
			}
		}
	}
	if bx < 0 {
		return ideal, 1
	}
	out := Rect{X0: bx, Y0: by, X1: bx + w, Y1: by + h}
	ov := 0.0
	for _, o := range others {
		if a := out.Intersection(o).Area(); a > 0 {
			ov += float64(a)
		}
	}
	return out, ov / float64(max(1, w*h))
}

// ---- The windows the window manager lists --------------------------------------

// x11WindowByID returns the window the window manager lists with this id.
func x11WindowInObs(obs *Observation, id uint32) *x11Window {
	if obs == nil || id == 0 {
		return nil
	}
	for _, w := range x11WindowsOf(obs) {
		if w.ID == id {
			ww := w
			return &ww
		}
	}
	return nil
}

// x11WindowFor returns the application window an instance lies on / is: the
// window whose frame is the instance's when the window manager listed it as
// the anchor, else the window containing the instance (a word read on it —
// its title, a menu line — is only a fragment of the whole window).
func (r *Runner) x11WindowFor(obs *Observation, inst *Instance) *x11Window {
	if obs == nil || inst == nil {
		return nil
	}
	ws := x11WindowsOf(obs)
	if len(ws) == 0 {
		return nil
	}
	if inst.Anchor != nil && inst.Anchor.ProberID == "x11.windows" {
		if id, _ := inst.Anchor.Details["id"].(uint32); id != 0 {
			for i := range ws {
				if ws[i].ID == id {
					return &ws[i]
				}
			}
		}
	}
	// A program's own window first.
	if r.s != nil && r.s.graph != nil && isProgramConcept(r.s.graph, inst.ConceptID) {
		var best *x11Window
		for i := range ws {
			w := &ws[i]
			if !w.app() || w.Minimized || w.Width <= 0 || w.Height <= 0 || !r.windowNamesProgram(*w, inst.ConceptID) {
				continue
			}
			wr := w.rect()
			if !wr.ContainsPoint(centerOf(inst.Rect)) && wr.IoU(inst.Rect) < 0.2 && !wr.ContainsRect(inst.Rect) {
				continue
			}
			if best == nil || (w.Active && !best.Active) || (w.Active == best.Active && w.StackRank > best.StackRank) {
				best = w
			}
		}
		if best != nil {
			return best
		}
	}
	// Otherwise the (innermost) application window that holds the instance.
	cx, cy := inst.Rect.Center()
	var best *x11Window
	for i := range ws {
		w := &ws[i]
		if !w.app() || w.Minimized || w.Width <= 0 || w.Height <= 0 {
			continue
		}
		wr := w.rect()
		if !wr.ContainsPoint(cx, cy) && wr.IoU(inst.Rect) < 0.25 && !wr.ContainsRect(inst.Rect) {
			continue
		}
		if best == nil || wr.Area() < best.rect().Area() {
			best = w
		}
	}
	return best
}

func centerOf(r Rect) (int, int) { return r.Center() }

// windowInstanceOn is the instance as the window manager sees it: the whole
// frame, with the window's id.
func windowInstanceOn(inst *Instance, w x11Window) *Instance {
	if inst == nil {
		return nil
	}
	out := *inst
	out.Rect = w.rect()
	out.Anchor = &Evidence{ID: "x11-" + fmt.Sprint(w.ID), ConceptID: inst.ConceptID, ProberID: "x11.windows", Conf: 0.95, Rect: w.rect(), At: time.Now(),
		Details: map[string]any{"static": true, "title": w.Title, "class": w.Class, "id": w.ID, "active": w.Active}}
	return &out
}

// windowish reports whether a concept is a window (or a program whose window
// is what acts on it).
func windowish(g *Graph, id string) bool {
	if g == nil || id == "" {
		return false
	}
	return id == CWindow || g.IsA(id, CWindow) || g.IsA(id, "program") || g.HasPartTo(id, CWindow)
}

// windowInstanceFor lifts an instance to the whole window the window manager
// lists for it, when the instance is a fragment of one (a title's word, a
// menu line, a taskbar label).
func (r *Runner) windowInstanceFor(obs *Observation, inst *Instance) *Instance {
	if inst == nil || obs == nil {
		return inst
	}
	if inst.Anchor != nil && inst.Anchor.ProberID == "x11.windows" {
		return inst
	}
	if r.s == nil || !windowish(r.s.graph, inst.ConceptID) {
		return inst
	}
	if w := r.x11WindowFor(obs, inst); w != nil {
		return windowInstanceOn(inst, *w)
	}
	return inst
}

// windowIDOf returns the window manager's id of an instance, 0 when unknown.
func windowIDOf(inst *Instance) uint32 {
	if inst != nil && inst.Anchor != nil {
		if id, _ := inst.Anchor.Details["id"].(uint32); id != 0 {
			return id
		}
	}
	return 0
}

// ---- Applying geometry through the window manager -------------------------------

// windowGeom is the outcome of placing a window through the window manager.
type windowGeom struct {
	ID      uint32
	Before  Rect
	Wanted  Rect
	Actual  Rect
	Clamped bool   // the window manager's minimum size kept it larger than asked
	Note    string // what to say honestly about it
}

// wmGeometryCommand builds the shell command that moves and resizes a window
// by id through the window manager (wmctrl, or xdotool where wmctrl is not
// installed).
func wmGeometryCommand(id uint32, x, y, w, h int) string {
	return fmt.Sprintf("wmctrl -i -r 0x%x -e 0,%d,%d,%d,%d 2>/dev/null || xdotool windowsize %d %d %d 2>/dev/null && xdotool windowmove %d %d %d 2>/dev/null", id, x, y, w, h, id, w, h, id, x, y)
}

// unmaximizeCommand removes the maximized/fullscreen state a window manager
// holds on a window (its own state: never a click on a window button, which
// on another theme could be the close button).
func unmaximizeCommand(id uint32, fullscreen bool) string {
	cmd := fmt.Sprintf("wmctrl -i -r 0x%x -b remove,maximized_vert,maximized_horz 2>/dev/null", id)
	if fullscreen {
		cmd += fmt.Sprintf("; wmctrl -i -r 0x%x -b remove,fullscreen 2>/dev/null", id)
	}
	return cmd
}

// applyWindowGeometry places the window (by id) at target through the window
// manager: a maximized window is un-maximized first, then the frame is set,
// read back and corrected until it reaches the target or the window manager
// will not go further (its minimum size). It reports the frame actually
// reached; a size the window manager refused (its minimum) is accepted and
// noted honestly.
func (r *Runner) applyWindowGeometry(ctx context.Context, obs *Observation, id uint32, target Rect, res *Resolution) (windowGeom, error) {
	g := windowGeom{ID: id, Wanted: target}
	if r.deps.Actuator == nil || id == 0 {
		return g, errGeometryFailed
	}
	w := x11WindowInObs(obs, id)
	if w == nil {
		return g, errGeometryFailed
	}
	work := desktopWorkArea(obs)
	if work.Empty() && obs != nil {
		work = Rect{X0: 0, Y0: 0, X1: obs.W, Y1: obs.H}
	}
	g.Before = w.rect()
	if w.Maximized || w.Fullscreen {
		r.event("act", "", "x11.windows", "the window is maximized: its maximized state is removed through the window manager before it is placed")
		if err := r.deps.Actuator.RunSync(ctx, unmaximizeCommand(id, w.Fullscreen)); err != nil {
			// no window manager tool: the caller falls back to the pointer
			return g, fmt.Errorf("%w: %v", errGeometryFailed, err)
		}
		sleepCtx(ctx, 160*time.Millisecond)
		if o := r.observe(ctx, false); o != nil {
			if nw := x11WindowInObs(o, id); nw != nil {
				w = nw
				g.Before = nw.rect()
			}
		}
	}
	type attempt struct {
		x, y, w, h int
		win        x11Window
	}
	var cands []attempt
	// A frame inside the work area (when the target fits there) is better
	// than one that leaves it; among those the one nearest the target wins.
	// The window manager may quantize a size (a terminal resizes in whole
	// character cells; a window has a minimum), so the nearest frame it can
	// give is what is accepted.
	score := func(ar Rect) int {
		outside := 0
		if !work.Empty() && target.W() <= work.W() && target.H() <= work.H() {
			// a frame that leaves the work area is worse than one that stays
			// in it (the pixels past the edge or over the panel are lost)
			if ar.X0 < work.X0 {
				outside += (work.X0 - ar.X0) * max(1, ar.H())
			}
			if ar.Y0 < work.Y0 {
				outside += (work.Y0 - ar.Y0) * max(1, ar.W())
			}
			if ar.X1 > work.X1 {
				outside += (ar.X1 - work.X1) * max(1, ar.H())
			}
			if ar.Y1 > work.Y1 {
				outside += (ar.Y1 - work.Y1) * max(1, ar.W())
			}
		}
		return outside*4 + abs64(ar.X0-target.X0)*2 + abs64(ar.Y0-target.Y0)*2 + abs64(ar.W()-target.W()) + abs64(ar.H()-target.H())
	}
	x, y, wd, ht := target.X0, target.Y0, target.W(), target.H()
	cur := *w
	for pass := 0; pass < 5; pass++ {
		if ctx.Err() != nil {
			return g, ctx.Err()
		}
		if err := r.deps.Actuator.RunSync(ctx, wmGeometryCommand(id, x, y, wd, ht)); err != nil {
			if pass == 0 {
				return g, fmt.Errorf("%w: %v", errGeometryFailed, err)
			}
			break
		}
		sleepCtx(ctx, 130*time.Millisecond)
		o := r.observe(ctx, false)
		if o == nil {
			break
		}
		nw := x11WindowInObs(o, id)
		if nw == nil {
			return g, fmt.Errorf("the window is no longer listed by the window manager")
		}
		cur = *nw
		cands = append(cands, attempt{x: x, y: y, w: wd, h: ht, win: *nw})
		ar := cur.rect()
		if abs64(ar.X0-target.X0) <= 6 && abs64(ar.Y0-target.Y0) <= 6 && abs64(ar.W()-target.W()) <= 6 && abs64(ar.H()-target.H()) <= 6 {
			break
		}
		if len(cands) >= 2 && ar == cands[len(cands)-2].win.rect() {
			break // the window manager will not go further
		}
		x += target.X0 - ar.X0
		y += target.Y0 - ar.Y0
		wd += target.W() - ar.W()
		ht += target.H() - ar.H()
		if wd < 1 {
			wd = 1
		}
		if ht < 1 {
			ht = 1
		}
	}
	// Pick the frame that came closest (inside the work area first).
	best := cur
	bestArgs := attempt{win: cur}
	if len(cands) > 0 {
		bestArgs = cands[0]
		best = cands[0].win
		for _, c := range cands[1:] {
			if score(c.win.rect()) < score(best.rect()) {
				bestArgs, best = c, c.win
			}
		}
		// The window manager quantized the size, so the best frame may not
		// be the last one tried: give it the frame that fits best.
		if best.rect() != cur.rect() {
			if err := r.deps.Actuator.RunSync(ctx, wmGeometryCommand(id, bestArgs.x, bestArgs.y, bestArgs.w, bestArgs.h)); err == nil {
				sleepCtx(ctx, 120*time.Millisecond)
				if o := r.observe(ctx, false); o != nil {
					if nw := x11WindowInObs(o, id); nw != nil {
						best = *nw
						cur = *nw
					}
				}
			}
		}
	}
	g.Actual = best.rect()
	r.event("act", CWindow, "x11.windows", fmt.Sprintf("window %d set to (%d,%d) %dx%d (asked (%d,%d) %dx%d; was (%d,%d) %dx%d)",
		id, g.Actual.X0, g.Actual.Y0, g.Actual.W(), g.Actual.H(), target.X0, target.Y0, target.W(), target.H(),
		g.Before.X0, g.Before.Y0, g.Before.W(), g.Before.H()))
	reached := abs64(g.Actual.X0-target.X0) <= geomTolerance && abs64(g.Actual.Y0-target.Y0) <= geomTolerance &&
		abs64(g.Actual.W()-target.W()) <= geomTolerance && abs64(g.Actual.H()-target.H()) <= geomTolerance
	if reached {
		return g, nil
	}
	// The window manager's minimum size: a window cannot be made smaller
	// than the size it declares. When the position is where it was asked to
	// be and the window manager stopped at its own minimum (it did not
	// shrink further, and it is not left maximized), the size it reached is
	// accepted and said plainly.
	wantsSmaller := target.W() < g.Before.W() || target.H() < g.Before.H()
	posOK := abs64(g.Actual.X0-target.X0) <= geomTolerance && abs64(g.Actual.Y0-target.Y0) <= geomTolerance
	if wantsSmaller && posOK && !cur.Maximized && !cur.Fullscreen &&
		g.Actual.W() <= g.Before.W()+4 && g.Actual.H() <= g.Before.H()+4 &&
		g.Actual.W() >= target.W() && g.Actual.H() >= target.H() {
		g.Clamped = true
		g.Note = fmt.Sprintf("(resized to %dx%d: the window manager's minimum; %dx%d was asked for)", g.Actual.W(), g.Actual.H(), target.W(), target.H())
		return g, nil
	}
	return g, fmt.Errorf("%w: the window is at %dx%d (%d,%d), asked for %dx%d (%d,%d)", errGeometryFailed, g.Actual.W(), g.Actual.H(), g.Actual.X0, g.Actual.Y0, target.W(), target.H(), target.X0, target.Y0)
}

// windowForProgram finds the visible window of a program as the window
// manager lists it (the active one, else the topmost).
func (r *Runner) windowForProgram(obs *Observation, programID string) *x11Window {
	if obs == nil || programID == "" {
		return nil
	}
	ws := r.x11ProgramWindows(obs, programID)
	var best *x11Window
	for i := range ws {
		w := &ws[i]
		if w.Minimized || w.Width <= 20 || w.Height <= 20 {
			continue
		}
		if best == nil {
			best = w
			continue
		}
		if w.Active && !best.Active {
			best = w
		} else if w.Active == best.Active && w.StackRank > best.StackRank {
			best = w
		}
	}
	return best
}

// tileableProgramWindows is the program's windows that can be tiled: the
// window manager's visible, real-sized windows of it.
func (r *Runner) tileableProgramWindows(obs *Observation, pid string) []x11Window {
	var out []x11Window
	for _, w := range r.x11ProgramWindows(obs, pid) {
		if w.Minimized || w.Width <= 20 || w.Height <= 20 {
			continue
		}
		out = append(out, w)
	}
	return out
}

// launchCommandFor is the program's own launch command (the command the
// concept space knows opens it), "" when none is known.
func (r *Runner) launchCommandFor(pid string) string {
	name := pid
	if c, ok := r.s.graph.Get(pid); ok && c.Name != "" {
		name = c.Name
	}
	for _, c := range r.commandsFor(&Resolution{ConceptID: pid, ActOn: pid, ActionID: "act.open", ConceptName: name}, Plan{Command: true}) {
		if c != "" && !strings.Contains(c, "{") {
			return c
		}
	}
	if pid == "app.calculator" || pid == "desktop.calculator" {
		return "galculator"
	}
	return ""
}

// x11ProgramInstance is a program's window as the window manager lists it,
// named for the program concept the request is about.
func x11ProgramInstance(w x11Window, conceptID, conceptName string) *Instance {
	return &Instance{ID: "x11-" + fmt.Sprint(w.ID), ConceptID: conceptID, ConceptName: conceptName, Rect: w.rect(), Prior: 1, Posterior: 0.9, Identified: true, EvaluatedAt: time.Now(),
		Anchor: &Evidence{ID: "x11-" + fmt.Sprint(w.ID), ConceptID: conceptID, ProberID: "x11.windows", Conf: 0.95, Rect: w.rect(), At: time.Now(),
			Details: map[string]any{"static": true, "title": w.Title, "class": w.Class, "id": w.ID, "active": w.Active}}}
}

// ---- Placing several windows ----------------------------------------------------

// insideWork reports whether a window's frame lies whole inside the work area
// (a few pixels of slack for the window manager's frame).
func insideWork(r, work Rect) bool {
	if work.Empty() {
		return true
	}
	if r.W() > work.W() || r.H() > work.H() {
		return true // cannot fit: kept at the work area's origin
	}
	return r.X0 >= work.X0-6 && r.Y0 >= work.Y0-6 && r.X1 <= work.X1+6 && r.Y1 <= work.Y1+6
}

func absF(x float64) float64 {
	if x < 0 {
		return -x
	}
	return x
}

// coverRect is the part of the covered window's frame that the covering
// window takes: a fraction (a half) of the covered window on one side.
func coverRect(tr Rect, side string, frac float64) Rect {
	if frac <= 0 || frac > 1 {
		frac = 0.5
	}
	switch side {
	case "right":
		w := int(float64(tr.W()) * frac)
		return Rect{X0: tr.X1 - w, Y0: tr.Y0, X1: tr.X1, Y1: tr.Y1}
	case "top":
		return Rect{X0: tr.X0, Y0: tr.Y0, X1: tr.X1, Y1: tr.Y0 + int(float64(tr.H())*frac)}
	case "bottom":
		h := int(float64(tr.H()) * frac)
		return Rect{X0: tr.X0, Y0: tr.Y1 - h, X1: tr.X1, Y1: tr.Y1}
	default: // left
		return Rect{X0: tr.X0, Y0: tr.Y0, X1: tr.X0 + int(float64(tr.W())*frac), Y1: tr.Y1}
	}
}

// visibleAppWindows lists the application windows on screen (not minimized,
// not tiny, not a popup).
func visibleAppWindows(obs *Observation) []x11Window {
	var out []x11Window
	for _, w := range x11WindowsOf(obs) {
		if !w.app() || w.Minimized || w.Width <= 60 || w.Height <= 40 || w.OverrideRedirect {
			continue
		}
		out = append(out, w)
	}
	return out
}

// tileWindows places windows side by side: each takes half of the work
// area's width, one on the left and one on the right (or the single half a
// one-window request names), resized and positioned through the window
// manager and verified from a fresh window list: each in its half, whole
// inside the work area, the two not overlapping.
func (r *Runner) tileWindows(ctx context.Context, res *Resolution, actOn string) error {
	if r.deps.Actuator == nil {
		return r.fail(ctx, "no actuator to place windows")
	}
	obs := r.observe(ctx, true)
	if obs == nil {
		if ctx.Err() != nil {
			return r.cancel(ctx)
		}
		return r.fail(ctx, "the screen could not be read")
	}
	work := desktopWorkArea(obs)
	if work.Empty() {
		work = Rect{X0: 0, Y0: 0, X1: obs.W, Y1: obs.H}
	}
	type slot struct {
		label string
		side  string
		col   int // column of a tiling of three or more (0-based); -1 for a half
		cols  int
		win   *x11Window
	}
	var slots []slot
	var missing []string
	addProgram := func(pid, side string) {
		w := r.windowForProgram(obs, pid)
		name := pid
		if c, ok := r.s.graph.Get(pid); ok && c.Name != "" {
			name = c.Name
		}
		if w == nil {
			missing = append(missing, name)
			return
		}
		slots = append(slots, slot{label: name, side: side, col: -1, win: w})
	}
	programAct := ""
	if actOn != "" && r.s.graph.IsA(actOn, "program") {
		programAct = actOn
	} else if res.ConceptID != "" && r.s.graph.IsA(res.ConceptID, "program") {
		programAct = res.ConceptID
	}
	leftProg, _ := res.Params["left"].(string)
	rightProg, _ := res.Params["right"].(string)
	nextProg, _ := res.Params["next-to"].(string)
	side, _ := res.Params["side"].(string)
	switch {
	case leftProg != "" && rightProg != "":
		addProgram(leftProg, "left")
		addProgram(rightProg, "right")
	case nextProg != "" && programAct != "":
		// the thing put next to the anchor: the anchor stays on the left,
		// the named window takes the right half beside it
		addProgram(nextProg, "left")
		addProgram(programAct, "right")
	case programAct != "":
		// Several windows of the one program named ("open two instances of
		// the calculator and place them side by side", "tile the two
		// terminal windows side by side"): the left one takes the left half
		// and the right one the right half — never one window on a half and
		// the other left where it was. With none on screen the program is
		// opened first, as many instances as the request asks for.
		count, _ := res.Params["count"].(int)
		low := strings.ToLower(r.deps.Request)
		explicitHalf := strings.Contains(low, "left half") || strings.Contains(low, "right half") ||
			strings.Contains(low, "top half") || strings.Contains(low, "bottom half") || strings.Contains(low, "quarter")
		ws := r.tileableProgramWindows(obs, programAct)
		// "open two calculators side by side" with one already on screen: the
		// missing instance(s) are opened first so the two can be tiled — one
		// window on the left half with its partner never opened is not two
		// calculators side by side.
		if len(ws) < count && r.raw != nil && count >= 2 && !explicitHalf {
			have := len(ws)
			n := count - have
			if cmd := r.launchCommandFor(programAct); cmd != "" {
				r.event("act", programAct, "", fmt.Sprintf("opening %d instance(s) to place them side by side (have %d of %d): %s", n, have, count, cmd))
				for i := 0; i < n; i++ {
					if ctx.Err() != nil {
						return r.cancel(ctx)
					}
					if err := r.raw.Run(ctx, cmd); err != nil {
						break
					}
					deadline := scaledDeadline(8 * time.Second)
					for time.Now().Before(deadline) {
						if o := r.observe(ctx, false); o != nil && len(r.tileableProgramWindows(o, programAct)) >= have+i+1 {
							break
						}
						sleepCtx(ctx, 250*time.Millisecond)
					}
				}
				if o := r.observe(ctx, true); o != nil {
					obs = o
					ws = r.tileableProgramWindows(obs, programAct)
				}
			}
		}
		name := programAct
		if c, ok := r.s.graph.Get(programAct); ok && c.Name != "" {
			name = c.Name
		}
		switch {
		case len(ws) >= 2 && !explicitHalf:
			// In reading order (left to right, then top to bottom): two take
			// the two halves; three or more ("open three calculators and tile
			// them") take a column each, the work area's width shared evenly
			// — no window is left where it was.
			sort.SliceStable(ws, func(i, j int) bool {
				ri, rj := ws[i].rect(), ws[j].rect()
				if ri.X0 != rj.X0 {
					return ri.X0 < rj.X0
				}
				return ri.Y0 < rj.Y0
			})
			if len(ws) == 2 {
				left, right := ws[0], ws[1]
				slots = append(slots, slot{label: name, side: "left", col: -1, win: &left})
				slots = append(slots, slot{label: name, side: "right", col: -1, win: &right})
			} else {
				for i := range ws {
					slots = append(slots, slot{label: name, side: fmt.Sprintf("column %d of %d", i+1, len(ws)), col: i, cols: len(ws), win: &ws[i]})
				}
			}
		case len(ws) >= 1:
			if side == "" {
				side = "left"
			}
			w := ws[0]
			if len(ws) > 1 && !explicitHalf {
				for i := range ws {
					if ws[i].Active {
						w = ws[i]
						break
					}
				}
			}
			slots = append(slots, slot{label: name, side: side, win: &w})
		default:
			missing = append(missing, name)
		}
	default:
		ws := visibleAppWindows(obs)
		sort.SliceStable(ws, func(i, j int) bool {
			if ws[i].Active != ws[j].Active {
				return ws[i].Active
			}
			if ws[i].StackRank != ws[j].StackRank {
				return ws[i].StackRank > ws[j].StackRank
			}
			if ws[i].rect().Y0 != ws[j].rect().Y0 {
				return ws[i].rect().Y0 < ws[j].rect().Y0
			}
			return ws[i].rect().X0 < ws[j].rect().X0
		})
		if len(ws) == 0 {
			return r.fail(ctx, "no windows on screen to tile side by side")
		}
		sides := []string{"left", "right"}
		if side != "" {
			sides = []string{side}
		}
		for i, w := range ws {
			if i >= len(sides) {
				break
			}
			ww := w
			label := w.Title
			if label == "" {
				label = w.Class
			}
			slots = append(slots, slot{label: label, side: sides[i], col: -1, win: &ww})
		}
	}
	if len(missing) > 0 {
		return r.fail(ctx, fmt.Sprintf("no window on screen for: %s", strings.Join(missing, ", ")))
	}
	if len(slots) == 0 {
		return r.fail(ctx, "no windows on screen to tile side by side")
	}
	// "half of the screen" with no side named: the half the window is mostly
	// on (its larger overlap with the work area's left or right half).
	for i := range slots {
		if slots[i].side != "auto" {
			continue
		}
		slots[i].side = halfSideFor(slots[i].win.rect(), work)
		r.event("plan", CWindow, "x11.windows", fmt.Sprintf("%s sits mostly on the %s: it takes the %s half of the screen", slots[i].label, slots[i].side, slots[i].side))
	}
	type placed struct {
		label          string
		side           string
		id             uint32
		before, target Rect
	}
	var done []placed
	for _, sl := range slots {
		target := tileRect(work, sl.side)
		if sl.col >= 0 && sl.cols > 0 {
			target = columnRect(work, sl.col, sl.cols)
		}
		g, err := r.applyWindowGeometry(ctx, obs, sl.win.ID, target, res)
		if err != nil {
			r.event("act", CWindow, "x11.windows", fmt.Sprintf("%s could not be tiled to the %s half: %v", sl.label, sl.side, err))
			return r.fail(ctx, fmt.Sprintf("%s could not be placed in the %s half of the screen: %v", sl.label, sl.side, err))
		}
		done = append(done, placed{label: sl.label, side: sl.side, id: sl.win.ID, before: g.Before, target: target})
	}
	// Verify from a fresh window list: each window in its half, whole inside
	// the work area, and the two not overlapping.
	rects := map[uint32]Rect{}
	for _, d := range done {
		var ar Rect
		ok := false
		for attempt := 0; attempt < 2; attempt++ {
			fresh := r.observe(ctx, true)
			if fresh == nil {
				break
			}
			nw := x11WindowInObs(fresh, d.id)
			if nw == nil {
				break
			}
			ar = nw.rect()
			if abs64(ar.X0-d.target.X0) <= geomTolerance && abs64(ar.Y0-d.target.Y0) <= geomTolerance &&
				abs64(ar.W()-d.target.W()) <= 32 && abs64(ar.H()-d.target.H()) <= 32 && insideWork(ar, work) {
				ok = true
				break
			}
			// one more try through the window manager, from the fresh state
			if g, err := r.applyWindowGeometry(ctx, fresh, d.id, d.target, res); err == nil {
				ar = g.Actual
				if abs64(ar.X0-d.target.X0) <= geomTolerance && abs64(ar.Y0-d.target.Y0) <= geomTolerance &&
					abs64(ar.W()-d.target.W()) <= 32 && abs64(ar.H()-d.target.H()) <= 32 && insideWork(ar, work) {
					ok = true
					break
				}
			}
		}
		if !ok {
			return r.fail(ctx, fmt.Sprintf("the %s window did not land in the %s half of the work area (at (%d,%d) %dx%d, wanted (%d,%d) %dx%d)",
				d.label, d.side, ar.X0, ar.Y0, ar.W(), ar.H(), d.target.X0, d.target.Y0, d.target.W(), d.target.H()))
		}
		rects[d.id] = ar
	}
	for i := 0; i < len(done); i++ {
		for j := i + 1; j < len(done); j++ {
			a, b := rects[done[i].id], rects[done[j].id]
			if a.Overlaps(b) {
				return r.fail(ctx, fmt.Sprintf("the windows still overlap after tiling: %s at (%d,%d) %dx%d and %s at (%d,%d) %dx%d",
					done[i].label, a.X0, a.Y0, a.W(), a.H(), done[j].label, b.X0, b.Y0, b.W(), b.H()))
			}
		}
	}
	var parts []string
	for _, d := range done {
		ar := rects[d.id]
		parts = append(parts, fmt.Sprintf("%s in the %s at (%d,%d) %dx%d", d.label, placeWord(d.side), ar.X0, ar.Y0, ar.W(), ar.H()))
		e := &ExpectationState{ConceptID: CWindow, ConceptName: fmt.Sprintf("%s tiled to the %s", d.label, placeWord(d.side)), Relation: "at-rect",
			Rect: d.target, WindowID: d.id, MatchSize: true, InsideWork: true, Status: "met", Posterior: 1}
		r.ep.Expectations = append(r.ep.Expectations, e)
		r.event("met", CWindow, "x11.windows", e.ConceptName, 0, 0, 0)
	}
	how := "side by side"
	for _, d := range done {
		if d.side != "left" && d.side != "right" {
			how = "tiled"
		}
	}
	return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: %s — %s", epRequest(r), how, strings.Join(parts, "; ")))
}

// placeWord names where a tiled window went as the detail says it: a half
// ("the left half") or a column of several ("column 2 of 3").
func placeWord(side string) string {
	if side == "left" || side == "right" || side == "top" || side == "bottom" {
		return side + " half"
	}
	return side
}

// columnRect is the column i (0-based) of n the work area is shared into:
// the full height, a share of the width.
func columnRect(work Rect, i, n int) Rect {
	if n <= 0 {
		n = 1
	}
	x0 := work.X0 + work.W()*i/n
	x1 := work.X0 + work.W()*(i+1)/n
	return Rect{X0: x0, Y0: work.Y0, X1: x1, Y1: work.Y1}

}

// coverSourceWindow picks the window that is put over the covered one: the
// program named with the request ("with the terminal window"), the program
// the step before opened ("its window"), the active window (just opened or
// focused), else the topmost other application window on screen.
func (r *Runner) coverSourceWindow(obs *Observation, target x11Window, res *Resolution) *x11Window {
	ws := x11WindowsOf(obs)
	pickProgram := func(pid string) *x11Window {
		var best *x11Window
		for i := range ws {
			w := &ws[i]
			if w.ID == target.ID || !w.app() || w.Minimized || w.Width <= 0 || w.Height <= 0 || !r.windowNamesProgram(*w, pid) {
				continue
			}
			if best == nil || (w.Active && !best.Active) || (w.Active == best.Active && w.StackRank > best.StackRank) {
				best = w
			}
		}
		return best
	}
	if pid, _ := res.Params["with"].(string); pid != "" {
		if w := pickProgram(pid); w != nil {
			return w
		}
	}
	if s, _ := res.Params["source"].(string); s == "previous" {
		if f, ok := r.s.Memory().GetFact("last.opened"); ok {
			if pid, _ := f.Value.(string); pid != "" {
				if w := pickProgram(pid); w != nil {
					return w
				}
			}
		}
	}
	for i := range ws {
		w := &ws[i]
		if w.ID != target.ID && w.Active && w.app() && !w.Minimized && w.Width > 40 && w.Height > 40 {
			return w
		}
	}
	// the topmost other application window (the last in the window
	// manager's list, or the one with the highest stacking rank)
	var best *x11Window
	for i := range ws {
		w := &ws[i]
		if w.ID == target.ID || !w.app() || w.Minimized || w.Width <= 40 || w.Height <= 40 {
			continue
		}
		if best == nil || w.StackRank >= best.StackRank {
			best = w
		}
	}
	return best
}

// coverWindow puts a window over another one so that it covers about half of
// it: the covering window is resized and moved to the left/right (or
// top/bottom) half of the covered window's frame and raised, and the two
// windows' overlap is verified geometrically to be about half of the covered
// window.
func (r *Runner) coverWindow(ctx context.Context, res *Resolution, actOn string) error {
	if r.deps.Actuator == nil {
		return r.fail(ctx, "no actuator to move a window")
	}
	obs := r.observe(ctx, true)
	if obs == nil {
		if ctx.Err() != nil {
			return r.cancel(ctx)
		}
		return r.fail(ctx, "the screen could not be read")
	}
	var target *x11Window
	pid := actOn
	if pid == "" || !r.s.graph.IsA(pid, "program") {
		if r.s.graph.IsA(res.ConceptID, "program") {
			pid = res.ConceptID
		} else {
			pid = ""
		}
	}
	if pid != "" {
		target = r.windowForProgram(obs, pid)
	}
	if target == nil {
		for _, w := range x11WindowsOf(obs) {
			if w.Active && w.app() && !w.Minimized {
				ww := w
				target = &ww
				break
			}
		}
	}
	if target == nil {
		return r.fail(ctx, fmt.Sprintf("no %s window on screen to cover", res.ConceptName))
	}
	src := r.coverSourceWindow(obs, *target, res)
	if src == nil {
		return r.fail(ctx, fmt.Sprintf("no other window on screen to put over the %s", res.ConceptName))
	}
	if src.ID == target.ID {
		return r.fail(ctx, fmt.Sprintf("no other window on screen to put over the %s (the %s is not covered by itself)", res.ConceptName, res.ConceptName))
	}
	frac := 0.5
	if v, ok := res.Params["fraction"].(float64); ok && v > 0 && v <= 1 {
		frac = v
	}
	side, _ := res.Params["side"].(string)
	if side == "" {
		// the half of the covered window nearest the window being put over it
		scx, _ := src.rect().Center()
		tcx, _ := target.rect().Center()
		if scx >= tcx {
			side = "right"
		} else {
			side = "left"
		}
	}
	tr := target.rect()
	work := desktopWorkArea(obs)
	attempt := func(sd string) (Rect, windowGeom, float64, error) {
		cover := coverRect(tr, sd, frac)
		if !work.Empty() {
			cover = clampInto(cover, work, true)
		}
		g, err := r.applyWindowGeometry(ctx, obs, src.ID, cover, res)
		if err != nil {
			return cover, g, 0, err
		}
		// raise the covering window over the covered one
		_ = r.deps.Actuator.RunSync(ctx, fmt.Sprintf("wmctrl -i -a 0x%x 2>/dev/null || xdotool windowactivate %d 2>/dev/null", src.ID, src.ID))
		sleepCtx(ctx, 180*time.Millisecond)
		a := r.observe(ctx, false)
		if a == nil {
			return cover, g, 0, fmt.Errorf("the screen could not be read")
		}
		nw, nt := x11WindowInObs(a, src.ID), x11WindowInObs(a, target.ID)
		if nw == nil || nt == nil {
			return cover, g, 0, fmt.Errorf("the windows are no longer listed by the window manager")
		}
		ov := nw.rect().Intersection(nt.rect()).Area()
		ratio := 0.0
		if nt.rect().Area() > 0 {
			ratio = float64(ov) / float64(nt.rect().Area())
		}
		return cover, g, ratio, nil
	}
	sides := []string{side}
	switch side {
	case "left", "right":
		sides = append(sides, "top")
	case "top", "bottom":
		sides = append(sides, "left")
	}
	bestSide, bestCover, bestGeom, bestRatio := side, Rect{}, windowGeom{}, -1.0
	var lastErr error
	for _, sd := range sides {
		cover, g, ratio, err := attempt(sd)
		if err != nil {
			lastErr = err
			continue
		}
		if bestRatio < 0 || absF(ratio-frac) < absF(bestRatio-frac) {
			bestSide, bestCover, bestGeom, bestRatio = sd, cover, g, ratio
		}
		if ratio >= frac-0.2 && ratio <= frac+0.2 {
			break
		}
	}
	if bestRatio < 0 {
		if lastErr == nil {
			lastErr = fmt.Errorf("the window could not be placed")
		}
		return r.fail(ctx, fmt.Sprintf("could not put a window over the %s: %v", res.ConceptName, lastErr))
	}
	if bestRatio < frac-0.25 || bestRatio > frac+0.25 {
		return r.fail(ctx, fmt.Sprintf("the window covers %.0f%% of the %s, not about %.0f%% (the window manager's size limits prevent it)",
			bestRatio*100, res.ConceptName, frac*100))
	}
	e := &ExpectationState{ConceptID: CWindow, ConceptName: fmt.Sprintf("%s covered over the %s half", res.ConceptName, bestSide), Relation: "at-rect",
		Rect: bestCover, WindowID: src.ID, MatchSize: true, Status: "met", Posterior: 1}
	r.ep.Expectations = []*ExpectationState{e}
	r.event("met", res.ConceptID, "x11.windows", fmt.Sprintf("%s covers %.0f%% of the %s: %s half of it at (%d,%d) %dx%d",
		src.Title, bestRatio*100, res.ConceptName, bestSide, bestGeom.Actual.X0, bestGeom.Actual.Y0, bestGeom.Actual.W(), bestGeom.Actual.H()))
	return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: %s covers %.0f%% of the %s (%s half at %d,%d %dx%d)",
		epRequest(r), src.Title, bestRatio*100, res.ConceptName, bestSide, bestGeom.Actual.X0, bestGeom.Actual.Y0, bestGeom.Actual.W(), bestGeom.Actual.H()))
}

// maximizeWindowByID maximizes a window through the window manager by its
// id: the way used when the window's own maximize button cannot be read on
// screen (a small window whose header shows no button, a phantom button from
// another window over the same band).
func (r *Runner) maximizeWindowByID(ctx context.Context, id uint32) bool {
	if r.deps.Actuator == nil || id == 0 {
		return false
	}
	r.event("act", CWindow, "x11.windows", fmt.Sprintf("maximize the window (id %d) through the window manager", id))
	if err := r.deps.Actuator.RunSync(ctx, fmt.Sprintf("wmctrl -i -r 0x%x -b add,maximized_vert,maximized_horz", id)); err != nil {
		return false
	}
	deadline := scaledDeadline(3 * time.Second)
	for time.Now().Before(deadline) {
		if ctx.Err() != nil {
			return false
		}
		sleepCtx(ctx, 120*time.Millisecond)
		obs := r.observe(ctx, false)
		if obs == nil {
			continue
		}
		for _, w := range x11WindowsOf(obs) {
			if w.ID == id && w.Maximized {
				return true
			}
		}
	}
	return false
}

// maximizeWindowAxis maximizes a window along one axis only: the window
// keeps its other dimension and position, takes the work area's height
// (vertical) or width (horizontal), and is verified to span it without
// being maximized on the other axis.
func (r *Runner) maximizeWindowAxis(ctx context.Context, res *Resolution, axis string) error {
	if r.deps.Actuator == nil {
		return r.fail(ctx, "no actuator to maximize a window")
	}
	obs := r.observe(ctx, true)
	if obs == nil {
		if ctx.Err() != nil {
			return r.cancel(ctx)
		}
		return r.fail(ctx, "the screen could not be read")
	}
	work := desktopWorkArea(obs)
	if work.Empty() {
		work = Rect{X0: 0, Y0: 0, X1: obs.W, Y1: obs.H}
	}
	var win *x11Window
	for _, pid := range []string{res.ActOn, res.ConceptID} {
		if pid != "" && r.s.graph.IsA(pid, "program") {
			if w := r.windowForProgram(obs, pid); w != nil {
				win = w
				break
			}
		}
	}
	if win == nil {
		for _, w := range x11WindowsOf(obs) {
			if w.Active && w.app() && !w.Minimized && w.Width > 40 && w.Height > 40 {
				ww := w
				win = &ww
				break
			}
		}
	}
	if win == nil {
		ws := visibleAppWindows(obs)
		if len(ws) > 0 {
			sort.SliceStable(ws, func(i, j int) bool { return ws[i].StackRank > ws[j].StackRank })
			ww := ws[0]
			win = &ww
		}
	}
	if win == nil {
		return r.fail(ctx, fmt.Sprintf("no window on screen to maximize %s", axis))
	}
	cur := win.rect()
	var target Rect
	if axis == "horizontal" {
		target = clampInto(Rect{X0: work.X0, Y0: cur.Y0, X1: work.X1, Y1: cur.Y1}, work, true)
	} else {
		target = clampInto(Rect{X0: cur.X0, Y0: work.Y0, X1: cur.X1, Y1: work.Y1}, work, true)
	}
	// The one axis is a plain geometry change through the window manager (a
	// fully maximized window is un-maximized first): the other axis keeps
	// its size, and the window is not left maximized.
	g, err := r.applyWindowGeometry(ctx, obs, win.ID, target, res)
	if err != nil {
		return r.fail(ctx, fmt.Sprintf("could not maximize the window %s: %v", axis, err))
	}
	after := r.observe(ctx, true)
	nw := x11WindowInObs(after, win.ID)
	if nw == nil {
		return r.fail(ctx, fmt.Sprintf("the window is no longer listed by the window manager after maximizing it %s", axis))
	}
	ar := nw.rect()
	var ok bool
	var detail string
	if axis == "horizontal" {
		ok = abs64(ar.W()-work.W()) <= max(24, work.W()/20) && abs64(ar.H()-cur.H()) <= 24
		detail = fmt.Sprintf("%dx%d (work area width %d, height kept %d)", ar.W(), ar.H(), work.W(), cur.H())
	} else {
		ok = abs64(ar.H()-work.H()) <= max(24, work.H()/20) && abs64(ar.W()-cur.W()) <= 24
		detail = fmt.Sprintf("%dx%d (work area height %d, width kept %d)", ar.W(), ar.H(), work.H(), cur.W())
	}
	if ok && !insideWork(ar, work) {
		ok = false
		detail += " — not whole inside the work area"
	}
	if nw.Maximized || nw.Fullscreen {
		ok = false
		detail += " — still reported maximized"
	}
	if !ok {
		return r.fail(ctx, fmt.Sprintf("the window did not maximize %s: it is %s", axis, detail))
	}
	e := &ExpectationState{ConceptID: CWindow, ConceptName: fmt.Sprintf("%s maximized %s (%s)", res.ConceptName, axis, detail),
		Relation: "at-rect", Rect: g.Actual, WindowID: win.ID, MatchSize: true, InsideWork: true, Status: "met", Posterior: 1}
	r.ep.Expectations = []*ExpectationState{e}
	r.event("met", res.ActOn, "x11.windows", e.ConceptName, 0, 0, 0)
	return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: the %s window is maximized %s — %s", epRequest(r), res.ConceptName, axis, detail))
}

// targetWindow picks the window a window-level request acts on: a program's
// own window when the request names a program, else the active application
// window, else a maximized one (for a restore), else the topmost.
func (r *Runner) targetWindow(obs *Observation, res *Resolution, actOn string, preferMaximized bool) *x11Window {
	if obs == nil {
		return nil
	}
	for _, pid := range []string{actOn, res.ConceptID, res.ActOn} {
		if pid == "" || pid == CWindow || pid == "desktop.window" || pid == "display" {
			continue
		}
		if r.s != nil && r.s.graph != nil && r.s.graph.IsA(pid, "program") {
			// A program's window is what the request is about: when none is
			// on screen the caller falls back to the minimized-window path.
			return r.windowForProgram(obs, pid)
		}
	}
	ws := visibleAppWindows(obs)
	if len(ws) == 0 {
		return nil
	}
	for i := range ws {
		if ws[i].Active {
			w := ws[i]
			return &w
		}
	}
	if preferMaximized {
		for i := range ws {
			if ws[i].Maximized || ws[i].Fullscreen || ws[i].Shaded {
				w := ws[i]
				return &w
			}
		}
	}
	sort.SliceStable(ws, func(i, j int) bool { return ws[i].StackRank > ws[j].StackRank })
	w := ws[0]
	return &w
}

// maximizeWindowTarget maximizes the window a request names through the
// window manager: a window that already fills the screen is left alone
// ("already maximized") — clicking its maximize button would toggle it back
// to its old size — and any other is maximized by id and confirmed. It
// reports handled=false when there is no window to act on (so the
// click-the-button way still applies where the window manager is absent).
func (r *Runner) maximizeWindowTarget(ctx context.Context, res *Resolution, actOn string) (bool, error) {
	if r.deps.Actuator == nil {
		return false, nil
	}
	obs := r.observe(ctx, true)
	if obs == nil {
		return false, nil
	}
	w := r.targetWindow(obs, res, actOn, false)
	if w == nil {
		return false, nil
	}
	if w.Maximized {
		r.event("judge", CWindow, "x11.windows", fmt.Sprintf("the window (id %d) is already maximized: nothing to do", w.ID))
		return true, r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: the window is already maximized (%dx%d)", epRequest(r), w.Width, w.Height))
	}
	if w.Shaded || w.Minimized {
		return false, nil
	}
	if !r.maximizeWindowByID(ctx, w.ID) {
		return false, nil
	}
	after := r.observe(ctx, true)
	if after != nil {
		if nw := x11WindowInObs(after, w.ID); nw != nil {
			w = nw
		}
	}
	r.event("met", CWindow, "x11.windows", fmt.Sprintf("the window is maximized (%dx%d at %d,%d)", w.Width, w.Height, w.X, w.Y))
	return true, r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: the window is maximized (%dx%d at %d,%d)", epRequest(r), w.Width, w.Height, w.X, w.Y))
}

// restoreWindowTarget un-maximizes (or unshades) the window a request names
// through the window manager: the toggle a maximise button would do, done
// exactly and confirmed from the window manager's state. It reports
// handled=false when there is no such window (a minimized program's window
// is the minimized-window path's; a synthetic screen has no window manager).
func (r *Runner) restoreWindowTarget(ctx context.Context, res *Resolution, actOn string) (bool, error) {
	if r.deps.Actuator == nil {
		return false, nil
	}
	obs := r.observe(ctx, true)
	if obs == nil {
		return false, nil
	}
	w := r.targetWindow(obs, res, actOn, true)
	if w == nil {
		return false, nil
	}
	if w.Shaded {
		r.event("act", CWindow, "x11.windows", fmt.Sprintf("unshade the window (id %d) through the window manager", w.ID))
		_ = r.deps.Actuator.RunSync(ctx, fmt.Sprintf("wmctrl -i -r 0x%x -b remove,shaded 2>/dev/null", w.ID))
		sleepCtx(ctx, 200*time.Millisecond)
		if after := r.observe(ctx, false); after != nil {
			if nw := x11WindowInObs(after, w.ID); nw != nil && !nw.Shaded {
				return true, r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: the window is no longer rolled up (%dx%d)", epRequest(r), nw.Width, nw.Height))
			}
		}
	}
	if w.Maximized || w.Fullscreen {
		r.event("act", CWindow, "x11.windows", fmt.Sprintf("restore the window (id %d): its maximized state is removed through the window manager", w.ID))
		if err := r.deps.Actuator.RunSync(ctx, unmaximizeCommand(w.ID, w.Fullscreen)); err != nil {
			return false, nil
		}
		deadline := scaledDeadline(3 * time.Second)
		for time.Now().Before(deadline) {
			if ctx.Err() != nil {
				return true, r.cancel(ctx)
			}
			sleepCtx(ctx, 120*time.Millisecond)
			o := r.observe(ctx, false)
			if o == nil {
				continue
			}
			nw := x11WindowInObs(o, w.ID)
			if nw == nil {
				break
			}
			if !nw.Maximized && !nw.Fullscreen && !nw.Shaded {
				r.event("met", CWindow, "x11.windows", fmt.Sprintf("the window is restored: no longer maximized (%dx%d at %d,%d)", nw.Width, nw.Height, nw.X, nw.Y))
				return true, r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: the window is restored — no longer maximized (%dx%d at %d,%d)", epRequest(r), nw.Width, nw.Height, nw.X, nw.Y))
			}
		}
		return true, r.fail(ctx, fmt.Sprintf("the window (id %d) is still reported maximized by the window manager after asking it to restore", w.ID))
	}
	// Not maximized, not shaded: nothing to restore.
	return true, r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: the window is not maximized — nothing to restore", epRequest(r)))
}
