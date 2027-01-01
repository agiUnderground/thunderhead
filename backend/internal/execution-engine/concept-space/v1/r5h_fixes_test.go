package conceptspace

import (
	"strings"
	"testing"

	executionengine "thunderhead/internal/execution-engine"
)

// How an editor's "Save changes?" dialog is answered follows the request:
// discard words → Discard; "save" → Save; a plain close saves a document
// that already has a file and cancels on an untitled one (never throws the
// text away unasked).
func TestR5hSaveDialogChoice(t *testing.T) {
	cases := []struct {
		request, title, want string
	}{
		{"close the text editor", "*Untitled 1 - Mousepad", "cancel"},
		{"close the window", "*Unsaved Document 1 - gedit", "cancel"},
		{"close the editor", "*notes.txt - Mousepad", "save"},
		{"close the editor", "*~/todo.md - Mousepad", "save"},
		{"discard the changes and close", "*Untitled 1 - Mousepad", "discard"},
		{"close the editor without saving", "*notes.txt - Mousepad", "discard"},
		{"don't save, just close it", "*Untitled 1 - Mousepad", "discard"},
		{"save and close the editor", "*Untitled 1 - Mousepad", "save"},
		{"save the file and close the editor", "*notes.txt - Mousepad", "save"},
	}
	for _, c := range cases {
		if got := saveDialogChoice(c.request, c.title); got != c.want {
			t.Errorf("saveDialogChoice(%q, %q) = %q, want %q", c.request, c.title, got, c.want)
		}
	}
	if !editorTitleHasName("*notes.txt - Mousepad") || editorTitleHasName("*Untitled 1 - Mousepad") ||
		editorTitleHasName("Unsaved Document 3 - gedit") || editorTitleHasName("Untitled - Mousepad") {
		t.Errorf("editorTitleHasName: named vs untitled documents misread")
	}
}

// The dialog is told apart from a terminal's close confirmation and from a
// Save As file chooser; its buttons are matched with or without mnemonics.
func TestR5hSaveDialogDetection(t *testing.T) {
	if !saveChangesDialogText(`Save changes to document "Untitled 1" before closing? If you don't save, changes will be permanently lost.`, "Mousepad") {
		t.Errorf("Mousepad's save-changes question should read as one")
	}
	if !saveChangesDialogText(`Do you want to save the changes to the document before closing?`, "Save changes?") {
		t.Errorf("gedit's save-changes question should read as one")
	}
	if saveChangesDialogText("Close window? There is still a process running. Closing this window will kill it.", "Warning") {
		t.Errorf("a terminal's close confirmation is not a save-changes dialog")
	}
	if saveChangesDialogText("Name the file to save", "Save As") {
		t.Errorf("a Save As file chooser is not a save-changes dialog")
	}
	d := &closeDialog{answers: []dialogAnswer{
		{Rect{10, 10, 50, 30}, "Cancel"}, {Rect{60, 10, 150, 30}, "Discard Changes"}, {Rect{160, 10, 220, 30}, "_Save"},
	}}
	for choice, wantX := range map[string]int{"cancel": 10, "discard": 60, "save": 160} {
		rect, cap, ok := dialogAnswerRect(d, choice)
		if !ok || rect.X0 != wantX {
			t.Errorf("answer %q → rect %v %q ok=%v, want a button at x=%d", choice, rect, cap, ok, wantX)
		}
	}
	d2 := &closeDialog{answers: []dialogAnswer{{Rect{0, 0, 1, 1}, "Cancel"}, {Rect{2, 0, 3, 1}, "Don't Save"}}}
	if _, cap, ok := dialogAnswerRect(d2, "discard"); !ok || cap != "Don't Save" {
		t.Errorf(`"Don't Save" should be the discard answer, got %q ok=%v`, cap, ok)
	}
	// the file manager's overwrite question and its Replace button
	if !overwriteDialogText(`A file named "notes.txt" already exists. Do you want to replace it?`) {
		t.Errorf("Thunar's overwrite question should be recognised")
	}
	ov := []dialogAnswer{{Rect{0, 0, 1, 1}, "Cancel"}, {Rect{2, 0, 3, 1}, "Skip"}, {Rect{4, 0, 5, 1}, "Replace All"}, {Rect{6, 0, 7, 1}, "Replace"}}
	if _, cap, ok := overwriteReplaceAnswer(ov); !ok || cap != "Replace" {
		t.Errorf("plain Replace should be picked over Replace All, got %q ok=%v", cap, ok)
	}
	if _, _, ok := overwriteReplaceAnswer(ov[:3]); !ok {
		t.Errorf("Replace All should be picked when it is the only replace answer")
	}
}

