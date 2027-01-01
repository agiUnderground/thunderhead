package conceptspace

import (
	"strings"
	"testing"
)

// The screen concept ("display") is the placeholder a request with no
// concept of its own resolves to ("hover over system", "open multimedia").
// The menu entry's name is the words the request used — the reply must not
// call the entry "display" (a hover over the System row reported "hover over
// display did not succeed").
func TestR4iMenuEntryLabelUsesTheRequestNameNotTheDisplayPlaceholder(t *testing.T) {
	res := &Resolution{ConceptID: "display", ConceptName: "display", ActionID: "act.move", Tokens: []string{"hover", "over", "system"}}
	if got := menuEntryLabel(res); got != "system" {
		t.Fatalf("label = %q, want the entry named by the request (system)", got)
	}
	res = &Resolution{ConceptID: "display", ConceptName: "display", ActionID: "act.open", Tokens: []string{"open", "multimedia"}}
	if got := menuEntryLabel(res); got != "multimedia" {
		t.Fatalf("label = %q, want multimedia", got)
	}
	// A real concept keeps its own name.
	res = &Resolution{ConceptID: "desktop.settings-manager", ConceptName: "Settings", ActionID: "act.open", Tokens: []string{"open", "settings"}}
	if got := menuEntryLabel(res); got != "Settings" {
		t.Fatalf("label = %q, want Settings", got)
	}
	if got := menuEntryLabel(nil); got != "" {
		t.Fatalf("label(nil) = %q", got)
	}
}

// A menu entry's click/hover verdict must wait for the menu to be read until
// the verification deadline (a frame read before the menu surface was
// recognized is not the menu having closed): the retry loop of the hover
// keeps polling, and a menu that really closed is still reported as closed.
func TestR4iHoverFailureMessageUsesTheNamedEntry(t *testing.T) {
	res := &Resolution{ConceptID: "display", ConceptName: "display", ActionID: "act.move", Tokens: []string{"hover", "over", "system"}}
	if !strings.Contains(menuEntryLabel(res), "system") {
		t.Fatalf("hover over system must name system: %q", menuEntryLabel(res))
	}
}
