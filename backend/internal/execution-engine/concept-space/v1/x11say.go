package conceptspace

import (
	"context"
	"image"
	"image/color"
	"strings"
	"sync"
	"time"

	"github.com/BurntSushi/xgb"
	"github.com/BurntSushi/xgb/xproto"
	"golang.org/x/image/font"
	"golang.org/x/image/font/opentype"
	"golang.org/x/image/math/fixed"

	"thunderhead/internal/config"
	"thunderhead/internal/xconn"
)

// ---- Message box on the desktop ----------------------------------------------
//
// An answer is shown on the desktop itself: a solid box with large text,
// placed where the screen is quiet (low entropy, nothing drawn there), put up
// directly over X11 — override-redirect, above the windows, no window
// decorations — and taken down by itself after a while. Rendered with the
// engine's own font, in-process: no external tool, no small core fonts.

const (
	sayFontPx     = 24 // text size
	sayMaxCols    = 64 // characters per line before wrapping
	sayPad        = 28
	sayMinSec     = 6 // never less than this on screen
	saySecPerWord = 0.8
	sayMaxSec     = 12 // and never so long that it hides the next step's work
)

// sayMu guards the answer box on the screen: one box at a time, and a new
// request or a new answer takes the previous one down — it is a solid box
// over the windows, and left there it hides the very things the next step
// reads (a file manager's list, the panel's clock, a terminal's prompt).
var (
	sayMu   sync.Mutex
	sayConn *xgb.Conn
	sayWin  xproto.Window
	sayGone chan struct{}
)

// DismissMessage takes the answer box off the screen at once.
func DismissMessage() {
	sayMu.Lock()
	defer sayMu.Unlock()
	dismissSayLocked()
}

func dismissSayLocked() {
	if sayGone != nil {
		close(sayGone)
		sayGone = nil
	}
	if sayWin != 0 && sayConn != nil {
		_ = xproto.UnmapWindowChecked(sayConn, sayWin).Check()
		_ = xproto.DestroyWindowChecked(sayConn, sayWin).Check()
	}
	sayWin, sayConn = 0, nil
}

// sayDuration is how long an answer stays on the screen: enough to read, and
// bounded so a long report never covers the next step for half a minute.
func sayDuration(words int) int {
	sec := max(sayMinSec, int(float64(words)*saySecPerWord+0.5))
	return min(sec, sayMaxSec)
}

var (
	sayFace     font.Face
	sayFaceOnce bool
)

func sayFaceFor(px int) font.Face {
	if px == sayFontPx && sayFaceOnce {
		return sayFace
	}
	raw, err := config.Fonts.ReadFile("assets/fonts/JetBrainsMono-Regular.ttf")
	if err != nil {
		return nil
	}
	f, err := opentype.Parse(raw)
	if err != nil {
		return nil
	}
	face, err := opentype.NewFace(f, &opentype.FaceOptions{Size: float64(px), DPI: 72, Hinting: font.HintingNone})
	if err != nil {
		return nil
	}
	if px == sayFontPx {
		sayFace, sayFaceOnce = face, true
	}
	return face
}

// wrapText breaks text into lines of at most cols characters at word bounds.
func wrapText(text string, cols int) []string {
	var lines []string
	for _, para := range strings.Split(text, "\n") {
		words, cur := strings.Fields(para), ""
		for _, w := range words {
			if cur == "" {
				cur = w
				continue
			}
			if len(cur)+1+len(w) > cols {
				lines = append(lines, cur)
				cur = w
				continue
			}
			cur += " " + w
		}
		if cur != "" || len(words) == 0 {
			lines = append(lines, cur)
		}
	}
	return lines
}

// MeasureMessage is the size of the box a text needs.
func MeasureMessage(text string, px int) (int, int) {
	face := sayFaceFor(px)
	if face == nil {
		lines := wrapText(text, sayMaxCols)
		return len(lines[0])*12 + 2*sayPad, len(lines)*20 + 2*sayPad
	}
	lines := wrapText(text, sayMaxCols)
	d := &font.Drawer{Face: face}
	w := 0
	for _, l := range lines {
		if b, _ := d.BoundString(l); int(b.Max.X.Round()) > w {
			w = b.Max.X.Ceil()
		}
	}
	lh := face.Metrics().Height.Ceil()
	return w + 2*sayPad, lh*len(lines) + 2*sayPad
}

