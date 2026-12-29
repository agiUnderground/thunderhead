package video

import (
	"bytes"
	"image"
	"image/color"
	"image/jpeg"
	"testing"
)

// TestSubImageJPEGContent guards the tile encoder: jpeg.Encode on an
// image.RGBA.SubImage (tiles are sub-images at non-zero origins) must encode
// that exact region, not something shifted to the frame's top-left.
func TestSubImageJPEGContent(t *testing.T) {
	const W, H = 1920, 1080
	src := image.NewRGBA(image.Rect(0, 0, W, H))
	for y := 0; y < H; y++ {
		for x := 0; x < W; x++ {
			// distinct block colors: red = x, green = y
			src.SetRGBA(x, y, color.RGBA{R: uint8(x / 8), G: uint8(y / 8), B: uint8((x + y) / 8), A: 255})
		}
	}
	for _, rect := range []image.Rectangle{
		image.Rect(0, 0, 64, 64),
		image.Rect(960, 0, 1024, 64),
		image.Rect(64, 512, 128, 576),
		image.Rect(1856, 1016, 1920, 1080),
	} {
		var buf bytes.Buffer
		if err := jpeg.Encode(&buf, src.SubImage(rect), &jpeg.Options{Quality: 95}); err != nil {
			t.Fatal(err)
		}
		dec, err := jpeg.Decode(&buf)
		if err != nil {
			t.Fatal(err)
		}
		if dec.Bounds().Dx() != rect.Dx() || dec.Bounds().Dy() != rect.Dy() {
			t.Fatalf("rect %v: decoded size %v", rect, dec.Bounds())
		}
		for _, p := range []image.Point{{0, 0}, {rect.Dx() / 2, rect.Dy() / 2}, {rect.Dx() - 1, rect.Dy() - 1}} {
			want := src.RGBAAt(rect.Min.X+p.X, rect.Min.Y+p.Y)
			r, g, b, _ := dec.At(dec.Bounds().Min.X+p.X, dec.Bounds().Min.Y+p.Y).RGBA()
			if absInt(int(r>>8)-int(want.R)) > 12 || absInt(int(g>>8)-int(want.G)) > 12 || absInt(int(b>>8)-int(want.B)) > 12 {
				t.Fatalf("rect %v pixel %v: got (%d,%d,%d) want %v", rect, p, r>>8, g>>8, b>>8, want)
			}
		}
	}
}

func absInt(x int) int {
	if x < 0 {
		return -x
	}
	return x
}
