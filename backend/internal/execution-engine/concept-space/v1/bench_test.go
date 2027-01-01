package conceptspace

// Benchmark suite for the concept-space execution engine.
//
// The workloads are synthetic and deterministic (no X server, no clock, no
// network), so numbers from two builds — or from a port of the engine to
// another language — are directly comparable:
//
//	./bench.sh                                  # all of them + machine info
//	go test -run '^$' -bench . -benchmem ./internal/execution-engine/concept-space/v1/
//
// In order of what matters most in live use:
//
//	BenchmarkObserveDesktop      one full observation of a 1920x1080 desktop
//	BenchmarkObserveBrowserPage  one full observation of a maximised browser page
//	BenchmarkPageTextProber      the page text/links/buttons prober alone (pixel.page-text)
//	BenchmarkReadLine            the letter reader on one rendered line (pixel.letters)
//	BenchmarkRegionEntropy       region entropy sampling over a full frame
//	BenchmarkResolveLocal        request -> concept/action/params resolution
//	BenchmarkParseSemantics      semantic frame parsing of a request
//	BenchmarkRunCloseWindowTask  one whole task on a fake desktop (observe/act/verify)

import (
	"context"
	"image"
	"image/color"
	"io"
	"log"
	"os"
	"strings"
	"testing"
	"time"

	"golang.org/x/image/font"
	"golang.org/x/image/font/opentype"
	"golang.org/x/image/math/fixed"
)

// benchPrompts are representative requests across the engine's areas
// (menus, windows, workspace, calculator, browser page, tabs, terminal,
// files, follow-ups) used by the resolution and semantics benchmarks.
var benchPrompts = []string{
	"open a calculator",
	"press 77832 on calc",
	"close right calc",
	"move calculators side by side",
	"move the left calculator window to the right side, where entropy is low",
	"open applications menu->settings",
	"open the applications menu",
	"select worksp 1",
	"open terminal and ping 9.9.9.9",
	"in terminal, list files but arrange them in table",
	"click on the button amd64",
	"press on the orange button amd64",
	"click on checksum link, sha512 one",
	"open the download page",
	"go to freebsd.org",
	"click on About",
	"click the first result",
	"open the first result",
	"close all tabs except the active one",
	"close previous three tabs",
	"open a new tab and go to wikipedia.org",
	"show me where you see freeBSD text on the screen",
	"unpack downloaded archive",
	"exit repl",
	"open neovim",
	"create new dir on desktop named foo",
	"change background color to orange",
	"what does the calculator show?",
	"which window is active?",
	"what is the date?",
}

func benchOpenSpace(b *testing.B) *Space {
	b.Helper()
	s, err := openTestSpace("1920x1080")
	if err != nil {
		b.Fatalf("open space: %v", err)
	}
	b.Cleanup(func() { _ = s.Close() })
	return s
}

// TestMain silences the concept-space log lines while benchmarks run, so a
// log line printed mid-run cannot split a benchmark result line. The test
// flags are not parsed yet when TestMain runs, so look at os.Args directly.
func TestMain(m *testing.M) {
	for i, a := range os.Args[1:] {
		if v, ok := strings.CutPrefix(a, "-test.bench="); ok && v != "" {
			log.SetOutput(io.Discard)
		} else if a == "-test.bench" && i+1 < len(os.Args)-1 && os.Args[i+2] != "" {
			log.SetOutput(io.Discard)
		}
	}
	os.Exit(m.Run())
}

func benchFont() []byte {
	for _, p := range []string{
		"/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
		"/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
	} {
		if raw, err := os.ReadFile(p); err == nil && len(raw) > 0 {
			return raw
		}
	}
	return nil
}

func benchFace(f *opentype.Font, px int) font.Face {
	face, err := opentype.NewFace(f, &opentype.FaceOptions{Size: float64(px), DPI: 72, Hinting: font.HintingNone})
	if err != nil {
		panic(err)
	}
	return face
}

func benchDraw(face font.Face, img *image.RGBA, col color.RGBA, text string, x, y int) Rect {
	adv := face.Metrics().Ascent.Ceil()
	d := &font.Drawer{Dst: img, Face: face, Src: image.NewUniform(col)}
	d.Dot = fixed.P(x, y+adv)
	d.DrawString(text)
	m := d.MeasureString(text)
	return Rect{X0: x, Y0: y, X1: x + m.Ceil(), Y1: y + adv + 4}
}

// benchDesktopScreen paints a 1920x1080 desktop: panel with the applications
// button, two windows with title bars and window buttons, and a couple of
// desktop labels.
func benchDesktopScreen(b *testing.B) *image.RGBA {
	img := newSynthScreen(1920, 1080).withPanel().withApplicationsButton().withWindow(Rect{160, 180, 900, 760}).withWindow(Rect{1040, 260, 1500, 720}).img
	if raw := benchFont(); raw != nil {
		f, err := opentype.Parse(raw)
		if err == nil {
			face := benchFace(f, 13)
			benchDraw(face, img, color.RGBA{30, 30, 30, 255}, "Terminal - root@host: ~", 200, 700)
			benchDraw(face, img, color.RGBA{30, 30, 30, 255}, "calculator", 1100, 650)
			_ = face.Close()
		}
	}
	return img
}