// renderMessage draws the box: a dark surface, an amber border, the text.
func renderMessage(text string, px int) *image.RGBA {
	w, h := MeasureMessage(text, px)
	img := image.NewRGBA(image.Rect(0, 0, w, h))
	bg := color.RGBA{0x1e, 0x22, 0x28, 0xff}
	fg := color.RGBA{0xf2, 0xf2, 0xf2, 0xff}
	border := color.RGBA{0xe0, 0xa0, 0x00, 0xff}
	for y := 0; y < h; y++ {
		for x := 0; x < w; x++ {
			c := bg
			if x < 3 || y < 3 || x >= w-3 || y >= h-3 {
				c = border
			}
			img.SetRGBA(x, y, c)
		}
	}
	face := sayFaceFor(px)
	if face == nil {
		return img
	}
	d := &font.Drawer{Dst: img, Face: face, Src: image.NewUniform(fg)}
	lh := face.Metrics().Height.Ceil()
	for i, l := range wrapText(text, sayMaxCols) {
		d.Dot = fixed.P(sayPad, sayPad+i*lh+face.Metrics().Ascent.Ceil())
		d.DrawString(l)
	}
	return img
}

// ShowMessage puts the rendered box on the screen at (x, y) for seconds, then
// takes it down. It returns as soon as the box is mapped.
func ShowMessage(ctx context.Context, text string, seconds int, x, y int) error {
	if seconds < sayMinSec {
		seconds = sayMinSec
	}
	if seconds > sayMaxSec {
		seconds = sayMaxSec
	}
	img := renderMessage(text, sayFontPx)
	conn, err := xconn.Shared(*config.Display)
	if err != nil {
		return err
	}
	setup := xproto.Setup(conn)
	screen := setup.DefaultScreen(conn)
	b := img.Bounds()
	x = max(0, min(x, int(screen.WidthInPixels)-b.Dx()))
	y = max(0, min(y, int(screen.HeightInPixels)-b.Dy()))
	win, err := xproto.NewWindowId(conn)
	if err != nil {
		return err
	}
	mask := uint32(xproto.CwBackPixel | xproto.CwBorderPixel | xproto.CwOverrideRedirect | xproto.CwEventMask)
	values := []uint32{0x28221e, 0x00a0e0, 1, uint32(xproto.EventMaskExposure)}
	depth := screen.RootDepth
	if err := xproto.CreateWindowChecked(conn, depth, win, screen.Root, int16(x), int16(y), uint16(b.Dx()), uint16(b.Dy()), 0, xproto.WindowClassCopyFromParent, screen.RootVisual, mask, values).Check(); err != nil {
		return err
	}
	name := []byte("thunderhead")
	_ = xproto.ChangeProperty(conn, xproto.PropModeReplace, win, xproto.AtomWmName, xproto.AtomString, 8, uint32(len(name)), name)
	gc, err := xproto.NewGcontextId(conn)
	if err != nil {
		return err
	}
	if err := xproto.CreateGCChecked(conn, gc, xproto.Drawable(win), 0, []uint32{}).Check(); err != nil {
		return err
	}
	// ZPixmap: bits per pixel and scanline padding as the server's pixmap
	// format for this depth says (24 bpp = B,G,R per pixel; the length must
	// be exactly what the server expects or the connection desyncs).
	bpp := depth
	pad := int(setup.BitmapFormatScanlinePad)
	for _, f := range setup.PixmapFormats {
		if f.Depth == depth {
			bpp = f.BitsPerPixel
			break
		}
	}
	bypp := int(bpp) / 8
	rowBytes := (b.Dx()*bypp*8 + pad - 1) / pad * pad / 8
	total := rowBytes * b.Dy()
	total = (total + 3) / 4 * 4
	data := make([]byte, total)
	for yy := 0; yy < b.Dy(); yy++ {
		row := data[yy*rowBytes:]
		for xx := 0; xx < b.Dx(); xx++ {
			c := img.RGBAAt(xx, yy)
			p := row[xx*bypp:]
			if bypp == 4 {
				p[0], p[1], p[2], p[3] = c.B, c.G, c.R, 0
			} else {
				p[0], p[1], p[2] = c.B, c.G, c.R
			}
		}
	}
	// Mapped first, then painted: the contents of a window that is not yet
	// mapped (or obscured) are undefined on the server — painted before
	// mapping, they are lost. Painted twice (the second time shortly after
	// mapping) to survive the map itself.
	if err := xproto.MapWindowChecked(conn, win).Check(); err != nil {
		return err
	}
	paint := func() error {
		// One X request carries at most 2^18 bytes (xgb encodes the request
		// size in 16 bits): the image goes up in horizontal strips of rows.
		const maxRequest = 240 * 1024
		rowsPerStrip := max(1, maxRequest/rowBytes)
		for y0 := 0; y0 < b.Dy(); y0 += rowsPerStrip {
			n := min(rowsPerStrip, b.Dy()-y0)
			strip := data[y0*rowBytes : (y0+n)*rowBytes]
			if len(strip)%4 != 0 {
				strip = append(append([]byte(nil), strip...), make([]byte, 4-len(strip)%4)...)
			}
			if err := xproto.PutImageChecked(conn, xproto.ImageFormatZPixmap, xproto.Drawable(win), gc, uint16(b.Dx()), uint16(n), 0, int16(y0), 0, depth, strip).Check(); err != nil {
				return err
			}
		}
		return nil
	}
	if err := paint(); err != nil {
		return err
	}
	// The box is override-redirect: the window manager never focuses it, so
	// the focused window keeps the keyboard. (Setting the input focus to
	// PointerRoot here took the focus away from the active window: after an
	// answer the window manager reported no active window and wmctrl -a
	// did not activate a window while the box was up.)
	// One box at a time: the previous answer is taken down before this one
	// goes up.
	sayMu.Lock()
	dismissSayLocked()
	done := make(chan struct{})
	sayConn, sayWin, sayGone = conn, win, done
	sayMu.Unlock()
	// The box lives its full time whatever the task's context does (a task's
	// context is canceled the moment the task ends — the box must not vanish
	// with it), unless a new request or answer takes it down first.
	go func() {
		time.Sleep(150 * time.Millisecond)
		select {
		case <-done:
			return
		default:
		}
		_ = paint() // after the map has settled, once more
		select {
		case <-done:
			return
		case <-time.After(time.Duration(seconds) * time.Second):
		}
		sayMu.Lock()
		if sayWin == win {
			_ = xproto.UnmapWindowChecked(conn, win).Check()
			_ = xproto.DestroyWindowChecked(conn, win).Check()
			sayWin, sayConn, sayGone = 0, nil, nil
		}
		sayMu.Unlock()
	}()
	_ = ctx
	return nil
}

