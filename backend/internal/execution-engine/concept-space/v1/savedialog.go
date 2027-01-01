package conceptspace

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"fmt"
	"io"
	"os"
	"sort"
	"strings"
	"time"
)

// ---- A "Save changes?" dialog: answered the way a person does -----------------
//
// Closing a text editor whose document has unsaved changes does not close
// it at once: the editor asks ("Save changes to document 'Untitled 1' before
// closing? [Cancel] [Discard changes] [Save]"). Unlike a terminal's "Close
// window?" confirmation this dialog has no single positive answer: a person
// decides. So does the engine, from the request and the document:
//
//   - "discard the changes and close" / "close without saving" → Discard
//   - "save and close the editor" → Save, then the window closes
//   - a plain "close the editor": Save when the document already has a file
//     (it is saved, then closed); Cancel when it is untitled — nothing is
//     thrown away unasked — and the reply says so: "the editor has unsaved
//     changes — not closed; save it first or say discard".
//
// The outcome is verified: after Save/Discard the window is gone, after
// Cancel the window is still there and the dialog is not.

// dialogAnswer is one button caption read on a dialog (its rectangle is the
// caption's own).
type dialogAnswer struct {
	rect Rect
	text string
}

// answerLabel normalises a button caption for matching: lower case, without
// mnemonics (&Save, _Save), punctuation or extra spaces.
func answerLabel(s string) string {
	s = strings.ReplaceAll(s, "_", " ")
	return normLabelText(s)
}

// saveChangesDialogText reports whether a dialog's words are an editor's
// "save changes before closing?" question (not a terminal's close
// confirmation and not a Save As file chooser).
func saveChangesDialogText(text, title string) bool {
	t := strings.ToLower(text)
	ti := strings.ToLower(title)
	asks := strings.Contains(t, "save") && (strings.Contains(t, "changes") || strings.Contains(t, "before closing") ||
		strings.Contains(t, "unsaved") || strings.Contains(t, "permanently lost") || strings.Contains(t, "not saved") ||
		strings.Contains(t, "save?") || strings.Contains(t, "save it"))
	titleSays := strings.Contains(ti, "save changes") || strings.Contains(ti, "unsaved") || strings.TrimSpace(ti) == "save?" ||
		strings.Contains(ti, "close without saving")
	return asks || (titleSays && strings.Contains(t, "save"))
}

// editorTitleHasName reports whether an editor title names a document that
// already has a file ("*notes.txt - Mousepad" → true; "*Untitled 1 -
// Mousepad", "Unsaved Document 1 - gedit" → false): saving it needs no
// Save As dialog.
func editorTitleHasName(title string) bool {
	t := strings.TrimSpace(strings.TrimLeft(strings.TrimSpace(title), "*"))
	for _, sep := range []string{" - ", " — ", " – ", " (~/"} {
		if i := strings.LastIndex(t, sep); i > 0 {
			t = strings.TrimSpace(t[:i])
			break
		}
	}
	t = strings.TrimSpace(t)
	if t == "" {
		return false
	}
	low := strings.ToLower(t)
	for _, p := range []string{"untitled", "unsaved", "new document", "document 1", "no name", "nameless"} {
		if low == p || strings.HasPrefix(low, p+" ") || strings.HasPrefix(low, p+"-") || strings.HasPrefix(low, p+"_") {
			return false
		}
	}
	return true
}

// saveDialogChoice decides how an editor's "Save changes?" dialog is
// answered for this request: "discard", "save" or "cancel" (see the file
// comment). companionTitle is the title of the editor window the dialog
// asks about.
func saveDialogChoice(request, companionTitle string) string {
	low := strings.ToLower(request)
	for _, p := range []string{"discard", "don't save", "dont save", "do not save", "without saving", "throw away",
		"drop the changes", "lose the changes", "no need to save", "skip saving"} {
		if strings.Contains(low, p) {
			return "discard"
		}
	}
	if strings.Contains(low, "save") {
		return "save" // "save and close the editor"
	}
	if editorTitleHasName(companionTitle) {
		return "save" // the document has a file: save it, then it closes
	}
	return "cancel" // untitled: a plain close never throws the text away
}

