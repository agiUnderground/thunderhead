package video

import (
	"encoding/binary"
	"image"
	"image/color"
	"testing"
)

func newFrame(w, h int, fill color.RGBA) *image.RGBA {
	img := image.NewRGBA(image.Rect(0, 0, w, h))
	for y := 0; y < h; y++ {
		for x := 0; x < w; x++ {
			img.SetRGBA(x, y, fill)
		}
	}
	return img
}

func parseHeader(t *testing.T, msg []byte) (kind byte, width, height uint16, count uint16) {
	t.Helper()
	if len(msg) < 9 {
		t.Fatalf("message too short: %d bytes", len(msg))
	}
	kind = msg[0]
	width = binary.BigEndian.Uint16(msg[5:7])
	height = binary.BigEndian.Uint16(msg[7:9])
	if kind == messageTiles {
		if len(msg) < 11 {
			t.Fatalf("tile message too short: %d bytes", len(msg))
		}
		count = binary.BigEndian.Uint16(msg[9:11])
	}
	return
}

func TestDifferFirstFrameIsFull(t *testing.T) {
	d := NewDiffer()
	img := newFrame(200, 150, color.RGBA{R: 10, G: 20, B: 30, A: 255})
	msg, ok := d.Encode(img)
	if !ok {
		t.Fatal("first frame must be sent")
	}
	kind, w, h, _ := parseHeader(t, msg)
	if kind != messageFull {
		t.Fatalf("kind = %d, want full (%d)", kind, messageFull)
	}
	if w != 200 || h != 150 {
		t.Fatalf("size = %dx%d, want 200x150", w, h)
	}
	if len(msg) <= 13 {
		t.Fatalf("expected JPEG payload after header, got %d bytes", len(msg))
	}
}

func TestDifferUnchangedFrameIsSkipped(t *testing.T) {
	d := NewDiffer()
	frame := newFrame(128, 128, color.RGBA{R: 1, G: 2, B: 3, A: 255})
	if _, ok := d.Encode(frame); !ok {
		t.Fatal("first frame must be sent")
	}
	// A fresh image with identical pixels is not a change.
	same := newFrame(128, 128, color.RGBA{R: 1, G: 2, B: 3, A: 255})
	if msg, ok := d.Encode(same); ok {
		t.Fatalf("identical frame must be skipped, got %d bytes", len(msg))
	}
}

func TestDifferSendsOnlyChangedTiles(t *testing.T) {
	d := NewDiffer()
	frame := newFrame(256, 256, color.RGBA{R: 5, G: 5, B: 5, A: 255})
	if _, ok := d.Encode(frame); !ok {
		t.Fatal("first frame must be sent")
	}

	// Change one pixel inside one 64px tile (tile column 1, row 2).
	next := newFrame(256, 256, color.RGBA{R: 5, G: 5, B: 5, A: 255})
	next.SetRGBA(70, 140, color.RGBA{R: 200, G: 0, B: 0, A: 255})
	msg, ok := d.Encode(next)
	if !ok {
		t.Fatal("changed frame must be sent")
	}
	kind, w, h, count := parseHeader(t, msg)
	if kind != messageTiles {
		t.Fatalf("kind = %d, want tiles (%d)", kind, messageTiles)
	}
	if w != 256 || h != 256 {
		t.Fatalf("size = %dx%d, want 256x256", w, h)
	}
	if count != 1 {
		t.Fatalf("tile count = %d, want 1", count)
	}
	x := binary.BigEndian.Uint16(msg[11:13])
	y := binary.BigEndian.Uint16(msg[13:15])
	tw := binary.BigEndian.Uint16(msg[15:17])
	th := binary.BigEndian.Uint16(msg[17:19])
	jlen := binary.BigEndian.Uint32(msg[19:23])
	if x != 64 || y != 128 || tw != 64 || th != 64 {
		t.Fatalf("tile = (%d,%d %dx%d), want (64,128 64x64)", x, y, tw, th)
	}
	if jlen == 0 || int(23+jlen) != len(msg) {
		t.Fatalf("jpeg length %d does not match message size %d", jlen, len(msg))
	}
	// The JPEG payload starts with the JPEG SOI marker.
	if msg[23] != 0xFF || msg[24] != 0xD8 {
		t.Fatalf("tile payload is not a JPEG: %x", msg[23:25])
	}
}

