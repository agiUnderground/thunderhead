// Package video streams the session desktop as a delta of changed tiles over
// a WebSocket: a static screen sends nothing and only the parts of the screen
// that changed are encoded (as JPEG tiles) and transmitted.
package video

import (
	"bytes"
	"encoding/binary"
	"image"
	"image/draw"
	"image/jpeg"
)

const (
	// TileSize is the edge length (pixels) of a delta tile.
	TileSize = 64
	// JPEGQuality is the quality used for tile and full-frame JPEGs.
	JPEGQuality = 70

	// fullFrameFraction is the share of tiles that must have changed before
	// the frame is sent whole without even encoding the tiles (a moved window
	// changes far fewer tiles yet its tiles already outweigh one full JPEG).
	fullFrameFraction = 0.35

	// fullFrameByteRatio: when the changed tiles encode to more than this
	// share of the last full frame, one full JPEG is sent instead — every
	// 64x64 tile carries its own JPEG headers, so many tiles cost more bytes
	// (and far more decodes) than the whole screen.
	fullFrameByteRatio = 0.8

	// Binary message kinds (byte 0 of every frame message).
	messageTiles = 1
	messageFull  = 2
)

// Differ keeps the frame last sent to a client and encodes only the tiles
// that changed since then. It is not safe for concurrent use, and it keeps a
// reference to the last frame it was given (screenshots are fresh images on
// every call), so the caller must not reuse or modify it afterwards.
type Differ struct {
	prev      *image.RGBA
	seq       uint32
	width     int
	height    int
	tileSize  int
	fullBytes int // size of the last whole-frame message
}

// NewDiffer returns a Differ that sends a full frame on its first Encode.
func NewDiffer() *Differ {
	return &Differ{tileSize: TileSize}
}

// Reset forgets the last frame, so the next Encode sends a full frame again
// (used for keyframes and after a client side error).
func (d *Differ) Reset() {
	d.prev = nil
}

// Encode returns the next binary message for img, or (nil, false) when the
// frame is unchanged since the last one sent. The message starts with the
// kind byte:
//
//	kind 1 (tiles):  kind(1) seq(4) width(2) height(2) count(2),
//	                 then per tile: x(2) y(2) w(2) h(2) jpegLen(4) jpeg...
//	kind 2 (full):   kind(1) seq(4) width(2) height(2) jpegLen(4) jpeg...
//
// All integers are big-endian.
func (d *Differ) Encode(img image.Image) ([]byte, bool) {
	rgba := asRGBA(img)
	w, h := rgba.Bounds().Dx(), rgba.Bounds().Dy()
	if w == 0 || h == 0 {
		return nil, false
	}
	if d.prev == nil || d.width != w || d.height != h {
		return d.encodeFull(rgba)
	}

	ts := d.tileSize
	if ts <= 0 {
		ts = TileSize
	}
	stride := rgba.Stride
	var changed []tile
	total := 0
	for ty := 0; ty < h; ty += ts {
		th := ts
		if ty+th > h {
			th = h - ty
		}
		for tx := 0; tx < w; tx += ts {
			tw := ts
			if tx+tw > w {
				tw = w - tx
			}
			total++
			if tileChanged(rgba, d.prev, tx, ty, tw, th, stride) {
				changed = append(changed, tile{x: tx, y: ty, w: tw, h: th})
			}
		}
	}
	if len(changed) == 0 {
		return nil, false
	}
	if float64(len(changed)) >= fullFrameFraction*float64(total) {
		return d.encodeFull(rgba)
	}
	msg, ok := d.encodeTiles(rgba, changed)
	if !ok {
		return nil, false
	}
	// Many tiles (a moved window, scrolling) outweigh one full JPEG: the
	// per-tile headers alone add up, and the client would have to decode
	// every tile separately. Fall back to one whole-frame JPEG.
	if d.fullBytes > 0 && float64(len(msg)) > float64(d.fullBytes)*fullFrameByteRatio {
		d.seq-- // the tile frame is dropped, not sent: keep the numbering contiguous
		return d.encodeFull(rgba)
	}
	return msg, true
}

type tile struct {
	x, y, w, h int
}

func tileChanged(cur, prev *image.RGBA, tx, ty, tw, th, stride int) bool {
	rowBytes := tw * 4
	for y := 0; y < th; y++ {
		off := (ty+y)*stride + tx*4
		if !bytes.Equal(cur.Pix[off:off+rowBytes], prev.Pix[off:off+rowBytes]) {
			return true
		}
	}
	return false
}

func (d *Differ) encodeFull(rgba *image.RGBA) ([]byte, bool) {
	var jpg bytes.Buffer
	if err := jpeg.Encode(&jpg, rgba, &jpeg.Options{Quality: JPEGQuality}); err != nil {
		return nil, false
	}
	w, h := rgba.Bounds().Dx(), rgba.Bounds().Dy()
	buf := make([]byte, 13+jpg.Len())
	buf[0] = messageFull
	binary.BigEndian.PutUint32(buf[1:5], d.seq)
	binary.BigEndian.PutUint16(buf[5:7], uint16(w))
	binary.BigEndian.PutUint16(buf[7:9], uint16(h))
	binary.BigEndian.PutUint32(buf[9:13], uint32(jpg.Len()))
	copy(buf[13:], jpg.Bytes())

	d.seq++
	d.prev = rgba
	d.width, d.height = w, h
	d.fullBytes = len(buf)
	return buf, true
}

func (d *Differ) encodeTiles(rgba *image.RGBA, tiles []tile) ([]byte, bool) {
	var buf bytes.Buffer
	var header [11]byte
	header[0] = messageTiles
	binary.BigEndian.PutUint32(header[1:5], d.seq)
	binary.BigEndian.PutUint16(header[5:7], uint16(d.width))
	binary.BigEndian.PutUint16(header[7:9], uint16(d.height))
	binary.BigEndian.PutUint16(header[9:11], uint16(len(tiles)))
	buf.Write(header[:])

	var jpg bytes.Buffer
	var tileHeader [12]byte
	for _, t := range tiles {
		rect := image.Rect(t.x, t.y, t.x+t.w, t.y+t.h)
		jpg.Reset()
		if err := jpeg.Encode(&jpg, rgba.SubImage(rect), &jpeg.Options{Quality: JPEGQuality}); err != nil {
			return nil, false
		}
		binary.BigEndian.PutUint16(tileHeader[0:2], uint16(t.x))
		binary.BigEndian.PutUint16(tileHeader[2:4], uint16(t.y))
		binary.BigEndian.PutUint16(tileHeader[4:6], uint16(t.w))
		binary.BigEndian.PutUint16(tileHeader[6:8], uint16(t.h))
		binary.BigEndian.PutUint32(tileHeader[8:12], uint32(jpg.Len()))
		buf.Write(tileHeader[:])
		buf.Write(jpg.Bytes())
	}

	d.seq++
	d.prev = rgba
	return buf.Bytes(), true
}

// asRGBA returns img as a tightly packed *image.RGBA (no copy when img
// already is one, as screenshots are).
func asRGBA(img image.Image) *image.RGBA {
	if r, ok := img.(*image.RGBA); ok {
		b := r.Bounds()
		if b.Min == (image.Point{}) && r.Stride == b.Dx()*4 {
			return r
		}
	}
	b := img.Bounds()
	r := image.NewRGBA(image.Rect(0, 0, b.Dx(), b.Dy()))
	draw.Draw(r, r.Bounds(), img, b.Min, draw.Src)
	return r
}
