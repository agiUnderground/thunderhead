package conceptspace

import (
	"fmt"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func TestRememberElementDedupAndReinforce(t *testing.T) {
	m := NewConceptMemory()
	el := m.RememberElement(SemanticElement{Kind: ElemPreference, Text: "I prefer Firefox", Importance: 0.7})
	if el == nil || el.Key == "" || el.Count != 1 || el.Tier != TierLong || !el.ExpiresAt.IsZero() {
		t.Fatalf("first remember = %+v", el)
	}
	again := m.RememberElement(SemanticElement{Kind: ElemPreference, Text: "I prefer Firefox", Importance: 0.7, TaskIDs: []string{"t2"}})
	if again == nil || again.Key != el.Key || again.Count != 2 {
		t.Fatalf("reinforced remember = %+v (first %+v)", again, el)
	}
	if again.Importance < el.Importance {
		t.Fatalf("repetition must not lower importance: %v -> %v", el.Importance, again.Importance)
	}
	if got := m.ElementsOfKind(ElemPreference); len(got) != 1 {
		t.Fatalf("the same preference stored twice: %+v", got)
	}
	if got := m.ElementsOfKind(ElemPreference)[0]; len(got.TaskIDs) != 1 || got.TaskIDs[0] != "t2" {
		t.Fatalf("task ids merged = %+v", got.TaskIDs)
	}
}

func TestRememberElementTiersAndExpiry(t *testing.T) {
	m := NewConceptMemory()
	low := m.RememberElement(SemanticElement{Kind: ElemFact, Text: "a passing thought", Importance: 0.2})
	if low.Tier != TierWorking || low.ExpiresAt.IsZero() {
		t.Fatalf("low importance element = %+v", low)
	}
	high := m.RememberElement(SemanticElement{Kind: ElemPreference, Text: "I always want dark mode", Importance: 0.8})
	if high.Tier != TierLong || !high.ExpiresAt.IsZero() {
		t.Fatalf("high importance element = %+v", high)
	}
	short := m.RememberElement(SemanticElement{Kind: ElemFact, Text: "the current tab", Importance: 0.6, Tier: TierShort})
	if short.Tier != TierShort || short.ExpiresAt.IsZero() {
		t.Fatalf("explicit short term element = %+v", short)
	}
	// A long-term element mentioned again as short-lived stays long-term.
	m.RememberElement(SemanticElement{Kind: ElemPreference, Text: "I always want dark mode", Importance: 0.5, Tier: TierShort})
	if got, ok := m.RecentElement(high.Key); !ok || got.Tier != TierLong || !got.ExpiresAt.IsZero() {
		t.Fatalf("downgraded durable element = %+v", got)
	}
	// Expired elements disappear from recall and snapshots.
	expired := m.RememberElement(SemanticElement{Kind: ElemFact, Text: "a stale note", Importance: 0.5, Tier: TierShort})
	m.mu.Lock()
	m.elements[expired.Key].ExpiresAt = time.Now().Add(-time.Minute)
	m.mu.Unlock()
	for _, el := range m.RecallElements("stale note", 10) {
		if el.Key == expired.Key {
			t.Fatalf("expired element recalled: %+v", el)
		}
	}
	for _, el := range m.Snapshot().Elements {
		if el.Key == expired.Key {
			t.Fatalf("expired element in snapshot: %+v", el)
		}
	}
}

func TestRecallElementsRanking(t *testing.T) {
	m := NewConceptMemory()
	m.RememberElement(SemanticElement{Kind: ElemValue, Text: "the backup folder is Documents/Backups", Importance: 0.6})
	m.RememberElement(SemanticElement{Kind: ElemPreference, Text: "I prefer Firefox", Importance: 0.85})
	m.RememberElement(SemanticElement{Kind: ElemConstraint, Text: "never close the terminal", Importance: 0.9})
	m.RememberElement(SemanticElement{Kind: ElemGoal, Text: "organize my files", Importance: 0.85})
	if got := m.RecallElements("backup folder", 2); len(got) == 0 || !strings.Contains(got[0].Text, "backup") {
		t.Fatalf("recall backup = %+v", got)
	}
	if got := m.RecallElements("firefox", 2); len(got) == 0 || !strings.Contains(got[0].Text, "Firefox") {
		t.Fatalf("recall firefox = %+v", got)
	}
	all := m.RecallElements("", 10)
	if len(all) < 4 || all[0].Text != "never close the terminal" {
		t.Fatalf("empty recall must rank by importance: %+v", all)
	}
}

func TestForgetElementsMatching(t *testing.T) {
	m := NewConceptMemory()
	m.RememberElement(SemanticElement{Kind: ElemInstruction, Text: "my printer is in the hallway", Importance: 0.9})
	m.RememberElement(SemanticElement{Kind: ElemInstruction, Text: "the wifi password is hunter2", Importance: 0.9})
	if n := m.ForgetElementsMatching("printer"); n != 1 {
		t.Fatalf("forgot %d elements, want 1", n)
	}
	if got := m.ElementsOfKind(ElemInstruction); len(got) != 1 || !strings.Contains(got[0].Text, "wifi") {
		t.Fatalf("remaining = %+v", got)
	}
}

func TestApplySemanticsStoresEverything(t *testing.T) {
	g := SeedGraph()
	m := NewConceptMemory()
	f := ParseSemantics(g, "I prefer Firefox over Chrome")
	m.ApplySemantics(f, "t1", "")
	if got := m.ElementsOfKind(ElemPreference); len(got) != 1 || got[0].Tier != TierLong {
		t.Fatalf("preference = %+v", got)
	}
	f = ParseSemantics(g, "never install edge")
	m.ApplySemantics(f, "t2", "")
	cons := m.ElementsOfKind(ElemConstraint)
	if len(cons) != 1 || cons[0].Tier != TierLong || cons[0].ConceptID != "app.chromium" {
		t.Fatalf("constraint = %+v", cons)
	}
	f = ParseSemantics(g, "remember that the spare key is under the blue pot")
	m.ApplySemantics(f, "t3", "")
	ins := m.ElementsOfKind(ElemInstruction)
	if len(ins) != 1 || ins[0].Tier != TierLong || !strings.Contains(ins[0].Text, "spare key") {
		t.Fatalf("remembered = %+v", ins)
	}
	// A name in a command is kept with its importance, not as noise.
	f = ParseSemantics(g, "create a folder named Project_Zeta in /tmp")
	m.ApplySemantics(f, "t4", "")
	vals := m.ElementsOfKind(ElemValue)
	found := false
	for _, v := range vals {
		if v.Text == "Project_Zeta" && v.Tier == TierLong && v.Importance >= 0.7 {
			found = true
		}
	}
	if !found {
		t.Fatalf("name element not stored durably: %+v", vals)
	}
}

func TestSemanticMemorySurvivesRestart(t *testing.T) {
	g := SeedGraph()
	path := filepath.Join(t.TempDir(), "space.db")
	s, err := Open(path, "")
	if err != nil {
		t.Fatal(err)
	}
	m := s.Memory()
	m.ApplySemantics(ParseSemantics(g, "my goal is to organize my files"), "t1", "")
	m.ApplySemantics(ParseSemantics(g, "I prefer Firefox over Chrome"), "t1", "")
	m.ApplySemantics(ParseSemantics(g, "remember that the backup password is in the blue notebook"), "t1", "")
	m.ApplySemantics(ParseSemantics(g, "never close the terminal"), "t1", "")
	if err := s.Close(); err != nil {
		t.Fatal(err)
	}
	s2, err := Open(path, "")
	if err != nil {
		t.Fatal(err)
	}
	defer s2.Close()
	m2 := s2.Memory()
	if got := m2.LongTermGoals(); len(got) != 1 || !strings.Contains(got[0].Title, "organize my files") {
		t.Fatalf("goals after restart = %+v", got)
	}
	if got := m2.ElementsOfKind(ElemPreference); len(got) != 1 || !strings.Contains(got[0].Text, "Firefox") {
		t.Fatalf("preferences after restart = %+v", got)
	}
	if got := m2.ElementsOfKind(ElemInstruction); len(got) != 1 || !strings.Contains(got[0].Text, "backup password") {
		t.Fatalf("remembered elements after restart = %+v", got)
	}
	if got := m2.ElementsOfKind(ElemConstraint); len(got) != 1 || !strings.Contains(got[0].Text, "terminal") {
		t.Fatalf("constraints after restart = %+v", got)
	}
	// Restored memory is history, not news: nothing was replayed on the timeline.
	if tl := m2.Snapshot().Timeline; len(tl) != 0 {
		t.Fatalf("restore replayed the timeline: %+v", tl)
	}
	// The goal tree is usable right away.
	if g := m2.ResumableGoal(s2.Graph()); g != nil {
		// "organize my files" is not an actionable command, so none is resumable.
		t.Fatalf("unexpected resumable goal %+v", g)
	}
}

func TestSemanticContextDigest(t *testing.T) {
	g := SeedGraph()
	m := NewConceptMemory()
	m.ApplySemantics(ParseSemantics(g, "my goal is to organize my files"), "t1", "")
	m.ApplySemantics(ParseSemantics(g, "I prefer Firefox over Chrome"), "t1", "")
	m.ApplySemantics(ParseSemantics(g, "never close the terminal"), "t1", "")
	ctx := m.SemanticContext(6)
	for _, want := range []string{"organize my files", "prefer Firefox", "never close the terminal"} {
		if !strings.Contains(ctx, want) {
			t.Errorf("semantic context missing %q:\n%s", want, ctx)
		}
	}
}

func TestSemanticMemoryCapAndEviction(t *testing.T) {
	m := NewConceptMemory()
	// Fill past the cap: important durable elements must survive transient noise.
	m.RememberElement(SemanticElement{Kind: ElemConstraint, Text: "never delete the photos folder", Importance: 1.0, Tier: TierLong})
	for i := 0; i < maxSemanticElems+120; i++ {
		m.RememberElement(SemanticElement{Kind: ElemFact, Text: fmt.Sprintf("transient observation number %d", i), Importance: 0.1, Tier: TierWorking})
	}
	all := m.RecallElements("", maxSemanticElems+200)
	if len(all) > maxSemanticElems {
		t.Fatalf("memory grew past its cap: %d", len(all))
	}
	kept := false
	for _, el := range all {
		if el.Kind == ElemConstraint && strings.Contains(el.Text, "never delete") {
			kept = true
		}
	}
	if !kept {
		t.Fatal("the durable element was evicted before transient noise")
	}
}