// dialogAnswerRect finds the button of a wanted answer on a dialog: "save"
// ("Save"), "discard" ("Discard changes", "Don't Save", "Close without
// saving") or "cancel" ("Cancel").
func dialogAnswerRect(d *closeDialog, choice string) (Rect, string, bool) {
	var best *dialogAnswer
	for i := range d.answers {
		a := &d.answers[i]
		t := answerLabel(a.text)
		match := false
		switch choice {
		case "save":
			match = t == "save" || t == "save file" || t == "save now" || t == "save document" || t == "save changes"
		case "discard":
			match = strings.HasPrefix(t, "discard") || strings.Contains(t, "don't save") || strings.Contains(t, "dont save") ||
				strings.Contains(t, "without saving") || t == "close without saving" || t == "don't save"
		case "cancel":
			match = t == "cancel" || strings.HasPrefix(t, "cancel ") || t == "no"
		}
		if !match {
			continue
		}
		if best == nil || a.rect.Y0 > best.rect.Y0+2 || (abs64(a.rect.Y0-best.rect.Y0) <= 2 && a.rect.X0 > best.rect.X0) {
			best = a
		}
	}
	if best == nil {
		return Rect{}, "", false
	}
	return best.rect, best.text, true
}

// answerSaveDialog answers a "Save changes?" dialog per saveDialogChoice
// and verifies the outcome: after Save/Discard the dialog and the editor
// window are gone (true); after Cancel the dialog is gone and the window
// stays open (false, with r.saveDialogNote saying why). When the wanted
// button cannot be read nothing is clicked — a save dialog is never
// answered blindly.
func (r *Runner) answerSaveDialog(ctx context.Context, d *closeDialog, targetID uint32) bool {
	if d == nil || r.deps.Actuator == nil {
		return false
	}
	if targetID == 0 {
		targetID = d.companion
	}
	var compTitle string
	if obs := r.observe(ctx, false); obs != nil && targetID != 0 {
		if w := x11WindowInObs(obs, targetID); w != nil {
			compTitle = w.Title
		}
	}
	choice := saveDialogChoice(r.deps.Request, compTitle)
	r.lastSaveChoice = choice
	rect, caption, ok := dialogAnswerRect(d, choice)
	if !ok {
		// re-read the dialog once (the letter reader may have missed it)
		if fresh := r.observe(ctx, true); fresh != nil {
			if nw := x11WindowInObs(fresh, d.win.ID); nw != nil {
				if d2 := r.closeDialogText(ctx, fresh, *nw); d2 != nil && d2.saveChanges {
					d = d2
				}
			}
		}
		rect, caption, ok = dialogAnswerRect(d, choice)
	}
	if !ok {
		// The wanted caption was not read (an icon beside the words can merge
		// into them: Mousepad's "⬇ Save"): GTK lays the dialog's answers out in
		// one row at its bottom — the one button of that row that holds none
		// of the read captions is the unread answer; it is clicked only when
		// its place in the row is the wanted one (Save right-most, Cancel
		// left-most), never otherwise.
		if fresh := r.observe(ctx, true); fresh != nil {
			if nw := x11WindowInObs(fresh, d.win.ID); nw != nil {
				rect, caption, ok = unreadAnswerButton(fresh, *nw, d.answers, choice)
			}
		}
	}
	if !ok {
		r.saveDialogNote = fmt.Sprintf("the %q dialog asks about unsaved changes and its %q button could not be read: nothing was clicked — the window stays open with its changes", d.title, choice)
		r.event("broken", CWindow, "pixel.letters", r.saveDialogNote)
		return false
	}
	btn := rect
	if caption == "" {
		caption = "(" + choice + " button, caption unread)"
	}
	cx, cy := btn.Center()
	verb := map[string]string{"save": "save its changes, then it closes", "discard": "discard the changes, then it closes", "cancel": "cancel: the window stays open with its changes"}[choice]
	r.event("act", CWindow, "pixel.letters", fmt.Sprintf("the %q dialog asks about unsaved changes (%q): %s — click %q at (%d,%d)",
		d.title, clipText(d.text, 120), verb, clipText(caption, 30), cx, cy))
	if err := r.deps.Actuator.Click(ctx, cx, cy); err != nil {
		return false
	}
	// the dialog goes; after Save/Discard the window goes too (a save may
	// take a moment), after Cancel it must still be there
	deadline := scaledDeadline(5 * time.Second)
	dialogGone := false
	for time.Now().Before(deadline) {
		if ctx.Err() != nil {
			return false
		}
		sleepCtx(ctx, 150*time.Millisecond)
		fresh := r.observe(ctx, false)
		if fresh == nil {
			continue
		}
		if x11WindowInObs(fresh, d.win.ID) != nil {
			continue
		}
		dialogGone = true
		if targetID == 0 || x11WindowInObs(fresh, targetID) == nil {
			if choice == "save" {
				r.savedBeforeClose = true
			} else if choice == "discard" {
				r.discardedBeforeClose = true
			}
			return true
		}
		if choice == "cancel" {
			r.saveDialogNote = "the editor has unsaved changes — not closed; save it first or say discard"
			r.event("met", CWindow, "x11.windows", "the dialog was cancelled: the editor is still open with its unsaved changes")
			return false
		}
	}
	if !dialogGone {
		r.saveDialogNote = fmt.Sprintf("the %q dialog is still open after clicking %q: the window was not closed", d.title, clipText(caption, 30))
		return false
	}
	r.saveDialogNote = fmt.Sprintf("%q was clicked but the window is still open: it was not closed", clipText(caption, 30))
	return false
}

