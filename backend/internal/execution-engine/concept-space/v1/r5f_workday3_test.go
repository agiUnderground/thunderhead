package conceptspace

import "testing"

// "what is open?" used to fall through to the generic screen inventory
// ("On screen: icon ×6, text ×8 …"), which names shapes, not the windows a
// person has open. It is the same question as "how many windows are open?":
// answered from the window manager's list of windows.
func TestWhatsOpenQuestion(t *testing.T) {
	for _, text := range []string{
		"what is open?",
		"what's open?",
		"what windows are open?",
		"which windows are open?",
		"list the open windows",
		"what is running?",
		"what is open on the desktop?",
		"what is open right now?",
	} {
		q := parseQuestion(text, "", "")
		if q == nil || q.Kind != "count" || q.About != CWindow {
			t.Errorf("parseQuestion(%q) = %+v, want a count question about %s", text, q, CWindow)
		}
	}
	// A question that names its own subject (tabs, files, a page, the
	// background) is not the open-windows question.
	for _, text := range []string{
		"what files are open?",
		"which tab is open?",
		"what page is open?",
		"what is the desktop background?",
		"what is on the screen?",
		"what did you do?",
	} {
		q := parseQuestion(text, "", "")
		if q != nil && q.Kind == "count" && q.About == CWindow {
			t.Errorf("parseQuestion(%q) = %+v, must not be the open-windows question", text, q)
		}
	}
}

// "find and replace draft with final" is the text editor's own Find and
// Replace, not the `find` program: typed at the terminal prompt it ran
// `find and replace draft with final`, failed, and the file was left as it
// was (a live no-cleanup run: terminal + editor + find & replace).
func TestFindAndReplaceIsNotTheFindProgram(t *testing.T) {
	for _, text := range []string{
		"find and replace draft with final",
		"search and replace draft with final",
		"replace all occurrences of draft with final",
		"find & replace draft with final",
	} {
		if got := verbCommandLine(text); got != "" {
			t.Errorf("verbCommandLine(%q) = %q, want \"\" (the text editor's Find and Replace)", text, got)
		}
	}
	// A real command line still is one.
	if got := verbCommandLine("find . -name '*.txt'"); got == "" {
		t.Errorf("verbCommandLine(find . -name '*.txt') = \"\", want the command")
	}
	if got := verbCommandLine("grep ERROR /root/app.log"); got == "" {
		t.Errorf("verbCommandLine(grep …) = \"\", want the command")
	}
}

// The letter reader mangles a link drawn over an underline ("which-2.23.tar.gz"
// read as "wmhich-2-23-t”r-M" on ftp.gnu.org/gnu/which/, the tarball's words
// coming apart) while the version's digits are read right. The named version
// is still that link; another version carries other digits.
func TestAnchoredNameMatch(t *testing.T) {
	sel := []string{"which", "2", "23", "tar", "gz"}
	cases := []struct {
		own  string
		want bool
	}{
		{"wmhich-2-23-t''r-M", true},
		{"wmhich 2 23 mr m2", true}, // the .sig of the same version: same digits
		{"wwhich-2-25-t''r-M", false},
		{"wmhich-2-22-t''r-M", false},
		{"2025-02-01 13:58 197K", false}, // a date row has no "which"
		{"", false},
	}
	for _, c := range cases {
		if got := anchoredNameMatch(sel, readerNorm(c.own)); got != c.want {
			t.Errorf("anchoredNameMatch(%v, %q) = %v, want %v", sel, c.own, got, c.want)
		}
	}
	// A selector with no version digits never takes the loose path.
	if anchoredNameMatch([]string{"hello", "tar", "gz"}, readerNorm("hallo tar gz")) {
		t.Errorf("anchoredNameMatch without digits = true, want false")
	}
}
