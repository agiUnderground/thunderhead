package conceptspace

import (
	"image"
	"image/color"
	"sync"
	"testing"
)

// The crash watch evaluates its own observation on a background goroutine
// while a task starting at the same moment probes the frame the engine sees
// as the latest one. A shared observation's evidence map is read by one and
// written by the other: every access takes the observation's lock (an
// unlocked read of the map next to an Add was a fatal "concurrent map read
// and map write" that killed the server mid-task).
func TestObservationEvidenceConcurrentAccess(t *testing.T) {
	s := newTestSpace(t)
	img := image.NewRGBA(image.Rect(0, 0, 64, 48))
	for y := 0; y < 48; y++ {
		for x := 0; x < 64; x++ {
			img.Set(x, y, color.RGBA{0x2f, 0x3a, 0x52, 255})
		}
	}
	obs := s.NewPrivateObservation(img, "")
	var wg sync.WaitGroup
	for g := 0; g < 6; g++ {
		wg.Add(1)
		go func(g int) {
			defer wg.Done()
			for i := 0; i < 200; i++ {
				if g%2 == 0 {
					obs.Add(&Evidence{ConceptID: "desktop.label", ProberID: "test", Conf: 0.7, Rect: Rect{X0: 1, Y0: 1, X1: 20, Y1: 10}})
					obs.Add(&Evidence{ConceptID: CPanel, ProberID: "test", Conf: 0.7, Rect: Rect{X0: 0, Y0: 0, X1: 64, Y1: 8}})
				} else {
					_ = obs.Evidence("desktop.label")
					_ = obs.Evidence(CPanel)
					_ = obs.EvidenceCount()
					obs.Rerun("test")
					obs.MarkRan("test|x", ProberRun{ProberID: "test"})
					_ = obs.Ran("test|x")
				}
			}
		}(g)
	}
	wg.Wait()
}
