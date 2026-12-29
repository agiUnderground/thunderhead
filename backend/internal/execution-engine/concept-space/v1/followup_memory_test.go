package conceptspace

import (
	"strings"
	"testing"
	"time"
)

func TestCompleteFollowupWithOtherSide(t *testing.T) {
	g := SeedGraph()
	for _, req := range []string{"close the other one", "close the other window"} {
		eff, ok := CompleteFollowupWith(g, nil, req, "close the left window")
		if !ok {
			t.Fatalf("%q: no follow-up resolved", req)
		}
		if !strings.Contains(eff, "window") || !strings.Contains(eff, "right") {
			t.Errorf("%q → %q, want the window on the other side (right)", req, eff)
		}
		res := ResolveLocalCtx(g, eff, ResolveContext{})
		if res == nil || res.ActionID != "act.close" || res.Params["where"] != "right" {
			t.Errorf("%q resolved as %+v", eff, res)
		}
	}
	// Without the previous side there is nothing to take the other of.
	if _, ok := CompleteFollowupWith(g, nil, "close the other window", "close the window"); ok {
		t.Error("'the other one' resolved without knowing which one was meant")
	}
}

func TestCompleteFollowupWithDefiniteSide(t *testing.T) {
	g := SeedGraph()
	eff, ok := CompleteFollowupWith(g, nil, "maximize the one on the left", "close the window")
	if !ok {
		t.Fatal("no follow-up resolved")
	}
	if !strings.Contains(eff, "maximize") || !strings.Contains(eff, "window") || !strings.Contains(eff, "left") {
		t.Fatalf("effective request = %q", eff)
	}
	res := ResolveLocalCtx(g, eff, ResolveContext{})
	if res == nil || res.ActionID != "act.maximize" || res.Params["where"] != "left" {
		t.Fatalf("resolved = %+v", res)
	}
}

func TestCompleteFollowupWithMemoryRef(t *testing.T) {
	g := SeedGraph()
	mem := NewConceptMemory()
	mem.SetFact("last.created", "folder", "My_Project-1", 0.95, "action", 0)
	for _, req := range []string{"close the folder I created", "open the folder I created"} {
		eff, ok := CompleteFollowupWith(g, mem, req, "create a folder named My_Project-1")
		if !ok {
			t.Fatalf("%q: no follow-up resolved", req)
		}
		if !strings.Contains(eff, "My_Project-1") {
			t.Errorf("%q → %q, want the remembered name", req, eff)
		}
		if res := ResolveLocalCtx(g, eff, ResolveContext{}); res == nil {
			t.Errorf("%q → %q does not resolve", req, eff)
		}
	}
	// Without the fact the reference cannot be completed (no guessing).
	if _, ok := CompleteFollowupWith(g, NewConceptMemory(), "close the folder I created", "create a folder"); ok {
		t.Error("completed a reference with nothing remembered")
	}
}

func TestCompleteFollowupWithSameForAndInstead(t *testing.T) {
	g := SeedGraph()
	eff, ok := CompleteFollowupWith(g, nil, "do the same for firefox", "close the terminal")
	if !ok {
		t.Fatal("same-for not completed")
	}
	if res := ResolveLocalCtx(g, eff, ResolveContext{}); res == nil || res.ActionID != "act.close" || res.ConceptID != "app.firefox" {
		t.Errorf("same-for → %q → %+v", eff, res)
	}
	eff, ok = CompleteFollowupWith(g, nil, "use firefox instead", "open the terminal")
	if !ok {
		t.Fatal("instead not completed")
	}
	if res := ResolveLocalCtx(g, eff, ResolveContext{}); res == nil || res.ActionID != "act.open" || res.ConceptID != "app.firefox" {
		t.Errorf("instead → %q → %+v", eff, res)
	}
}

func TestCompleteCorrection(t *testing.T) {
	g := SeedGraph()
	eff, ok := CompleteCorrection(g, "the left one", "close the right window")
	if !ok {
		t.Fatal("correction not completed")
	}
	res := ResolveLocalCtx(g, eff, ResolveContext{})
	if res == nil || res.ActionID != "act.close" || res.Params["where"] != "left" {
		t.Fatalf("correction → %q → %+v", eff, res)
	}
	// A correction that names its own action is taken as it is.
	eff, ok = CompleteCorrection(g, "open firefox", "close the terminal")
	if !ok || eff != "open firefox" {
		t.Fatalf("action correction → %q ok=%v", eff, ok)
	}
}

func TestCompleteAssistWithMemory(t *testing.T) {
	g := SeedGraph()
	mem := NewConceptMemory()
	mem.SetFact("last.created", "folder", "My_Project-1", 0.95, "action", 0)
	eff, ok := completeAssistWith(g, mem, "close the folder I created", "create a folder named My_Project-1", "create a folder named My_Project-1")
	if !ok || !strings.Contains(eff, "My_Project-1") {
		t.Fatalf("assist → %q ok=%v", eff, ok)
	}
	// The plain pronoun assist still works as before.
	eff, ok = completeAssistWith(g, mem, "close it", "open the file manager", "open the file manager")
	if !ok || !strings.Contains(strings.ToLower(eff), "file manager") {
		t.Fatalf("pronoun assist → %q ok=%v", eff, ok)
	}
}

func TestRememberedThingFromSemanticMemory(t *testing.T) {
	mem := NewConceptMemory()
	mem.RememberElement(SemanticElement{
		Kind: ElemValue, Text: "Quarterly_Report", ConceptID: "desktop.file", Importance: 0.8,
		Tier: TierLong, Source: "action", Evidence: []string{"act.create name"},
		LastSeen: time.Now(), FirstSeen: time.Now(), UpdatedAt: time.Now(),
	})
	if got := rememberedThing(mem, "created", "desktop.file"); got != "Quarterly_Report" {
		t.Fatalf("rememberedThing = %q", got)
	}
	if got := rememberedThing(mem, "opened", ""); got != "" {
		t.Fatalf("unexpected remembered opened thing %q", got)
	}
}

func TestClauseContextForTypingAfterTerminal(t *testing.T) {
	g := SeedGraph()
	// "open a terminal, type ls": the second clause has no target of its own
	// and is done on the terminal opened before.
	eff, ok := completeWith(g, "type ls", "terminal", "")
	if !ok {
		t.Fatal("type ls was not completed with the terminal")
	}
	res := ResolveLocalCtx(g, eff, ResolveContext{})
	if res == nil || res.ActionID != "act.type" || res.Params["text"] != "ls" {
		t.Fatalf("type ls in context → %q → %+v", eff, res)
	}
}
