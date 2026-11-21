package action

import (
	"encoding/json"
	"strings"
	"testing"
)

func TestCompactJSONUnmarshalAndVerboseFormatting(t *testing.T) {
	raw := `[
		{"i":1,"a":"mm","x":555,"y":777},
		{"i":2,"a":"cl"},
		{"i":3,"a":"tp","t":"hello"},
		{"i":4,"a":"kt","k":"enter"},
		{"i":5,"a":"w","d":2},
		{"i":6,"a":"rp","r":[1,4],"n":3},
		{"i":7,"a":"st"}
	]`

	var actions []Action
	if err := json.Unmarshal([]byte(raw), &actions); err != nil {
		t.Fatalf("unmarshal failed: %v", err)
	}
	if len(actions) != 7 {
		t.Fatalf("expected 7 actions, got %d", len(actions))
	}

	got := FormatVerbose(actions[0])
	want := "[#1] mouseMove (x=555, y=777)"
	if got != want {
		t.Errorf("FormatVerbose(actions[0]) = %q, want %q", got, want)
	}

	if !actions[6].IsStop() {
		t.Errorf("expected actions[6].IsStop() to be true")
	}

	vm := ToVerboseMap(actions[3])
	if vm["action"] != "keyTap" || vm["keyTapString"] != "enter" || vm["actionSequenceId"] != 4 {
		t.Errorf("unexpected verbose map: %+v", vm)
	}
}

func TestRegistrySupportsCompactAndVerboseNames(t *testing.T) {
	r := DefaultRegistry()
	if r.ResolveName("mm") != "mouseMove" {
		t.Errorf("expected mm -> mouseMove, got %q", r.ResolveName("mm"))
	}
	if r.ResolveCode("mouseMove") != "mm" {
		t.Errorf("expected mouseMove -> mm, got %q", r.ResolveCode("mouseMove"))
	}
	if !strings.Contains(r.PromptSpec(), `"a":"mm"`) {
		t.Errorf("expected PromptSpec to include compact example")
	}
}