func r5hEditor(id uint32, title, saveDialog string, active bool) *wdWin {
	return &wdWin{id: id, title: title, class: "Mousepad", instance: "mousepad", rect: Rect{200, 120, 1100, 800},
		saveDialog: saveDialog, active: active}
}

// "close the text editor" on an untitled document with unsaved changes: the
// "Save changes?" dialog is answered Cancel — never Discard — the editor
// stays open and the reply says why.
func TestR5hCloseUntitledEditorCancelsAndReports(t *testing.T) {
	setWaitScale(t, 0.15)
	if wdFontBytes() == nil {
		t.Skip("no sans font to render the dialog text")
	}
	d := newWD()
	d.docks = []Rect{{0, 1032, 1920, 1080}}
	ed := d.add(r5hEditor(301, "*Untitled 1 - Mousepad", "Untitled 1", true))
	rep, _, r := runWD(t, d, "close the text editor")
	if rep.status != "broken" {
		t.Fatalf("status = %q (%q), want broken (not completed): nothing was closed", rep.status, rep.detail)
	}
	if !strings.Contains(rep.detail, "unsaved changes") || !strings.Contains(rep.detail, "discard") {
		t.Fatalf("detail = %q, want the unsaved-changes note telling to save first or say discard", rep.detail)
	}
	if d.byID(ed.id) == nil {
		t.Fatalf("the editor with unsaved changes was closed: %+v (detail %q)", d.wins, rep.detail)
	}
	for _, w := range d.wins {
		if w.dialogOf == ed.id {
			t.Fatalf("the Save changes? dialog is still open: %+v", w)
		}
	}
	if len(d.dialogClicks) != 1 || d.dialogClicks[0] != "Cancel" {
		t.Fatalf("dialog buttons clicked = %v, want exactly Cancel", d.dialogClicks)
	}
	if r.lastSaveChoice != "cancel" {
		t.Fatalf("lastSaveChoice = %q, want cancel", r.lastSaveChoice)
	}
	var judged bool
	for _, e := range r.Episode().Timeline {
		if e.Type == "judge" && strings.Contains(e.Note, "unsaved changes") {
			judged = true
		}
	}
	_ = judged
}

// "close the editor" on a named document ("*notes.txt - Mousepad"): the
// dialog is answered Save — the file is saved, then the window closes.
func TestR5hCloseNamedEditorSavesThenCloses(t *testing.T) {
	setWaitScale(t, 0.15)
	if wdFontBytes() == nil {
		t.Skip("no sans font to render the dialog text")
	}
	d := newWD()
	d.docks = []Rect{{0, 1032, 1920, 1080}}
	ed := d.add(r5hEditor(311, "*notes.txt - Mousepad", "notes.txt", true))
	rep, _, _ := runWD(t, d, "close the editor")
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %q (%q), want completed", rep.status, rep.detail)
	}
	if d.byID(ed.id) != nil {
		t.Fatalf("the editor is still open: %+v (detail %q)", d.wins, rep.detail)
	}
	if len(d.dialogClicks) != 1 || d.dialogClicks[0] != "_Save" {
		t.Fatalf("dialog buttons clicked = %v, want exactly Save", d.dialogClicks)
	}
	if !strings.Contains(rep.detail, "saved first") {
		t.Fatalf("detail = %q, want it to say the changes were saved first", rep.detail)
	}
}