// ---- "is the file saved?" ------------------------------------------------------

// savedAnswer answers "is the file saved?" / "does the file have unsaved
// changes?" from the editor's title: a leading "*" (or "(modified)") marks
// unsaved changes.
func (r *Runner) savedAnswer(ctx context.Context, res *Resolution, q *Question) string {
	obs := r.observe(ctx, true)
	if obs == nil {
		return ""
	}
	ws := r.editorWindowsIn(obs)
	if len(ws) == 0 {
		// any other window whose title carries a modified marker (an editor
		// the graph does not name)
		for _, w := range x11WindowsOf(obs) {
			if w.app() && !w.Minimized && editorTitleModified(w.Title) && !confirmDialogWindow(w) {
				ws = append(ws, w)
			}
		}
	}
	if len(ws) == 0 {
		return "No text editor is open, so no file is open to be saved or unsaved."
	}
	var modified, clean []string
	for _, w := range ws {
		if editorTitleModified(w.Title) {
			modified = append(modified, w.Title)
		} else {
			clean = append(clean, w.Title)
		}
	}
	if len(modified) > 0 {
		who := "the editor's title"
		if len(ws) > 1 && len(clean) > 0 {
			return fmt.Sprintf("No. One of the open documents has unsaved changes: %s reads %q (the * marks unsaved changes); %q is saved.", who, modified[0], clean[0])
		}
		return fmt.Sprintf("No. The file has unsaved changes: %s reads %q (the * marks unsaved changes).", who, modified[0])
	}
	return fmt.Sprintf("Yes. The file is saved: the editor's title reads %q — no unsaved-changes marker.", clean[0])
}

// ---- A file manager's overwrite confirmation --------------------------------

// overwriteDialogText reports whether a dialog's words are the file
// manager's "a file named X already exists. Do you want to replace it?"
// question.
func overwriteDialogText(text string) bool {
	t := strings.ToLower(text)
	return (strings.Contains(t, "already exists") || strings.Contains(t, "already exist")) &&
		(strings.Contains(t, "replace") || strings.Contains(t, "overwrite"))
}

// overwriteReplaceAnswer picks the dialog's "Replace" button (plain
// "Replace" over "Replace All").
func overwriteReplaceAnswer(answers []dialogAnswer) (Rect, string, bool) {
	var all *dialogAnswer
	for i := range answers {
		t := answerLabel(answers[i].text)
		if strings.HasPrefix(t, "don't replace") || strings.HasPrefix(t, "do not replace") {
			continue
		}
		if t == "replace" {
			return answers[i].rect, answers[i].text, true
		}
		if strings.HasPrefix(t, "replace") && all == nil {
			all = &answers[i]
		}
	}
	if all != nil {
		return all.rect, all.text, true
	}
	return Rect{}, "", false
}

// readDialogWords reads every text line of a dialog window off its pixels:
// its words and its button-like captions.
func (r *Runner) readDialogWords(ctx context.Context, obs *Observation, w x11Window) (string, []dialogAnswer) {
	if obs == nil || r.s == nil || w.Width < 80 || w.Height < 30 {
		return "", nil
	}
	dr := w.rect()
	if dr.Intersection(Rect{X0: 0, Y0: 0, X1: obs.W, Y1: obs.H}).Empty() {
		return "", nil
	}
	_ = r.s.ensureEvidence(ctx, obs, "desktop.label", 0)
	px := &Pixels{obs: obs, prober: "pixel.letters"}
	vocab := r.s.words()
	var lines []string
	var answers []dialogAnswer
	for _, l := range obs.Evidence("desktop.label") {
		if l.Rect.Empty() {
			continue
		}
		if !dr.ContainsRect(l.Rect) && dr.ContainmentOf(l.Rect) < 0.75 {
			continue
		}
		rd := readLine(px, l.Rect, vocab)
		t := strings.TrimSpace(rd.Text)
		if t == "" {
			continue
		}
		lines = append(lines, t)
		if buttonCaption(t) {
			answers = append(answers, dialogAnswer{rect: l.Rect, text: t})
		}
	}
	return strings.Join(lines, " "), answers
}