func TestDifferFallsBackToFullFrameWhenMostlyChanged(t *testing.T) {
	d := NewDiffer()
	frame := newFrame(256, 256, color.RGBA{R: 0, G: 0, B: 0, A: 255})
	if _, ok := d.Encode(frame); !ok {
		t.Fatal("first frame must be sent")
	}
	// Invert the whole frame: every tile changed.
	next := newFrame(256, 256, color.RGBA{R: 255, G: 255, B: 255, A: 255})
	msg, ok := d.Encode(next)
	if !ok {
		t.Fatal("changed frame must be sent")
	}
	kind, _, _, _ := parseHeader(t, msg)
	if kind != messageFull {
		t.Fatalf("kind = %d, want full (%d)", kind, messageFull)
	}
}

func TestDifferResetForcesFullFrame(t *testing.T) {
	d := NewDiffer()
	frame := newFrame(64, 64, color.RGBA{R: 9, G: 9, B: 9, A: 255})
	if _, ok := d.Encode(frame); !ok {
		t.Fatal("first frame must be sent")
	}
	d.Reset()
	msg, ok := d.Encode(newFrame(64, 64, color.RGBA{R: 9, G: 9, B: 9, A: 255}))
	if !ok {
		t.Fatal("frame after Reset must be sent")
	}
	if kind, _, _, _ := parseHeader(t, msg); kind != messageFull {
		t.Fatalf("kind = %d, want full (%d)", kind, messageFull)
	}
}

func TestDifferSizeChangeSendsFullFrame(t *testing.T) {
	d := NewDiffer()
	if _, ok := d.Encode(newFrame(100, 100, color.RGBA{A: 255})); !ok {
		t.Fatal("first frame must be sent")
	}
	msg, ok := d.Encode(newFrame(120, 100, color.RGBA{A: 255}))
	if !ok {
		t.Fatal("resized frame must be sent")
	}
	kind, w, h, _ := parseHeader(t, msg)
	if kind != messageFull || w != 120 || h != 100 {
		t.Fatalf("got kind=%d size=%dx%d, want full 120x100", kind, w, h)
	}
}

func TestDifferFallsBackToFullFrameWhenTilesOutweighIt(t *testing.T) {
	d := NewDiffer()
	// A mostly flat screen: its whole-frame JPEG is tiny.
	flat := newFrame(512, 512, color.RGBA{R: 40, G: 60, B: 90, A: 255})
	if msg, ok := d.Encode(flat); !ok || msg[0] != messageFull {
		t.Fatalf("first frame must be full, got ok=%v kind=%d", ok, msg)
	}
	// Change four tiles (far fewer than the 35% threshold) with noisy pixels:
	// their tile JPEGs outweigh the tiny full frame.
	next := newFrame(512, 512, color.RGBA{R: 40, G: 60, B: 90, A: 255})
	for _, origin := range [][2]int{{0, 0}, {64, 0}, {0, 64}, {64, 64}} {
		for y := origin[1]; y < origin[1]+64; y++ {
			for x := origin[0]; x < origin[0]+64; x++ {
				next.SetRGBA(x, y, color.RGBA{R: uint8(x * 7), G: uint8(y * 11), B: uint8(x ^ y), A: 255})
			}
		}
	}
	msg, ok := d.Encode(next)
	if !ok {
		t.Fatal("changed frame must be sent")
	}
	kind, _, _, _ := parseHeader(t, msg)
	if kind != messageFull {
		t.Fatalf("kind = %d, want full (%d) when tile bytes outweigh the full frame", kind, messageFull)
	}
}

func TestDifferKeepsTilesForSmallChangeOnBusyScreen(t *testing.T) {
	d := NewDiffer()
	// Busy screen: a full frame is large, so a two-tile change stays tiles.
	busy := newFrame(512, 512, color.RGBA{R: 30, G: 30, B: 30, A: 255})
	for y := 0; y < 512; y++ {
		for x := 0; x < 512; x++ {
			busy.SetRGBA(x, y, color.RGBA{R: uint8(x * 13), G: uint8(y * 7), B: uint8((x * y) % 251), A: 255})
		}
	}
	if _, ok := d.Encode(busy); !ok {
		t.Fatal("first frame must be sent")
	}
	next := image.NewRGBA(busy.Bounds())
	copy(next.Pix, busy.Pix)
	for y := 64; y < 128; y++ {
		for x := 64; x < 128; x++ {
			next.SetRGBA(x, y, color.RGBA{R: 255, G: 255, B: 255, A: 255})
		}
	}
	msg, ok := d.Encode(next)
	if !ok {
		t.Fatal("changed frame must be sent")
	}
	if kind, _, _, count := parseHeader(t, msg); kind != messageTiles || count != 1 {
		t.Fatalf("got kind=%d count=%d, want tiles with 1 tile", kind, count)
	}
}