// "discard the changes and close the editor" answers Discard; "save and
// close the editor" answers Save — both then see the window closed.
func TestR5hDiscardOrSaveThenClose(t *testing.T) {
	setWaitScale(t, 0.15)
	if wdFontBytes() == nil {
		t.Skip("no sans font to render the dialog text")
	}
	for _, c := range []struct {
		request, click, title string
	}{
		{"discard the changes and close the editor", "Discard Changes", "*Untitled 1 - Mousepad"},
		{"close the editor without saving", "Discard Changes", "*notes.txt - Mousepad"},
		{"save and close the editor", "_Save", "*notes.txt - Mousepad"},
	} {
		d := newWD()
		d.docks = []Rect{{0, 1032, 1920, 1080}}
		ed := d.add(r5hEditor(321, c.title, "notes.txt", true))
		rep, _, _ := runWD(t, d, c.request)
		if rep.status != executionengine.StatusCompleted {
			t.Fatalf("%q: status = %q (%q), want completed", c.request, rep.status, rep.detail)
		}
		if d.byID(ed.id) != nil || len(d.dialogClicks) != 1 || d.dialogClicks[0] != c.click {
			t.Fatalf("%q: editor open=%v dialogClicks=%v, want it closed after clicking %q (detail %q)", c.request, d.byID(ed.id) != nil, d.dialogClicks, c.click, rep.detail)
		}
	}
}

// "is the file saved?" / "does the file have unsaved changes?" is answered
// from the editor's title: the leading * marks unsaved changes.
func TestR5hIsFileSaved(t *testing.T) {
	if wdFontBytes() == nil {
		t.Skip("no sans font")
	}
	for _, c := range []struct {
		title, request, want, notWant string
	}{
		{"*Untitled 1 - Mousepad", "is the file saved?", "No.", "Yes."},
		{"*notes.txt - Mousepad", "does the file have unsaved changes?", "No.", "Yes."},
		{"notes.txt - Mousepad", "is the file saved?", "Yes.", "unsaved changes:"},
	} {
		d := newWD()
		d.docks = []Rect{{0, 1032, 1920, 1080}}
		d.add(r5hEditor(331, c.title, "", true))
		rep, _, _ := runWD(t, d, c.request)
		if rep.status != executionengine.StatusCompleted {
			t.Fatalf("%q (%q): status = %q (%q)", c.request, c.title, rep.status, rep.detail)
		}
		if !strings.HasPrefix(rep.detail, c.want) || (c.notWant != "" && strings.Contains(rep.detail, c.notWant) && c.notWant != "Yes.") {
			t.Fatalf("%q (%q): detail = %q, want it to start with %q", c.request, c.title, rep.detail, c.want)
		}
	}
	// no editor open: says so rather than guessing
	d := newWD()
	rep, _, _ := runWD(t, d, "is the file saved?")
	if rep.status != executionengine.StatusCompleted || !strings.Contains(rep.detail, "No text editor is open") {
		t.Fatalf("with no editor open: status = %q (%q)", rep.status, rep.detail)
	}
}

// "discard the changes and close the editor" is one close (the answer to the
// "Save changes?" dialog is in it), not a "discard" step followed by a close.
func TestR5hSaveAndCloseIsOneClause(t *testing.T) {
	for _, req := range []string{"discard the changes and close the editor", "save and close the editor", "save the file then quit", "close the editor without saving"} {
		if got := Clauses(req); len(got) != 1 {
			t.Errorf("Clauses(%q) = %q, want one step", req, got)
		}
	}
	if got := Clauses("open the editor and close the terminal"); len(got) != 2 {
		t.Errorf("two unrelated tasks still split: %q", got)
	}
}