// benchBrowserPageScreen paints a maximised browser window: a page with a
// coloured navigation bar, a heading, a row of three gold buttons and a
// three-column paragraph row — the layout of a real wide site.
func benchBrowserPageScreen(b *testing.B) *image.RGBA {
	img := newSynthScreen(1920, 1080).img
	fill(img, Rect{0, 0, 1920, 1080}, color.RGBA{255, 255, 255, 255})
	fill(img, Rect{0, 27, 1920, 61}, color.RGBA{211, 227, 253, 255})  // tab strip
	fill(img, Rect{0, 61, 1920, 105}, color.RGBA{240, 240, 240, 255}) // toolbar
	fill(img, Rect{100, 70, 1400, 98}, color.RGBA{255, 255, 255, 255})
	fill(img, Rect{0, 110, 1920, 142}, color.RGBA{171, 43, 40, 255}) // nav bar
	raw := benchFont()
	if raw == nil {
		return img
	}
	f, err := opentype.Parse(raw)
	if err != nil {
		return img
	}
	small, big := benchFace(f, 14), benchFace(f, 20)
	benchDraw(small, img, color.RGBA{40, 40, 40, 255}, "The FreeBSD Project - Chromium", 72, 38)
	benchDraw(small, img, color.RGBA{40, 40, 40, 255}, "freebsd.org", 150, 78)
	benchDraw(small, img, color.RGBA{255, 255, 255, 255}, "Documentation", 300, 116)
	benchDraw(small, img, color.RGBA{171, 43, 40, 255}, "Donate", 1462, 117)
	benchDraw(big, img, color.RGBA{34, 34, 34, 255}, "Download FreeBSD 15.2", 830, 300)
	gold, red := color.RGBA{250, 204, 46, 255}, color.RGBA{153, 0, 0, 255}
	x := 480
	for _, btn := range []struct {
		text string
		w    int
	}{{"amd64", 62}, {"aarch64", 74}, {"other", 56}} {
		fill(img, Rect{x, 420, x + btn.w, 446}, gold)
		benchDraw(small, img, red, btn.text, x+8, 424)
		x += btn.w + 6
	}
	for col := 0; col < 3; col++ {
		for line := 0; line < 4; line++ {
			txt := []string{"FreeBSD is widely recognized", "for its network performance", "hypervisor support", "and stability at scale"}[line]
			benchDraw(small, img, color.RGBA{50, 50, 50, 255}, txt, 300+col*540, 520+line*24)
		}
	}
	_ = small.Close()
	_ = big.Close()
	return img
}

func benchObservation(b *testing.B, s *Space, img *image.RGBA, winJSON string) *Observation {
	b.Helper()
	return s.NewObservation(img, winJSON, image.Point{}, false, 0)
}

func benchBrowserWindowJSON() string {
	return browserX11JSON(7, "The FreeBSD Project - Chromium", "Chromium-browser", true, Rect{0, 27, 1920, 1080})
}

// BenchmarkObserveDesktop measures one full observation (every prober and
// evaluator) of a 1920x1080 desktop with two windows.
func BenchmarkObserveDesktop(b *testing.B) {
	s := benchOpenSpace(b)
	img := benchDesktopScreen(b)
	r := NewRunner(RunnerDeps{Space: s, TaskID: "bench", Request: "what is on the screen?",
		Reporter: &fakeReporter{}, Actuator: &fakeActuator{}, NoSentinel: true,
		Capture: func(context.Context) (image.Image, error) { return img, nil },
		Windows: func(context.Context) (string, error) { return "", nil }})
	ctx := context.Background()
	_ = r.observe(ctx, true) // warm-up: reference glyph bank, caches
	b.ResetTimer()
	for i := 0; i < b.N; i++ {
		if obs := r.observe(ctx, true); obs == nil {
			b.Fatal("no observation")
		}
	}
}

// BenchmarkObserveBrowserPage measures one full observation of a maximised
// 1920x1080 browser page (page text prober + browser chrome + everything else).
func BenchmarkObserveBrowserPage(b *testing.B) {
	s := benchOpenSpace(b)
	img := benchBrowserPageScreen(b)
	win := benchBrowserWindowJSON()
	r := NewRunner(RunnerDeps{Space: s, TaskID: "bench", Request: "show me where you see FreeBSD text",
		Reporter: &fakeReporter{}, Actuator: &fakeActuator{}, NoSentinel: true,
		Capture: func(context.Context) (image.Image, error) { return img, nil },
		Windows: func(context.Context) (string, error) { return win, nil }})
	ctx := context.Background()
	_ = r.observe(ctx, true) // warm-up: reference glyph bank, caches
	b.ResetTimer()
	for i := 0; i < b.N; i++ {
		if obs := r.observe(ctx, true); obs == nil {
			b.Fatal("no observation")
		}
	}
}

