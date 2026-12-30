package conceptspace

import (
	"context"
	"image"
	"testing"
)

// A requirement on a concept is satisfied by the evidence of a kind of it
// (a menu requirement by an applications menu) — generalisation in the
// evaluator — while a generic hub with many kinds is not expanded.
func TestRequirementSatisfiedBySubkindEvidence(t *testing.T) {
	s := newTestSpace(t)
	g := s.graph
	g.AddConcept(&Concept{ID: "tk.parent", Name: "parent", Kind: KindDesktop, Probers: []string{"pixel.color"}})
	g.AddConcept(&Concept{ID: "tk.child", Name: "child", Kind: KindDesktop})
	g.AddEdge("tk.child", "tk.parent", RelIsA, 0.95, nil)
	g.AddConcept(&Concept{ID: "tk.thing", Name: "thing", Kind: KindDesktop})
	edge := g.AddEdge("tk.thing", "tk.parent", RelHasPart, 0.9, nil)

	img := newSynthScreen(1920, 1080).img
	obs := s.NewObservation(img, "", image.Point{}, false, 0)
	rect := Rect{100, 100, 300, 200}
	obs.Add(&Evidence{ConceptID: "tk.child", ProberID: "test", Conf: 0.9, Rect: rect})
	inst := &Instance{ConceptID: "tk.thing", Rect: rect}
	conf, evids, _ := s.NewEvaluator(obs).check(context.Background(), inst, edge)
	if conf < 0.8 || len(evids) == 0 {
		t.Fatalf("requirement not satisfied by subkind evidence: conf=%.2f evids=%d", conf, len(evids))
	}

	// A hub with many kinds is not generalised: an "information" requirement is
	// not met by a random piece of information anywhere on the screen.
	g.AddConcept(&Concept{ID: "tk.hub", Name: "hub", Kind: KindAbstract, Probers: []string{"pixel.color"}})
	var kids []*Concept
	for _, n := range []string{"tk.k1", "tk.k2", "tk.k3", "tk.k4", "tk.k5", "tk.k6", "tk.k7", "tk.k8", "tk.k9", "tk.k10", "tk.k11", "tk.k12", "tk.k13"} {
		kids = append(kids, g.AddConcept(&Concept{ID: n, Name: n, Kind: KindAbstract}))
	}
	for _, k := range kids {
		g.AddEdge(k.ID, "tk.hub", RelIsA, 0.95, nil)
	}
	if subs := g.Subkinds("tk.hub"); len(subs) > 12 {
		t.Fatalf("Subkinds cap not applied: %d", len(subs))
	}
	g.AddConcept(&Concept{ID: "tk.thing2", Name: "thing2", Kind: KindDesktop})
	hubEdge := g.AddEdge("tk.thing2", "tk.hub", RelHasPart, 0.9, nil)
	obs2 := s.NewObservation(newSynthScreen(1920, 1080).withPanel().img, "", image.Point{}, false, 0)
	obs2.Add(&Evidence{ConceptID: "tk.k13", ProberID: "test", Conf: 0.9, Rect: Rect{0, 0, 1000, 27}})
	inst2 := &Instance{ConceptID: "tk.thing2", Rect: Rect{0, 0, 1000, 27}}
	conf2, _, _ := s.NewEvaluator(obs2).check(context.Background(), inst2, hubEdge)
	if conf2 > 0.5 {
		t.Fatalf("a many-kinded hub must not be satisfied by one of its kinds: conf=%.2f", conf2)
	}
}