var _ = xgb.Get32

// ShowBox draws a highlight box around a rectangle of the screen for the
// given seconds: four thin override-redirect windows (its top, bottom, left
// and right edges) over everything, never taking the focus, taken down by
// themselves. It is how the engine shows where it sees a thing.
func ShowBox(ctx context.Context, r Rect, seconds int) error {
	if seconds < 3 {
		seconds = 3
	}
	conn, err := xconn.Shared(*config.Display)
	if err != nil {
		return err
	}
	setup := xproto.Setup(conn)
	screen := setup.DefaultScreen(conn)
	r = r.Clamp(int(screen.WidthInPixels), int(screen.HeightInPixels))
	if r.Empty() {
		return nil
	}
	const thick = 4
	edges := []Rect{
		{r.X0, r.Y0, r.X1, r.Y0 + thick},
		{r.X0, r.Y1 - thick, r.X1, r.Y1},
		{r.X0, r.Y0, r.X0 + thick, r.Y1},
		{r.X1 - thick, r.Y0, r.X1, r.Y1},
	}
	mask := uint32(xproto.CwBackPixel | xproto.CwOverrideRedirect)
	const colour = 0x002020ff // BGRX: a bright red
	var wins []xproto.Window
	for _, e := range edges {
		if e.W() <= 0 || e.H() <= 0 {
			continue
		}
		win, err := xproto.NewWindowId(conn)
		if err != nil {
			continue
		}
		values := []uint32{colour, 1}
		if err := xproto.CreateWindowChecked(conn, screen.RootDepth, win, screen.Root, int16(e.X0), int16(e.Y0), uint16(e.W()), uint16(e.H()), 0,
			xproto.WindowClassCopyFromParent, screen.RootVisual, mask, values).Check(); err != nil {
			continue
		}
		name := []byte("thunderhead-box")
		_ = xproto.ChangeProperty(conn, xproto.PropModeReplace, win, xproto.AtomWmName, xproto.AtomString, 8, uint32(len(name)), name)
		if err := xproto.MapWindowChecked(conn, win).Check(); err != nil {
			continue
		}
		wins = append(wins, win)
	}
	if len(wins) == 0 {
		return nil
	}
	// Override-redirect: the box never takes the focus (no SetInputFocus:
	// the focused window keeps the keyboard).
	go func() {
		time.Sleep(time.Duration(seconds) * time.Second)
		for _, w := range wins {
			_ = xproto.UnmapWindowChecked(conn, w).Check()
			_ = xproto.DestroyWindowChecked(conn, w).Check()
		}
	}()
	_ = ctx
	return nil
}