// overwriteDialogFor finds the file manager's overwrite confirmation open
// for the file manager window fmID: its words and answers, or nil.
func (r *Runner) overwriteDialogFor(ctx context.Context, obs *Observation, fmID uint32) (*closeDialog, bool) {
	if obs == nil {
		return nil, false
	}
	ws := x11WindowsOf(obs)
	var fm *x11Window
	if fmID != 0 {
		if w, ok := x11WindowByID(ws, fmID); ok {
			fm = &w
		}
	}
	for i := range ws {
		w := &ws[i]
		if !w.app() || w.Minimized || w.ID == fmID || w.Width < 80 || w.Height < 30 || !confirmDialogWindow(*w) {
			continue
		}
		if fm != nil && !r.sameProgramWindow(*w, *fm) {
			continue
		}
		text, answers := r.readDialogWords(ctx, obs, *w)
		if !overwriteDialogText(text) {
			continue
		}
		return &closeDialog{win: *w, companion: fmID, title: w.Title, text: text, answers: answers}, true
	}
	return nil, false
}

// fileDigest is a short content digest of a file ("" when it cannot be
// read): the proof a pasted copy landed with the source's content.
func fileDigest(path string) string {
	f, err := os.Open(path)
	if err != nil {
		return ""
	}
	defer f.Close()
	h := sha256.New()
	if _, err := io.Copy(h, f); err != nil {
		return ""
	}
	return hex.EncodeToString(h.Sum(nil))[:16]
}

// unreadAnswerButton finds the dialog's answer button whose caption was not
// read: a detected button in the answers' row (the bottom row of the dialog)
// that contains none of the read captions. It is the wanted answer only by
// its place: Save is the right-most answer, Cancel the left-most.
func unreadAnswerButton(obs *Observation, w x11Window, answers []dialogAnswer, choice string) (Rect, string, bool) {
	if len(answers) == 0 {
		return Rect{}, "", false
	}
	dr := w.rect()
	// the answers' row: the bottom-most read caption's vertical band
	rowY0 := answers[0].rect.Y0
	for _, a := range answers[1:] {
		if a.rect.Y0 > rowY0 {
			rowY0 = a.rect.Y0
		}
	}
	var row []Rect
	seen := map[Rect]bool{}
	for _, cid := range []string{"desktop.press-button", "desktop.button"} {
		for _, b := range obs.Evidence(cid) {
			if b.Rect.Empty() || seen[b.Rect] || !dr.ContainsRect(b.Rect.Pad(-2)) {
				continue
			}
			// a button of the answers' row: it holds a read caption of that row
			inRow := false
			for _, a := range answers {
				if abs64(a.rect.Y0-rowY0) <= 6 && (b.Rect.ContainsRect(a.rect) || b.Rect.IoU(a.rect) > 0) {
					inRow = true
				}
			}
			if !inRow {
				continue
			}
			seen[b.Rect] = true
			row = append(row, b.Rect)
		}
	}
	if len(row) < 2 {
		return Rect{}, "", false
	}
	sort.Slice(row, func(i, j int) bool { return row[i].X0 < row[j].X0 })
	var unread []Rect
	for _, b := range row {
		free := true
		for _, a := range answers {
			if abs64(a.rect.Y0-rowY0) <= 6 && b.ContainsRect(a.rect) {
				free = false
			}
		}
		if free {
			unread = append(unread, b)
		}
	}
	if len(unread) != 1 {
		return Rect{}, "", false
	}
	target := unread[0]
	switch choice {
	case "save":
		if target.X1 >= row[len(row)-1].X1-2 {
			return target, "", true
		}
	case "cancel":
		if target.X0 <= row[0].X0+2 {
			return target, "", true
		}
	}
	return Rect{}, "", false
}