// BenchmarkPageTextProber measures the page text prober alone on the wide
// page (rows, bars, buttons, links).
func BenchmarkPageTextProber(b *testing.B) {
	s := benchOpenSpace(b)
	img := benchBrowserPageScreen(b)
	page := Rect{0, 105, 1920, 1080}
	{ // warm-up (glyph bank, caches)
		obs := s.NewObservation(img, "", image.Point{}, false, 0)
		_, _ = (pageTextProber{}).Probe(context.Background(), obs, &Pixels{obs: obs, prober: "pixel.page-text"}, Scope{Space: s, Rect: page, ConceptID: "web.page.button"})
	}
	b.ResetTimer()
	for i := 0; i < b.N; i++ {
		obs := s.NewObservation(img, "", image.Point{}, false, 0)
		px := &Pixels{obs: obs, prober: "pixel.page-text"}
		if _, err := (pageTextProber{}).Probe(context.Background(), obs, px, Scope{Space: s, Rect: page, ConceptID: "web.page.button"}); err != nil {
			b.Fatal(err)
		}
	}
}

// BenchmarkReadLine measures the letter reader on one rendered line of text.
func BenchmarkReadLine(b *testing.B) {
	s := benchOpenSpace(b)
	img := benchBrowserPageScreen(b)
	obs := s.NewObservation(img, "", image.Point{}, false, 0)
	px := &Pixels{obs: obs, prober: "pixel.letters"}
	vocab := s.words()
	line := Rect{826, 302, 1130, 334}
	_ = readLine(px, line, vocab) // warm-up: reference glyph bank, caches
	b.ResetTimer()
	for i := 0; i < b.N; i++ {
		rd := readLine(px, line, vocab)
		if strings.TrimSpace(rd.Text) == "" {
			b.Fatal("the line read as empty")
		}
	}
}

// BenchmarkRegionEntropy measures entropy sampling over a full 1920x1080
// frame (used by the sentinel and the probers' region checks).
func BenchmarkRegionEntropy(b *testing.B) {
	s := benchOpenSpace(b)
	obs := s.NewObservation(benchDesktopScreen(b), "", image.Point{}, false, 0)
	b.ResetTimer()
	for i := 0; i < b.N; i++ {
		_ = RegionEntropy(obs, Rect{0, 0, 1920, 1080}, 8)
	}
}

// BenchmarkResolveLocal measures request -> concept/action/params resolution
// on a browser page shown (the common context in live use).
func BenchmarkResolveLocal(b *testing.B) {
	s := benchOpenSpace(b)
	rc := browserPageCtx()
	for _, p := range benchPrompts {
		_ = ResolveLocalCtx(s.graph, p, rc) // warm-up: compiled patterns, fuzzy caches
	}
	b.ResetTimer()
	for i := 0; i < b.N; i++ {
		for _, p := range benchPrompts {
			_ = ResolveLocalCtx(s.graph, p, rc)
		}
	}
}

// BenchmarkParseSemantics measures semantic frame parsing of a request.
func BenchmarkParseSemantics(b *testing.B) {
	s := benchOpenSpace(b)
	for _, p := range benchPrompts {
		_ = ParseSemantics(s.graph, p) // warm-up
	}
	b.ResetTimer()
	for i := 0; i < b.N; i++ {
		for _, p := range benchPrompts {
			_ = ParseSemantics(s.graph, p)
		}
	}
}

// BenchmarkRunCloseWindowTask measures one whole task end to end against the
// fake desktop: observe, recognise, act, verify ("close the calculator" with a
// terminal and a calculator on screen). It includes the fake desktop's own
// screen painting.
func BenchmarkRunCloseWindowTask(b *testing.B) {
	s := benchOpenSpace(b)
	ctx := context.Background()
	runOnce := func() {
		d := newWD()
		d.docks = []Rect{{0, 1032, 1920, 1080}}
		d.add(&wdWin{id: 301, title: "Terminal - root@host: ~", class: "Xfce4-terminal", instance: "xfce4-terminal", rect: Rect{100, 100, 900, 700}})
		d.add(&wdWin{id: 302, title: "calculator", class: "Galculator", instance: "galculator", rect: Rect{1000, 300, 1350, 700}, active: true})
		act := &wdActuator{fakeActuator: fakeActuator{}, d: d}
		r := NewRunner(RunnerDeps{Space: s, TaskID: "bench-close", Request: "close the calculator", Reporter: &fakeReporter{}, Actuator: act, NoSentinel: true,
			Capture:  func(context.Context) (image.Image, error) { return d.screen(), nil },
			Windows:  func(context.Context) (string, error) { return d.windowsJSON(), nil },
			PollBase: time.Millisecond, PollMax: 2 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 60 * time.Second})
		_ = r.Run(ctx)
	}
	runOnce() // warm-up
	b.ResetTimer()
	for i := 0; i < b.N; i++ {
		runOnce()
	}
}
