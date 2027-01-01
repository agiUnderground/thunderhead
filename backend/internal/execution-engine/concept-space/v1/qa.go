package conceptspace

import (
	"context"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"sort"
	"strconv"
	"strings"
	"time"

	"thunderhead/internal/config"
	executionengine "thunderhead/internal/execution-engine"
)

// ---- Questions and answers ---------------------------------------------------------
//
// A question asks for information, not for a change: what the clock shows, how
// many windows are open, whether a program runs, where a thing is, what is on
// the screen. The request is parsed for what is asked and about what; the
// engine then looks — and acts where it must to see (opens the clock popup) —
// until it holds the value, and reports it: on the task and as a message on
// the desktop that goes away by itself (a word takes a fifth of a second).

// Question is what a request asks.
type Question struct {
	Kind    string `json:"kind"`              // time | count | exists | where | what | fact | goal | memory | winstate | activewindow | workspace | tabs | site
	About   string `json:"about"`             // concept the question is about ("" = the desktop)
	Text    string `json:"text,omitempty"`    // the question as asked
	Query   string `json:"query,omitempty"`   // what it asks about, when it names something
	Active  bool   `json:"active,omitempty"`  // tabs: which tab is active
	Count   bool   `json:"count,omitempty"`   // tabs: how many
	NewTabs bool   `json:"newTabs,omitempty"` // tabs: the count is of the new-tab (blank) pages
}

// factQuestions names the fact a question asks for by its words: a concept of
// the concept space whose value the engine knows how to read (its done-by
// command). The words are matched longest first.
var factQuestions = []struct {
	words *regexp.Regexp
	id    string
}{
	{regexp.MustCompile(`\b(kernel|linux)\b.*\b(version|release)\b|\bversion\b.*\b(kernel|linux)\b`), "os.kernel-version"},
	{regexp.MustCompile(`\b(operating system|os|distribution|distro|linux)\b.*\b(version|name|is (this|it))\b|\b(what|which)\s+(os|operating system|distribution|distro|linux)\b|\b(name of the|which) (distribution|distro)\b`), "os.name"},
	{regexp.MustCompile(`\b(kernel|linux)\b`), "os.name"},
	{regexp.MustCompile(`\b(uptime|how long .*(running|up)|running since|since when)\b`), "os.uptime"},
	{regexp.MustCompile(`\b(ip|network)\b.*\b(address|addr)\b|\b(my|lan|local) ip\b|\bip\b`), "os.ip"},
	{regexp.MustCompile(`\b(memory|ram)\b`), "os.memory"},
	{regexp.MustCompile(`\b(disk|storage|free space|hard drive|ssd)\b`), "os.disk"},
	{regexp.MustCompile(`\b(cpu|processor|cores?)\b`), "os.cpu"},
	{regexp.MustCompile(`\b(host|computer|machine) ?name\b|\bhostname\b`), "os.hostname"},
	{regexp.MustCompile(`\b(who am i|which user|user ?name|logged in|current user|what user)\b`), "os.user"},
}

var (
	questionStart  = regexp.MustCompile(`^(what|which|how many|how much|how long|how big|how old|how fast|where|when|who|why|is there|are there|is |are |does |do |can you|could you|list|tell me|show me|name )`)
	timeWords      = regexp.MustCompile(`\b(time|clock|hour|date|day|today)\b`)
	dateWords      = regexp.MustCompile(`\b(date|day is it|day is today|day today|today'?s date|which day|what day)\b`)
	timeOnlyWords  = regexp.MustCompile(`\b(time|hour|o'?clock|what time|clock)\b`)
	workspaceWords = regexp.MustCompile(`\b(which|what)\s+(workspace|desktop|virtual desktop)\b|\b(workspace|desktop)\s+(am i|are we|i am|we are|is (this|current|active))\b|\bcurrent (workspace|desktop)\b|\bwhere am i\b`)
	countWords     = regexp.MustCompile(`\b(how many|how much|number of|count|amount of)\b`)
	existsWords    = regexp.MustCompile(`\b(is there|are there|is |are |exists?\b|open|opened|running|run|installed|any)\b`)
	whereWords     = regexp.MustCompile(`^(where|in which part|on which side)`)
	whatWords      = regexp.MustCompile(`\b(what|which|list|name)\b.*\b(open|on the screen|on screen|visible|running|see|shown)\b`)
	// Reading a file's contents ("show me the contents of /root/a.txt",
	// "what does the file say?") and asking a thing's property ("what colour
	// is the desktop background?").
	reShowContents = regexp.MustCompile(`(?i)\b(?:show|display|print|dump|cat|read|view)\s+(?:me\s+)?(?:the\s+)?(?:contents?|content|text)\b`)
	reWhatsIn      = regexp.MustCompile(`(?i)\bwhat(?:'s|\s+is|\s+are)\s+(?:in|inside)\s+`)
	reFileSays     = regexp.MustCompile(`(?i)\bwhat\s+does\s+(?:the\s+|that\s+|this\s+)?(?:file|text file|document)\b.*\b(?:say|says|contain|contains|hold|holds|have|has|read|show)\b`)
	reReadFile     = regexp.MustCompile(`(?i)^\s*(?:please\s+)?(?:read|cat)\s+(?:the\s+)?(?:file\s+)?(?:/|~|\./|\.\./|[A-Za-z0-9_-]+\.[A-Za-z0-9]{1,6}\b)`)
	reAskColor     = regexp.MustCompile(`(?i)\b(?:what|which)\b[^?]*\bcolou?r\b|\b(?:colou?r|background\s+colou?r)\s+of\s+the\s+(?:desktop|background|wallpaper)\b`)
	// "Show me where you see freeBSD text on the screen", "point out the
	// terminal on the screen": the thing asked to see is looked for on the
	// screen, a box is drawn around it and where it is is reported; when it
	// is not there, a message on the screen says so.
	reShowPrefix = regexp.MustCompile(`(?i)^\s*(?:please\s+)?(?:show(?:\s+me)?|point(?:\s+out|\s+to)?|highlight|mark|indicate|draw\s+(?:a\s+)?box(?:\s+around)?|circle|outline)\s+(.*)$`)
	reShowWhere  = regexp.MustCompile(`(?i)\bwhere\b`)
	reShowScreen = regexp.MustCompile(`(?i)\b(?:on|in)\s+(?:the\s+)?screen\b|\bon\s+screen\b|\byou\s+see\b|\bvisible\b|\bcan\s+see\b`)
	showStop     = map[string]bool{"where": true, "you": true, "i": true, "we": true, "see": true, "sees": true, "can": true, "do": true, "does": true,
		"on": true, "in": true, "the": true, "a": true, "an": true, "screen": true, "is": true, "are": true, "there": true, "it": true,
		"of": true, "to": true, "at": true, "me": true, "my": true, "this": true, "that": true, "please": true, "shown": true, "visible": true,
		"currently": true, "now": true, "display": true, "displayed": true, "point": true, "out": true, "locate": true, "find": true}
	showKindWords = map[string]bool{"text": true, "word": true, "words": true, "button": true, "link": true, "icon": true, "image": true,
		"label": true, "heading": true, "title": true, "window": true, "box": true, "bar": true, "field": true, "logo": true}
	timeValue       = regexp.MustCompile(`\b([01]?\d|2[0-3]):[0-5]\d\b`)
	clockPattern    = regexp.MustCompile(`\b([01]?\d|2[0-3])\s*[:.lI|;]\s*([0-5]\d)\b`)
	ambiguousOpener = regexp.MustCompile(`^(show me|tell me|list|name)\b`)
	// The verb a request to check a fact of the computer opens with ("check
	// the kernel version", "verify the hostname", "show me the kernel
	// version"): the thing asked for is a fact, not an action.
	reCheckFact = regexp.MustCompile(`^(?:please\s+|can you\s+|could you\s+)?(?:check|verify|show|display|tell me|report|print|find out|look at|what is|what's)\b`)
)

// parseQuestion tells whether a request is a question and what it asks.
func parseQuestion(text string, conceptID, conceptName string) *Question {
	t := strings.ToLower(strings.TrimSpace(text))
	// "is the file saved?", "does the file have unsaved changes?": answered
	// from the editor's title (the * marker) — before the memory questions,
	// whose "changes" word would otherwise claim it.
	if q := savedQuestion(t, conceptID); q != nil {
		q.Text = strings.TrimSpace(text)
		return q
	}
	// Questions about goals and memory ("what are my goals?", "what did I
	// ask you to remember?", "what was I doing?") are answered from the
	// semantic memory, not from the screen.
	if q := memoryQuestion(t); q != nil {
		q.Text = strings.TrimSpace(text)
		q.About = ""
		return q
	}
	// Reading a file's contents ("show me the contents of /root/greeting.txt",
	// "what does the file say?", "cat /root/greeting.txt") is answered by
	// reading that file, whatever the other words resolve to.
	if q := fileAskQuestion(text); q != nil {
		return q
	}
	// What a folder holds ("what files are in this folder?", "what is in the
	// Downloads folder?", "which files are in /root/docs?"): answered by
	// listing the folder on disk.
	if q := folderListQuestion(text); q != nil {
		return q
	}
	// "do the same for firefox" starts with "do" but is a command, not a
	// question: only "do you/i/we/they ..." asks.
	if strings.HasPrefix(t, "do ") && !strings.HasPrefix(t, "do you") && !strings.HasPrefix(t, "do i") && !strings.HasPrefix(t, "do we") && !strings.HasPrefix(t, "do they") && !strings.HasPrefix(t, "do it") {
		return nil
	}
	if reRefSameFor.MatchString(t) || isResumeRequest(t) {
		return nil
	}
	// "Show me where you see freeBSD text on the screen": the thing asked to
	// see is looked for on the screen.
	if q := showQuestion(t, conceptID); q != nil {
		q.Text = strings.TrimSpace(text)
		return q
	}
	// "check the kernel version", "show the hostname": a request to check a
	// fact of the computer is a fact question although no question word
	// ("what", "which") opens it — the verb is "check"/"verify"/"show".
	if !strings.Contains(t, "window") && reCheckFact.MatchString(t) {
		for _, f := range factQuestions {
			if f.words.MatchString(t) {
				return &Question{Kind: "fact", About: f.id, Text: strings.TrimSpace(text)}
			}
		}
	}
	// "show me the terminal" is a command; "tell me the time" is a question:
	// the ambiguous openers ask only when information words follow.
	if !strings.HasSuffix(t, "?") && ambiguousOpener.MatchString(t) && !timeWords.MatchString(t) && !countWords.MatchString(t) && !existsWords.MatchString(t) && !whatWords.MatchString(t) {
		return nil
	}
	asked := strings.HasSuffix(t, "?") || questionStart.MatchString(t)
	if !asked {
		return nil
	}
	// A question about the browser's tabs ("which tab is active?", "what
	// tabs are open?", "how many tabs?") is answered from the browser's tab
	// strip — before the window state questions: "which tab is active?" is
	// about a tab, not a window's state.
	if strings.Contains(t, "tab") {
		kind := "what"
		if countWords.MatchString(t) || strings.Contains(t, "how many") {
			kind = "count"
		}
		if tq := tabQuestion(&Question{Kind: kind, About: conceptID}, t); tq != nil {
			tq.Text = strings.TrimSpace(text)
			return tq
		}
	}
	// "is the terminal maximized?", "which window is active?", "is the file
	// manager on this workspace?": questions about a window's state, the
	// window in front, or the workspace a window is on are answered from the
	// window manager's own records before the generic existence/count
	// questions ("is the terminal running" must not be what "is the terminal
	// maximized" answers).
	if q := windowQuestion(t, conceptID); q != nil {
		q.Text = strings.TrimSpace(text)
		return q
	}
	// "what is open?", "what windows are open?", "list the open windows":
	// the list of open windows from the window manager, not an inventory of
	// every shape recognized on the screen (the engine used to answer "what
	// is open?" with "On screen: icon ×6, text ×8 …").
	if q := openWindowsQuestion(t); q != nil {
		q.Text = strings.TrimSpace(text)
		return q
	}
	q := &Question{About: conceptID}
	// A fact about the computer ("which version of kernel this system is
	// using?"): the concept asked for is the fact, wherever the tokenizer
	// put the other words.
	for _, f := range factQuestions {
		if f.words.MatchString(t) && !strings.Contains(t, "window") {
			return &Question{Kind: "fact", About: f.id}
		}
	}
	switch {
	case dateWords.MatchString(t) && !timeOnlyWords.MatchString(t) && (countWords.MatchString(t) == false || strings.Contains(t, "date")):
		// "what is the date?", "what day is it today?": the date, not the time.
		q.Kind = "date"
	case timeWords.MatchString(t) && (countWords.MatchString(t) == false || strings.Contains(t, "time")):
		q.Kind = "time"
	case countWords.MatchString(t):
		q.Kind = "count"
	case whereWords.MatchString(t):
		q.Kind = "where"
	case workspaceWords.MatchString(t):
		q.Kind = "workspace"
	case reAskColor.MatchString(t) && (strings.Contains(t, "background") || strings.Contains(t, "desktop") || strings.Contains(t, "wallpaper") ||
		conceptID == "desktop.wallpaper" || conceptID == "background" || conceptID == "desktop"):
		q.Kind = "color"
	case whatWords.MatchString(t):
		q.Kind = "what"
	case existsWords.MatchString(t):
		q.Kind = "exists"
	default:
		q.Kind = "what"
	}
	// "what time is it", "what's on the screen": the display is not the subject.
	if q.Kind == "time" || (q.Kind == "what" && (conceptID == "display" || conceptID == "desktop")) {
		q.About = ""
	}
	_ = conceptName
	// A question about the browser's tabs ("which tab is active?", "what
	// tabs are open?") is answered from the browser's tab strip.
	if strings.Contains(t, "tab") && (q.Kind == "what" || q.Kind == "count" || q.Kind == "exists" || q.Kind == "where") {
		return tabQuestion(q, t)
	}
	// What the browser's address bar shows ("what does the address bar
	// show?", "which site am I on?", "what page is open?"): read from the
	// address bar of the browser open now.
	if q.Kind == "what" || q.Kind == "exists" {
		words := strings.Fields(t)
		has := func(want ...string) bool {
			for _, w := range words {
				w = strings.Trim(w, "?,.!")
				for _, x := range want {
					if w == x {
						return true
					}
				}
			}
			return false
		}
		if has("address", "url", "site", "website") || (has("page") && has("open", "shown", "showing")) {
			return &Question{Kind: "site", About: "browser.url-bar", Text: strings.TrimSpace(text)}
		}
	}
	return q
}

// reWhatsOpen matches a question about which windows are open ("what is
// open?", "what's open?", "what windows are open?", "which windows are
// running?", "list the open windows", "what is open on the desktop?").
var reWhatsOpen = regexp.MustCompile(`^\s*(?:what(?:'s|\s+is|\s+are)?|which|list|name|show me|tell me)\s+(?:the\s+|all\s+)?(?:(?:programs?|apps?|applications?|windows?)\s+)?(?:that\s+are\s+|that\s+is\s+|are\s+|is\s+)?(?:open|opened|running)(?:\s+(?:right\s+now|now|currently|at\s+the\s+moment|on\s+the\s+desktop|on\s+the\s+screen))?(?:\s+(?:windows?|programs?|apps?|applications?))?\s*\??\s*$`)

// openWindowsQuestion recognises the general "what is open?" question: the
// answer is the window manager's list of open windows. A question that names
// its own subject (tabs, files, a folder, a page) is not this question.
func openWindowsQuestion(t string) *Question {
	if !reWhatsOpen.MatchString(t) {
		return nil
	}
	for _, other := range []string{"tab", "file", "folder", "directory", "page", "site", "document"} {
		if strings.Contains(t, other) {
			return nil
		}
	}
	return &Question{Kind: "count", About: CWindow}
}

// Speaker shows a message on the desktop that goes away by itself.
type Speaker interface {
	Say(ctx context.Context, text string, seconds int, x, y int) error
}

// Say shows a message box on the desktop for the given number of seconds at
// (x, y): rendered with the engine's font, override-redirect, taken down after.
func (HostActuator) Say(ctx context.Context, text string, seconds int, x, y int) error {
	return ShowMessage(ctx, text, seconds, x, y)
}

// quietSpot is where a box of the given size sits on the quietest part of the
// screen: low entropy (bare desktop, not text or detail) and under no window
// the window manager lists. A grid of 24 px cells is costed and a box-sized
// window is slid over it; the centre of the screen is the fallback.
func (r *Runner) quietSpot(w, h int) (int, int) {
	obs := r.s.LatestFrame()
	if obs == nil {
		return 960 - w/2, 540 - h/2
	}
	const cell = 24
	cols, rows := max(1, obs.W/cell), max(1, obs.H/cell)
	cost := make([]float64, cols*rows)
	chrome := browserChromeAreas(obs, r.s.graph)
	for cy := 0; cy < rows; cy++ {
		for cx := 0; cx < cols; cx++ {
			rect := Rect{X0: cx * cell, Y0: cy * cell, X1: min(obs.W, (cx+1)*cell), Y1: min(obs.H, (cy+1)*cell)}
			c := RegionEntropy(obs, rect, 4)
			if obs.underX11Window(rect) {
				c += 6
			}
			// The browser's own toolbar and tab strip are no resting place
			// either: an icon there opens the browser's menus and notices on
			// a hover alone (Chromium's Lens icon opens its image-search
			// notice over the page).
			for _, ch := range chrome {
				if ch.Overlaps(rect) {
					c += 12
					break
				}
			}
			cost[cy*cols+cx] = c
		}
	}
	bw, bh := max(1, (w+cell-1)/cell), max(1, (h+cell-1)/cell)
	best, bx, by := 1e9, (obs.W-w)/2, (obs.H-h)/2
	for cy := 0; cy+bh <= rows; cy++ {
		for cx := 0; cx+bw <= cols; cx++ {
			sum := 0.0
			for y := cy; y < cy+bh; y++ {
				for x := cx; x < cx+bw; x++ {
					sum += cost[y*cols+x]
				}
			}
			// Slightly prefer the middle of the screen among equally quiet places.
			sum += float64(abs64(cx+bw/2-cols/2)+abs64(cy+bh/2-rows/2)) * 0.01
			if sum < best {
				best, bx, by = sum, cx*cell, cy*cell
			}
		}
	}
	return max(0, bx), max(0, by)
}

// say reports the answer on the desktop when the actuator can show messages:
// large, where the screen is quiet, for long enough to read.
func (r *Runner) say(ctx context.Context, text string) string {
	act := r.deps.Actuator
	if sa, ok := act.(*steppingActuator); ok && sa.Actuator != nil {
		act = sa.Actuator // the stepping guard wraps the host actuator
	}
	sp, ok := act.(Speaker)
	if !ok {
		return ""
	}
	words := len(strings.Fields(text))
	seconds := sayDuration(words)
	w, h := MeasureMessage(text, sayFontPx)
	x, y := r.quietSpot(w, h)
	if err := sp.Say(ctx, text, seconds, x, y); err != nil {
		logf("answer box: %v", err)
		return ""
	}
	return fmt.Sprintf("shown on the desktop for %ds at (%d,%d)", seconds, x, y)
}

// answer finds the answer to a question and reports it.
func (r *Runner) answer(ctx context.Context, res *Resolution) error {
	q := res.Question
	if q == nil {
		return nil
	}
	r.event("judge", res.ConceptID, "", fmt.Sprintf("a question (%s%s): look for the answer", q.Kind, aboutSuffix(r, q.About)))
	var text string
	switch q.Kind {
	case "time":
		text = r.readClock(ctx)
	case "date":
		text = r.readDate(ctx)
	case "workspace":
		if isWindowConceptID(q.About) {
			text = r.workspaceAnswer(ctx, res, q)
		} else {
			text = r.currentWorkspaceAnswer(ctx)
		}
	case "count":
		text = r.countAnswer(ctx, res, q)
	case "exists":
		text = r.existsAnswer(ctx, res, q)
	case "where":
		text = r.whereAnswer(ctx, res, q)
	case "fact":
		text = r.factAnswer(ctx, q)
	case "goal":
		text = r.goalAnswer(q)
	case "memory":
		text = r.memoryAnswer(q)
	case "changes":
		text = r.changesAnswer(q)
	case "file":
		text = r.fileContentsAnswer(ctx, q)
	case "files":
		text = r.filesInFolderAnswer(ctx, q)
	case "color":
		text = r.colorAnswer(ctx, q)
	case "show":
		text = r.showAnswer(ctx, res, q)
	case "winstate":
		text = r.windowStateAnswer(ctx, res, q)
	case "activewindow":
		text = r.activeWindowAnswer(ctx, res, q)
	case "saved":
		text = r.savedAnswer(ctx, res, q)
	case "tabs":
		text = r.tabsAnswer(ctx, res, q)
	case "site":
		text = r.siteAnswer(ctx)
	default:
		text = r.whatAnswer(ctx, res)
	}
	if text == "" {
		return r.fail(ctx, fmt.Sprintf("the question is understood (%s%s) but the concept space knows no way to find the answer yet", q.Kind, aboutSuffix(r, q.About)))
	}
	// The exchange itself is kept: "what did I just ask?" has an answer.
	r.s.Memory().RememberElement(SemanticElement{Kind: ElemQuestion, Key: "last.question", Text: r.deps.Request, Importance: 0.4, Confidence: 0.9, Source: "user", Tier: TierShort, TaskIDs: []string{r.deps.TaskID}})
	r.s.Memory().RememberElement(SemanticElement{Kind: ElemAnswer, Key: "last.answer", Text: text, Importance: 0.5, Confidence: 0.9, Source: "engine", Tier: TierShort, TaskIDs: []string{r.deps.TaskID}})
	if shown := r.say(ctx, text); shown != "" {
		text += " (" + shown + ")"
	}
	return r.finish(executionengine.StatusCompleted, text)
}

// factAnswer reads a fact about the computer: the concept's own edge says
// which command prints the value (`uname -r` for the kernel version); with a
// terminal open the command is typed at its prompt the way a person would —
// the command line and Enter, nothing else — and what it printed is read off
// the terminal; the value itself is confirmed with the same command on this
// computer, so the answer never depends on reading the pixels alone.
func (r *Runner) factAnswer(ctx context.Context, q *Question) string {
	c, ok := r.s.graph.Get(q.About)
	if !ok {
		return ""
	}
	for _, e := range r.s.graph.Out(q.About, RelDoneBy) {
		cmd := e.MetaString("cmd")
		if cmd == "" {
			continue
		}
		r.event("act", q.About, "", "read the value: run `"+cmd+"` on this computer")
		r.subtask(3, "Read the "+c.Name, true, nil)
		act := r.deps.Actuator
		if r.raw != nil {
			act = r.raw // not the stepping wrapper: reading a value is not a step on the screen
		}
		rd, can := act.(interface {
			Read(ctx context.Context, command string) (string, error)
		})
		if !can {
			return ""
		}
		out, err := rd.Read(ctx, cmd)
		if err != nil {
			r.event("judge", q.About, "", "the command failed: "+err.Error())
			continue
		}
		value := strings.Join(strings.Fields(strings.TrimSpace(out)), " ")
		if value == "" {
			continue
		}
		// A terminal is open: the same command is typed at its prompt, so the
		// person sees the value being read where they work (`uname -r`).
		shownIn := ""
		if !r.deps.BehindTheScenes && r.deps.Actuator != nil && r.visibleTerminal(ctx) != nil {
			r.event("act", q.About, "desktop.terminal", "read the value in the terminal: "+cmd)
			r.subtask(3, "Read the "+c.Name+" (typing "+cmd+" in the terminal)", true, nil)
			ran, tout, terr := r.runVisiblePlain(ctx, cmd, "reading the "+c.Name, nil, true)
			switch {
			case ran && terr == nil && terminalShowsValue(tout, value):
				shownIn = fmt.Sprintf(" (typed %s in the terminal and read it there)", cmd)
			case ran && terr == nil:
				// The command ran in the terminal (the shell's prompt came
				// back after it); the letter reader is noisy on small
				// terminal text, and the value is the one this computer
				// reports for the same command.
				shownIn = fmt.Sprintf(" (typed %s in the terminal)", cmd)
			case ran && terr != nil:
				r.event("judge", q.About, "desktop.terminal", "the terminal did not show the value: "+terr.Error())
			}
		}
		// Remember what was read: reading the same thing later with a
		// different value creates a new revision of the fact (old → new,
		// when, command), so the engine can answer what changed.
		r.s.Memory().SetFactMeta("fact:"+q.About, q.About, value, 0.95, "command", 0, RevisionMeta{
			Cause: "observed", Source: "command", Confidence: 0.95,
			Reason: "read by `" + cmd + "`",
		})
		r.event("met", q.About, "", "the "+c.Name+" is "+value)
		if shownIn != "" {
			return fmt.Sprintf("The %s is %s%s.", c.Name, value, shownIn)
		}
		return fmt.Sprintf("The %s is %s.", c.Name, value)
	}
	return ""
}

// terminalShowsValue reports whether the text read off the terminal is the
// value: its first word (the version "7.0.0-56-generic", the host name) — or
// a close reading of it that shares its digits and letters — is on screen.
func terminalShowsValue(shown, value string) bool {
	if strings.TrimSpace(shown) == "" || strings.TrimSpace(value) == "" {
		return false
	}
	first := strings.Fields(value)[0]
	c := compactForMatch(shown)
	if strings.Contains(c, compactForMatch(first)) {
		return true
	}
	// The letter reader can misread a letter; the digits of a version are
	// what identify it ("7.0.0" in "7.0.0-56-generic").
	var digits strings.Builder
	for _, r2 := range first {
		if r2 >= '0' && r2 <= '9' {
			digits.WriteRune(r2)
		}
	}
	if digits.Len() >= 3 && strings.Contains(c, digits.String()) {
		return true
	}
	return false
}

func aboutSuffix(r *Runner, id string) string {
	if id == "" {
		return ""
	}
	if c, ok := r.s.graph.Get(id); ok {
		return " about the " + c.Name
	}
	return " about " + id
}

// readClock answers what the clock shows with the geometric letter reader:
// the panel clock's time line (the lower line of its area), else the clock
// popup's large digits (the clock is clicked open for that), else the system
// time (said to be so).
func (r *Runner) readClock(ctx context.Context) string {
	readIn := func(obs *Observation, area Rect) string {
		area = area.Clamp(obs.W, obs.H)
		if area.Empty() {
			return ""
		}
		px := &Pixels{obs: obs, prober: "qa"}
		// Labels inside the area (the clock's own lines), the lower ones first:
		// the time is below the date.
		var labels []*Evidence
		for _, l := range obs.Evidence("desktop.label") {
			if area.Pad(2).ContainsRect(l.Rect) {
				labels = append(labels, l)
			}
		}
		sort.SliceStable(labels, func(i, j int) bool { return labels[i].Rect.Y0 > labels[j].Rect.Y0 })
		for _, l := range labels {
			if t := l.DetailString("text"); t != "" {
				if m := clockValue(t); m != "" {
					return m
				}
			}
			if t, _ := readText(px, l.Rect, r.s.words()); t != "" {
				if m := clockValue(t); m != "" {
					return m
				}
			}
		}
		// No label was found: read the lower half of the area itself.
		if t, _ := readText(px, Rect{X0: area.X0, Y0: area.Y0 + area.H()/2, X1: area.X1, Y1: area.Y1}, r.s.words()); t != "" {
			return clockValue(t)
		}
		return ""
	}
	obs := r.observe(ctx, true)
	if obs == nil {
		return ""
	}
	// The clock's own prober (the panel item whose text reads a time) is run
	// here: on a frame that did not change the concepts are kept and their
	// probers are not run again, so the clock evidence may not be there yet.
	_ = r.s.ensureEvidence(ctx, obs, "de.panel-clock", 0)
	for _, e := range obs.Evidence("de.panel-clock") {
		if v := readIn(obs, e.Rect); v != "" {
			return "The panel clock shows " + v + "."
		}
	}
	// The clock popup shows the time in large digits: open it and read again
	// — unless it is open already (clicking the clock again would close it,
	// and a calendar popup shows the date, not the time).
	popupOpen := false
	for _, w := range x11WindowsOf(obs) {
		if !w.app() && clockPopupWindow(w) {
			popupOpen = true
		}
	}
	for _, clk := range obs.Evidence("de.panel-clock") {
		if popupOpen {
			break
		}
		cx, cy := clk.Rect.Center()
		r.event("act", "de.panel-clock", "", fmt.Sprintf("open the clock popup at (%d,%d) to read the time", cx, cy))
		_ = r.deps.Actuator.Click(ctx, cx, cy)
		sleepCtx(ctx, 900*time.Millisecond)
		again := r.observe(ctx, true)
		if again != nil {
			if v := readIn(again, Rect{X0: cx - 500, Y0: cy - 20, X1: cx + 500, Y1: cy + 700}); v != "" {
				_ = r.deps.Actuator.TapKey(ctx, "esc", nil) // close the popup
				sleepCtx(ctx, 300*time.Millisecond)
				return "The clock shows " + v + " (read from its popup)."
			}
			_ = r.deps.Actuator.TapKey(ctx, "esc", nil)
		}
		break
	}
	return "The clock on the panel could not be read; the system time is " + time.Now().Format("15:04:05 MST (Mon, 02 Jan 2006)") + "."
}

// readDate answers what the date is: the panel clock's date line (Xfce's
// clock shows the date above the time), else the clock popup's heading
// ("Thursday 31 December 2026") when it is open, else the system date (said
// to be so).
func (r *Runner) readDate(ctx context.Context) string {
	now := time.Now()
	obs := r.observe(ctx, true)
	if obs == nil {
		return ""
	}
	// The clock's own prober is run here (see readClock): the clock's
	// evidence may not be in the frame's kept concepts yet.
	_ = r.s.ensureEvidence(ctx, obs, "de.panel-clock", 0)
	px := &Pixels{obs: obs, prober: "qa"}
	words := r.s.words()
	isDate := func(t string) bool {
		low := strings.ToLower(t)
		return dateLineValue(low) != ""
	}
	// The panel clock's labels: the upper line is the date (the time is below).
	var labels []*Evidence
	for _, clk := range obs.Evidence("de.panel-clock") {
		for _, l := range obs.Evidence("desktop.label") {
			if clk.Rect.Pad(2).ContainsRect(l.Rect) {
				labels = append(labels, l)
			}
		}
	}
	sort.SliceStable(labels, func(i, j int) bool { return labels[i].Rect.Y0 < labels[j].Rect.Y0 })
	for _, l := range labels {
		if t := l.DetailString("text"); t != "" && isDate(t) {
			return "The panel clock shows the date " + dateLineValue(strings.ToLower(t)) + "."
		}
		if t, _ := readText(px, l.Rect, words); t != "" && isDate(t) {
			return "The panel clock shows the date " + dateLineValue(strings.ToLower(t)) + "."
		}
	}
	// No label was read as a date: read the upper line (the date sits above
	// the time in a two-line panel clock) of the clock's own area.
	for _, clk := range obs.Evidence("de.panel-clock") {
		area := clk.Rect.Clamp(obs.W, obs.H)
		if area.Empty() {
			continue
		}
		if t, _ := readText(px, Rect{X0: area.X0, Y0: area.Y0, X1: area.X1, Y1: area.Y0 + area.H()/2}, words); t != "" && isDate(t) {
			return "The panel clock shows the date " + dateLineValue(strings.ToLower(t)) + "."
		}
	}
	// The clock popup, when open, heads with the date in words.
	for _, w := range x11WindowsOf(obs) {
		if w.app() || !clockPopupWindow(w) {
			continue
		}
		for _, l := range obs.Evidence("desktop.label") {
			if !w.rect().Pad(4).ContainsRect(l.Rect) {
				continue
			}
			t := l.DetailString("text")
			if t == "" {
				t, _ = readText(px, l.Rect, words)
			}
			if v := dateInWords(t); v != "" {
				return "The clock shows " + v + " (read from its calendar popup)."
			}
		}
	}
	return "The date on the panel clock could not be read; the system date is " + now.Format("Monday, 2 January 2006") + "."
}

// dateLineValue reads a clock's date line ("2026-12-31", "31 Dec 2026",
// "12/31/2026") as a date in words; "" when it is not a date.
func dateLineValue(low string) string {
	low = strings.TrimSpace(strings.TrimPrefix(strings.TrimSpace(low), "date "))
	// The letter reader takes a zero in the panel's small date text for two
	// strokes "()" ("2()26-12-31"): a misread zero is still a zero in a date.
	low = normalizeClockText(low)
	if m := regexp.MustCompile(`\b(\d{4})-(\d{1,2})-(\d{1,2})\b`).FindStringSubmatch(low); m != nil {
		if t, err := time.Parse("2006-01-02", m[1]+"-"+m[2]+"-"+m[3]); err == nil {
			return t.Format("Mon, 2 Jan 2006")
		}
	}
	if m := regexp.MustCompile(`(?i)\b(\d{1,2})\s+(jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)[a-z]*\s+(\d{4})\b`).FindStringSubmatch(low); m != nil {
		if t, err := time.Parse("2 Jan 2006", m[1]+" "+strings.Title(m[2])+" "+m[3]); err == nil {
			return t.Format("Mon, 2 Jan 2006")
		}
	}
	if m := regexp.MustCompile(`\b(\d{1,2})/(\d{1,2})/(\d{4})\b`).FindStringSubmatch(low); m != nil {
		if t, err := time.Parse("1/2/2006", m[1]+"/"+m[2]+"/"+m[3]); err == nil {
			return t.Format("Mon, 2 Jan 2006")
		}
	}
	return ""
}

// capitalizeFirst upper-cases the first letter of a text.
func capitalizeFirst(s string) string {
	if s == "" {
		return s
	}
	return strings.ToUpper(s[:1]) + s[1:]
}

// dateInWords reads a date written in words ("Thursday 31 December 2026",
// "Dec 31, 2026"); "" when the text holds no date.
func dateInWords(text string) string {
	low := strings.ToLower(text)
	re := regexp.MustCompile(`(?i)\b((?:mon|tues|wednes|thurs|fri|satur|sun)day)?\s*(\d{1,2})\s+(january|february|march|april|may|june|july|august|september|october|november|december)\s+(\d{4})\b`)
	m := re.FindStringSubmatch(low)
	if m != nil {
		return capitalizeFirst(strings.TrimSpace(m[1] + " " + m[2] + " " + m[3] + " " + m[4]))
	}
	re = regexp.MustCompile(`(?i)\b(jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)[a-z]*\s+(\d{1,2}),?\s+(\d{4})\b`)
	if m = re.FindStringSubmatch(low); m != nil {
		return strings.TrimSpace(m[2] + " " + m[1] + " " + m[3])
	}
	return ""
}

// workspaceAnswer says which workspace (virtual desktop) is shown: the
// window manager's current desktop, else the switcher's shaded cell.
func (r *Runner) currentWorkspaceAnswer(ctx context.Context) string {
	obs := r.observe(ctx, true)
	if obs == nil {
		return ""
	}
	cur, n := x11Desktops(obs)
	if cur < 0 || n <= 0 {
		if cells, cc := PagerCells(obs); len(cells) > 0 {
			cur, n = cc, len(cells)
		}
	}
	if cur < 0 || n <= 0 {
		return "There is only one workspace."
	}
	// What is on it: the windows the window manager lists on this desktop.
	var titles []string
	for _, w := range x11WindowsOf(obs) {
		if w.app() && !w.Minimized {
			titles = append(titles, strings.TrimSpace(w.Title))
		}
	}
	msg := fmt.Sprintf("You are on workspace %d of %d", cur+1, n)
	if len(titles) == 0 {
		msg += " (no windows on it)."
	} else {
		msg += fmt.Sprintf(" (%s).", strings.Join(titles, ", "))
	}
	return msg
}

// normalizeClockText puts back the zero the letter reader takes for two
// strokes "()" in the panel clock's small text ("2():36" is 20:36,
// "2()26-12-31" is 2026-12-31).
func normalizeClockText(t string) string {
	return strings.ReplaceAll(t, "()", "0")
}

// clockValue finds a time of day in a reading. The letter reader may take a
// colon for a dot, a space or a letter, and drop a leading zero: "13:33",
// "9 05", "13.33" are all times.
func clockValue(text string) string {
	t := normalizeClockText(strings.ToLower(text))
	// A zero read as the letter "o"/"O" ("2O:36") is a zero in a time.
	t = strings.NewReplacer("O", "0", "o", "0").Replace(t)
	m := clockPattern.FindStringSubmatch(t)
	if m == nil {
		return ""
	}
	h := strings.TrimLeft(m[1], "0")
	if h == "" {
		h = "0"
	}
	return h + ":" + m[2]
}

// programTitle names a window's program from its title (the part before " - ").
func programTitle(title string) string {
	if i := strings.Index(title, " - "); i > 0 {
		return title[i+3:]
	}
	return title
}

// countAnswer counts what the question is about: windows (the window
// manager's, visible and minimized), a program's windows, or the instances of
// a concept recognized on screen.
func (r *Runner) countAnswer(ctx context.Context, res *Resolution, q *Question) string {
	obs := r.observe(ctx, true)
	if obs == nil {
		return ""
	}
	about := q.About
	if about == "" {
		if res.ConceptID == CWindow || res.ConceptID == "program" {
			about = res.ConceptID
		}
	}
	if about == CWindow || about == "program" || about == "" {
		var visible, minimized []string
		for _, w := range x11WindowsOf(obs) {
			if !w.app() || w.Title == "" {
				continue
			}
			if w.Minimized {
				minimized = append(minimized, programTitle(w.Title))
			} else {
				visible = append(visible, programTitle(w.Title))
			}
		}
		n := len(visible) + len(minimized)
		switch {
		case n == 0:
			return "No window is open."
		case len(minimized) == 0:
			return fmt.Sprintf("%d window(s) are open: %s.", n, strings.Join(visible, ", "))
		case len(visible) == 0:
			return fmt.Sprintf("%d window(s) are open, all minimized: %s.", n, strings.Join(minimized, ", "))
		default:
			return fmt.Sprintf("%d window(s) are open: %s; minimized: %s.", n, strings.Join(visible, ", "), strings.Join(minimized, ", "))
		}
	}
	cid := about
	if r.s.graph.IsA(cid, "program") {
		var visible, minimized []string
		for _, w := range r.x11ProgramWindows(obs, cid) {
			if w.Minimized {
				minimized = append(minimized, w.Title)
			} else {
				visible = append(visible, w.Title)
			}
		}
		name := res.ConceptName
		if c, ok := r.s.graph.Get(cid); ok {
			name = c.Name
		}
		n := len(visible) + len(minimized)
		if n == 0 {
			return fmt.Sprintf("No %s window is open.", name)
		}
		return fmt.Sprintf("%d %s window(s) are open (%d minimized).", n, name, len(minimized))
	}
	// Anything else: what is recognized of it on screen.
	n := 0
	for _, inst := range r.s.NewEvaluator(obs).Evaluate(ctx, cid, 24) {
		if inst.Identified {
			n++
		}
	}
	return fmt.Sprintf("%d %s(s) recognized on screen.", n, res.ConceptName)
}

// existsAnswer says whether the thing is there: a window or a program (also
// when minimized, also when merely installed).
func (r *Runner) existsAnswer(ctx context.Context, res *Resolution, q *Question) string {
	obs := r.observe(ctx, true)
	if obs == nil {
		return ""
	}
	about := q.About
	if about == "" || about == "program" {
		about = res.ConceptID
	}
	if about == CWindow || about == "desktop" || about == "display" || about == "" {
		var titles []string
		for _, w := range x11WindowsOf(obs) {
			if w.app() && w.Title != "" {
				titles = append(titles, programTitle(w.Title))
			}
		}
		if len(titles) == 0 {
			return "No. No window is open."
		}
		return "Yes. Open: " + strings.Join(titles, ", ") + "."
	}
	if r.s.graph.IsA(about, "program") {
		ws := r.x11ProgramWindows(obs, about)
		if len(ws) > 0 {
			min := 0
			for _, w := range ws {
				if w.Minimized {
					min++
				}
			}
			if min == len(ws) {
				return fmt.Sprintf("Yes. The %s is running, minimized (%d window).", res.ConceptName, min)
			}
			return fmt.Sprintf("Yes. The %s is running (%d window(s), %d minimized).", res.ConceptName, len(ws), min)
		}
		if n := len(r.commandsFor(&Resolution{ConceptID: about, ActOn: about, ActionID: "act.open", ConceptName: res.ConceptName}, Plan{Command: true})); n > 0 {
			// Not on this workspace — but running on another one: the window
			// manager lists every window with its desktop.
			cur, _ := x11Desktops(obs)
			if desks := r.windowsOnOtherDesktops(about, cur); len(desks) > 0 {
				where := "another workspace"
				if len(desks) == 1 {
					where = fmt.Sprintf("workspace %d", desks[0]+1)
				}
				return fmt.Sprintf("No. The %s is running on %s, not on this one (workspace %d).", res.ConceptName, where, cur+1)
			}
			return fmt.Sprintf("No. The %s is installed but not running.", res.ConceptName)
		}
		return fmt.Sprintf("No %s is running.", res.ConceptName)
	}
	for _, inst := range r.s.NewEvaluator(obs).Evaluate(ctx, about, 8) {
		if inst.Identified {
			return fmt.Sprintf("Yes. The %s is on screen at (%d,%d)–(%d,%d).", res.ConceptName, inst.Rect.X0, inst.Rect.Y0, inst.Rect.X1, inst.Rect.Y1)
		}
	}
	return fmt.Sprintf("No %s is on screen.", res.ConceptName)
}

// windowsOnOtherDesktops lists the desktops (0-based) the program's windows
// are on, as `wmctrl -lx` lists them — the window manager's client list
// covers every workspace, the observation's only the current one.
func (r *Runner) windowsOnOtherDesktops(pid string, current int) []int {
	if r.deps.Actuator == nil || pid == "" {
		return nil
	}
	act := r.deps.Actuator
	if sa, ok := act.(*steppingActuator); ok && sa.Actuator != nil {
		act = sa.Actuator
	}
	rd, ok := act.(interface {
		Read(ctx context.Context, command string) (string, error)
	})
	if !ok {
		return nil
	}
	out, err := rd.Read(context.Background(), "wmctrl -lx 2>/dev/null")
	if err != nil {
		return nil
	}
	var desks []int
	for _, line := range strings.Split(out, "\n") {
		fs := strings.Fields(line)
		if len(fs) < 4 {
			continue
		}
		d, err := strconv.Atoi(fs[1])
		if err != nil || d < 0 || d == current {
			continue
		}
		cls := fs[2]
		w := x11Window{Title: strings.Join(fs[4:], " ")}
		if i := strings.Index(cls, "."); i >= 0 {
			w.Class, w.Instance = cls[i+1:], cls[:i]
		} else {
			w.Class = cls
		}
		if !r.windowNamesProgram(w, pid) {
			continue
		}
		found := false
		for _, x := range desks {
			if x == d {
				found = true
			}
		}
		if !found {
			desks = append(desks, d)
		}
	}
	return desks
}

// whereAnswer says where the thing is on screen, in pixels and in words.
func (r *Runner) whereAnswer(ctx context.Context, res *Resolution, q *Question) string {
	cid := q.About
	if cid == "" {
		cid = res.ConceptID
	}
	obs := r.observe(ctx, true)
	if obs == nil {
		return ""
	}
	var best *Instance
	for _, inst := range r.s.NewEvaluator(obs).Evaluate(ctx, cid, 8) {
		if inst.Identified && (best == nil || inst.Posterior > best.Posterior) {
			best = inst
		}
	}
	if best == nil {
		return fmt.Sprintf("The %s is not on screen.", res.ConceptName)
	}
	screen := obsRectSize(r)
	var parts []string
	for _, side := range []string{"left", "right", "top", "bottom"} {
		if inScreenRegion(best.Rect, side, screen) {
			parts = append(parts, map[string]string{"left": "left half", "right": "right half", "top": "upper half", "bottom": "lower half"}[side])
		}
	}
	return fmt.Sprintf("The %s is at (%d,%d)–(%d,%d), %s.", res.ConceptName, best.Rect.X0, best.Rect.Y0, best.Rect.X1, best.Rect.Y1, strings.Join(parts, ", "))
}

// ---- Window state, active window and workspace questions -------------------

var (
	// A window state flag the window manager keeps for a window.
	reSavedQ    = regexp.MustCompile(`(?i)\b(saved|unsaved|modified)\b`)
	reWinStateQ = regexp.MustCompile(`(?i)\b(maximi[sz]ed|minimi[sz]ed|fullscreen|full[- ]screen|tiled|shaded|rolled up|snapped|hidden|visible|shown|active|focused)\b`)
	// "which window is active?", "what is the active window?", "which window
	// is in front?".
	reWinActiveQ = regexp.MustCompile(`(?i)\bactive\s+(?:window|app|application|program)\b|\b(?:window|app|application|program)\s+(?:is\s+)?(?:in\s+front|on\s+top)\b|\b(?:which|what)\s+(?:window|app|application|program)\b[^?]*\b(?:active|focus(?:ed)?|in\s+front|on\s+top)\b`)
	reWorkspaceQ = regexp.MustCompile(`(?i)\bworkspace\b|\bvirtual\s+desktop\b`)
	reWsNumberQ  = regexp.MustCompile(`(?i)workspace\s+(\d+)`)
)

// windowQuestion reads the questions that are about a window's state, the
// window in front, or the workspace a window is on. Only a window (a program
// or the window itself) has these: a question about the desktop's own
// settings ("what colour is the desktop background?") is left to the generic
// questions.
// savedQuestion recognises "is the file saved?" / "does the file have
// unsaved changes?" / "is the document modified?" — a question about the
// editor's modified marker, whatever concept the other words resolve to.
func savedQuestion(t string, conceptID string) *Question {
	if !reSavedQ.MatchString(t) {
		return nil
	}
	if !(strings.HasSuffix(t, "?") || questionStart.MatchString(t)) {
		return nil
	}
	// "what was saved?" / "what did you save?" is a memory question
	if strings.Contains(t, "what") || strings.Contains(t, "which") || strings.Contains(t, "did you") || strings.Contains(t, "do you") {
		return nil
	}
	return &Question{Kind: "saved", About: conceptID}
}

func windowQuestion(t string, conceptID string) *Question {
	if q := savedQuestion(t, conceptID); q != nil {
		return q
	}
	if !isWindowConceptID(conceptID) {
		return nil
	}
	if reWorkspaceQ.MatchString(t) {
		q := &Question{Kind: "workspace", About: conceptID}
		switch {
		case strings.Contains(t, "which workspace") || strings.Contains(t, "what workspace"):
			q.Query = "which"
		case strings.Contains(t, "this workspace") || strings.Contains(t, "current workspace"):
			q.Query = "this"
		default:
			if m := reWsNumberQ.FindStringSubmatch(t); m != nil {
				q.Query = "number:" + m[1]
			} else {
				q.Query = "this"
			}
		}
		return q
	}
	if reWinActiveQ.MatchString(t) {
		return &Question{Kind: "activewindow", About: conceptID}
	}
	if m := reWinStateQ.FindStringSubmatch(t); m != nil {
		return &Question{Kind: "winstate", About: conceptID, Query: strings.ToLower(m[1])}
	}
	return nil
}

// isWindowConceptID reports whether a resolved concept is a window (a
// program or the window itself), not the desktop, display or a workspace.
func isWindowConceptID(id string) bool {
	switch id {
	case "", "display", "desktop", "workspace", "background", "desktop.wallpaper":
		return false
	}
	return true
}

// activeAppWindow is the application window the window manager reports as
// active (focused) on screen, if any.
func activeAppWindow(obs *Observation) *x11Window {
	if obs == nil {
		return nil
	}
	for _, w := range x11WindowsOf(obs) {
		if w.app() && w.Active && !w.Minimized && w.Width > 0 && w.Height > 0 {
			ww := w
			return &ww
		}
	}
	return nil
}

// isTiledWindow reports whether a window fills one half of the work area
// beside the screen's middle (a left or right half, not maximized).
func (r *Runner) isTiledWindow(obs *Observation, w x11Window) bool {
	if w.Maximized || w.Fullscreen || w.Minimized || w.Shaded {
		return false
	}
	work := desktopWorkArea(obs)
	if work.Empty() || work.W() <= 0 {
		return false
	}
	rw := w.rect()
	half := work.W() / 2
	if abs64(rw.W()-half) > 40 {
		return false
	}
	return abs64(rw.X0-work.X0) <= 40 || abs64(rw.X1-work.X1) <= 40
}

// windowProgramName names the program a window belongs to: the program
// concept whose window it is, else the window's class.
func (r *Runner) windowProgramName(w x11Window) string {
	for _, c := range r.s.graph.Concepts() {
		if c.ID == "program" || !r.s.graph.IsA(c.ID, "program") {
			continue
		}
		if r.windowNamesProgram(w, c.ID) {
			return c.Name
		}
	}
	if w.Class != "" {
		return w.Class
	}
	return w.Title
}

// windowStateAnswer answers "is the terminal maximized?" (and minimized,
// fullscreen, tiled, shaded, visible, active) from what the window manager
// reports about the program's window: its state flags (_NET_WM_STATE) and
// its frame — the being-open of the program is not the state asked about.
func (r *Runner) windowStateAnswer(ctx context.Context, res *Resolution, q *Question) string {
	obs := r.observe(ctx, true)
	if obs == nil {
		return ""
	}
	about := q.About
	if about == "" {
		about = res.ConceptID
	}
	name := res.ConceptName
	if c, ok := r.s.graph.Get(about); ok && c.Name != "" {
		name = c.Name
	}
	var wins []x11Window
	if about == CWindow || about == "desktop.window" || about == "program" {
		if w := activeAppWindow(obs); w != nil {
			wins = append(wins, *w)
		}
	} else {
		wins = r.x11ProgramWindows(obs, about)
	}
	state := q.Query
	if len(wins) == 0 {
		return fmt.Sprintf("No. No %s window is open.", name)
	}
	yes := false
	for _, w := range wins {
		switch state {
		case "maximized", "maximised":
			yes = yes || w.Maximized
		case "fullscreen", "full-screen":
			yes = yes || w.Fullscreen
		case "minimized", "minimised":
			yes = yes || w.Minimized
		case "shaded", "rolled up":
			yes = yes || w.Shaded
		case "hidden":
			yes = yes || w.Minimized || w.Shaded
		case "visible", "shown":
			yes = yes || (!w.Minimized && !w.Shaded)
		case "active", "focused":
			yes = yes || w.Active
		case "tiled", "snapped":
			yes = yes || r.isTiledWindow(obs, w)
		}
	}
	w := wins[0]
	where := fmt.Sprintf("%dx%d at %d,%d", w.Width, w.Height, w.X, w.Y)
	note := ""
	if w.Minimized {
		note = "; its window is minimized"
	} else if w.Shaded {
		note = "; its window is rolled up"
	}
	if state == "minimized" || state == "minimised" {
		if yes {
			return fmt.Sprintf("Yes. The %s is minimized (%s).", name, where)
		}
		return fmt.Sprintf("No. The %s is not minimized (%s).", name, where)
	}
	if yes {
		if state == "tiled" || state == "snapped" {
			side := "left"
			if cx, _ := w.rect().Center(); cx >= obs.W/2 {
				side = "right"
			}
			return fmt.Sprintf("Yes. The %s is tiled to the %s half (%s%s).", name, side, where, note)
		}
		return fmt.Sprintf("Yes. The %s is %s (%s%s).", name, state, where, note)
	}
	return fmt.Sprintf("No. The %s is not %s (%s%s).", name, state, where, note)
}

// activeWindowAnswer answers "which window is active?": the window the
// window manager reports as focused, by its program and title; with no
// window in front it says so (the desktop has focus).
func (r *Runner) activeWindowAnswer(ctx context.Context, res *Resolution, q *Question) string {
	obs := r.observe(ctx, true)
	if obs == nil {
		return ""
	}
	w := activeAppWindow(obs)
	if w == nil {
		n := 0
		for _, x := range x11WindowsOf(obs) {
			if x.app() && x.Width > 0 && x.Height > 0 {
				n++
			}
		}
		if n == 0 {
			return "No window is active — no window is open."
		}
		return "No window is active — the desktop has focus (every window is minimized or behind it)."
	}
	name := r.windowProgramName(*w)
	where := fmt.Sprintf("%dx%d at %d,%d", w.Width, w.Height, w.X, w.Y)
	if q != nil && q.About != "" && q.About != CWindow && q.About != "desktop.window" && q.About != "program" {
		want := res.ConceptName
		if c, ok := r.s.graph.Get(q.About); ok && c.Name != "" {
			want = c.Name
		}
		if r.windowNamesProgram(*w, q.About) {
			return fmt.Sprintf("Yes. The %s is the active window (%q, %s).", want, w.Title, where)
		}
		return fmt.Sprintf("No. The active window is the %s (%q), not the %s.", name, w.Title, want)
	}
	return fmt.Sprintf("The active window is the %s: %q (%s).", name, w.Title, where)
}

// workspaceAnswer answers "is the file manager on this workspace?" and
// "which workspace is the file manager on?" from the window manager's own
// records: the current desktop (_NET_CURRENT_DESKTOP) and the workspace of
// every window (_NET_WM_DESKTOP) — a window on another workspace is unmapped,
// so the on-screen snapshot alone cannot tell where it is.
func (r *Runner) workspaceAnswer(ctx context.Context, res *Resolution, q *Question) string {
	obs := r.observe(ctx, true)
	if obs == nil {
		return ""
	}
	cur, n := x11Desktops(obs)
	about := q.About
	if about == "" {
		about = res.ConceptID
	}
	name := res.ConceptName
	if c, ok := r.s.graph.Get(about); ok && c.Name != "" {
		name = c.Name
	}
	type wsWindow struct {
		desktop   int
		minimized bool
	}
	var wins []wsWindow
	seen := map[uint32]bool{}
	all := about == "" || about == CWindow || about == "desktop.window" || about == "program"
	for _, w := range x11WindowsOf(obs) {
		if !w.app() || seen[w.ID] {
			continue
		}
		if !all && !r.windowNamesProgram(w, about) {
			continue
		}
		wins = append(wins, wsWindow{desktop: w.Desktop, minimized: w.Minimized})
		seen[w.ID] = true
	}
	// Windows on other workspaces are unmapped and absent from the snapshot:
	// the window manager's client list knows the workspace of each.
	for _, c := range x11WindowDesktopsFn(*config.Display) {
		if seen[c.ID] {
			continue
		}
		if !all && !r.windowNamesProgram(x11Window{Class: c.Class, Instance: c.Instance, Title: c.Title}, about) {
			continue
		}
		wins = append(wins, wsWindow{desktop: c.Desktop})
		seen[c.ID] = true
	}
	if len(wins) == 0 {
		return fmt.Sprintf("No. No %s window is open.", name)
	}
	wsName := func(d int) string {
		if d < 0 {
			return "on every workspace"
		}
		if n > 0 {
			return fmt.Sprintf("workspace %d of %d", d+1, n)
		}
		return fmt.Sprintf("workspace %d", d+1)
	}
	onCur := 0
	for _, w := range wins {
		if w.desktop == cur || w.desktop == -1 {
			onCur++
		}
	}
	switch {
	case strings.HasPrefix(q.Query, "number:"):
		want, _ := strconv.Atoi(strings.TrimPrefix(q.Query, "number:"))
		if want < 1 {
			want = 1
		}
		for _, w := range wins {
			if w.desktop == want-1 || w.desktop == -1 {
				return fmt.Sprintf("Yes. The %s is on %s.", name, wsName(w.desktop))
			}
		}
		return fmt.Sprintf("No. The %s is on %s.", name, wsName(wins[0].desktop))
	case q.Query == "which":
		return fmt.Sprintf("The %s is on %s.", name, wsName(wins[0].desktop))
	}
	if cur >= 0 && n > 0 {
		if onCur > 0 {
			return fmt.Sprintf("Yes. The %s is on this workspace (%s).", name, wsName(cur))
		}
		return fmt.Sprintf("No. The %s is on %s — this is %s.", name, wsName(wins[0].desktop), wsName(cur))
	}
	if onCur > 0 {
		return fmt.Sprintf("Yes. The %s is on this workspace.", name)
	}
	return fmt.Sprintf("No. The %s is on %s.", name, wsName(wins[0].desktop))
}

// whatAnswer lists what is on screen: the concepts recognized, with counts
// (and the window manager's windows when the question is about them).
func (r *Runner) whatAnswer(ctx context.Context, res *Resolution) string {
	// A question about a named thing ("what does the calculator show?",
	// "what does the file say?") is answered about that thing, not with an
	// inventory of everything on the screen.
	if res != nil && res.Question != nil && res.Question.About != "" {
		if text := r.thingValueAnswer(ctx, res.Question.About); text != "" {
			return text
		}
	}
	obs := r.observe(ctx, true)
	if obs == nil {
		return ""
	}
	counts := map[string]int{}
	for _, inst := range r.seen {
		if inst != nil && inst.Identified {
			counts[inst.ConceptName]++
		}
	}
	if len(counts) == 0 {
		counts = map[string]int{}
		for _, e := range obs.AllEvidence() {
			if c, ok := r.s.graph.Get(e.ConceptID); ok && !c.Hidden {
				counts[c.Name]++
			}
		}
	}
	if res.ConceptID == CWindow {
		return r.countAnswer(ctx, res, &Question{Kind: "count", About: CWindow})
	}
	if len(counts) == 0 {
		return "Nothing is recognized on the screen."
	}
	names := make([]string, 0, len(counts))
	for n := range counts {
		names = append(names, n)
	}
	sort.Strings(names)
	var parts []string
	for _, n := range names {
		parts = append(parts, fmt.Sprintf("%s ×%d", n, counts[n]))
	}
	return "On screen: " + strings.Join(parts, ", ") + "."
}

var (
	reFolderWhatIn = regexp.MustCompile(`(?i)\bwhat(?:'s|\s+is|\s+are)?\s+(?:the\s+|all\s+)?(?:files?|folders?|directories|contents?|items?|entries)?\s*(?:are\s+)?(?:in|inside)\s+`)
	reFolderWhich  = regexp.MustCompile(`(?i)^\s*(?:what|which)\b.*\b(?:files?|folders?|directories|contents?|items?|entries)\b`)
)

// folderListQuestion recognises a question about what a folder holds ("what
// files are in this folder?", "what is in the Downloads folder?", "which
// files are in /root/docs?"): the answer is the folder's listing, read off
// disk. A command to list ("list the files in /root/docs") is not a question
// and keeps the listing's own way.
func folderListQuestion(text string) *Question {
	t := strings.ToLower(strings.TrimSpace(text))
	if t == "" {
		return nil
	}
	if !strings.HasPrefix(t, "what") && !strings.HasPrefix(t, "which") {
		return nil
	}
	if !reFolderWhatIn.MatchString(t) && !reFolderWhich.MatchString(t) {
		return nil
	}
	p := literalPath(text)
	if p == "" {
		p = extractPath(text)
	}
	aboutFolder := strings.Contains(t, "folder") || strings.Contains(t, "directory") ||
		strings.Contains(t, "subfolder") || strings.Contains(t, "downloads") ||
		strings.Contains(t, "documents") || strings.Contains(t, "desktop") ||
		strings.Contains(t, "home") || p != "" ||
		strings.Contains(t, "what's in") || strings.Contains(t, "what is in") || strings.Contains(t, "what are in")
	if !aboutFolder {
		return nil
	}
	return &Question{Kind: "files", About: "folder", Text: strings.TrimSpace(text), Query: p}
}

// filesInFolderAnswer lists what a folder holds: the folder the question
// names (a path), else the folder the file manager shows ("this folder"),
// the terminal's folder, or home.
func (r *Runner) filesInFolderAnswer(ctx context.Context, q *Question) string {
	dir := strings.TrimSpace(q.Query)
	if dir != "" {
		dir = expandPath(dir)
	} else {
		if fm := r.fileManagerWindow(ctx); fm != nil {
			dir = r.fmCurrentFolder(ctx, fm)
		}
		if dir == "" {
			if f, ok := r.s.Memory().GetFact("fm.folder"); ok {
				if p, ok := f.Value.(string); ok {
					dir = p
				}
			}
		}
		if dir == "" {
			if f, ok := r.s.Memory().GetFact("terminal.cwd"); ok {
				if p, ok := f.Value.(string); ok {
					dir = p
				}
			}
		}
		if dir == "" {
			dir = homeDir()
		}
	}
	dir = filepath.Clean(dir)
	if st, err := os.Stat(dir); err != nil || !st.IsDir() {
		return fmt.Sprintf("The folder %s is not there.", dir)
	}
	names := dirNames(dir)
	if len(names) == 0 {
		return fmt.Sprintf("The folder %s is empty.", dir)
	}
	r.event("met", "folder", "", fmt.Sprintf("listed %s: %s", dir, strings.Join(names, ", ")))
	return fmt.Sprintf("The folder %s holds %d entries: %s.", dir, len(names), strings.Join(names, ", "))
}

// fileAskQuestion recognises a request to read a file's contents: "show me the
// contents of /root/greeting.txt", "what's in /root/a.txt", "read the file
// notes.txt", "cat /root/a.txt", "what does the file say?". The path (or name)
// the request names is the question's query; a question that names no file
// ("what does the file say?") is about the file named or opened last.
func fileAskQuestion(text string) *Question {
	t := strings.ToLower(strings.TrimSpace(text))
	if t == "" {
		return nil
	}
	// A command about a folder ("show me the contents of the Downloads
	// folder") is not a file read: the folder's contents are listed, the file
	// listing's own way. A path that is a folder on disk ("what is in
	// /root/docs?") is the same.
	if strings.Contains(t, "folder") || strings.Contains(t, "directory") {
		return nil
	}
	if p := literalPath(text); p != "" {
		if pathLooksLikeDir(p) {
			return nil
		}
		if st, err := os.Stat(expandPath(p)); err == nil && st.IsDir() {
			return nil
		}
	}
	if !(reShowContents.MatchString(t) || reWhatsIn.MatchString(t) || reFileSays.MatchString(t) || reReadFile.MatchString(t)) {
		return nil
	}
	q := &Question{Kind: "file", About: "file", Text: strings.TrimSpace(text)}
	if p := literalPath(text); p != "" {
		q.Query = p
	} else if p := extractPath(text); p != "" {
		q.Query = p
	} else if name := fileNameIn(text); name != "" {
		q.Query = name
	}
	return q
}

// fileContentsAnswer reads a file and reports what it holds.
func (r *Runner) fileContentsAnswer(ctx context.Context, q *Question) string {
	path := strings.TrimSpace(q.Query)
	if path != "" {
		path = r.resolveFileQueryPath(path)
	}
	if path == "" {
		// "what does the file say?": the file opened or named last.
		path = r.recentFilePath()
	}
	if path == "" {
		// "what is in the archive?": the newest archive in Downloads, what
		// this session (or the last download) put there.
		if a := newestArchiveInDownloads(); a != "" {
			path = a
		}
	}
	if path == "" {
		return "No file is known to read: name the file (its path) and ask again."
	}
	st, err := os.Stat(path)
	if err != nil {
		return fmt.Sprintf("The file %s is not there.", path)
	}
	if st.IsDir() {
		names := dirNames(path)
		if len(names) == 0 {
			return fmt.Sprintf("The folder %s is empty.", path)
		}
		return fmt.Sprintf("The folder %s holds: %s.", path, strings.Join(names, ", "))
	}
	// An archive is not text: what it holds is its entries, listed with the
	// archive's own reader (tar -tf / zip) instead of its bytes read as text.
	if isArchiveFile(path) {
		if ents := archiveEntries(path); len(ents) > 0 {
			var names []string
			for _, n := range ents {
				n = strings.TrimSuffix(strings.TrimPrefix(strings.TrimSpace(n), "./"), "/")
				if n != "" && n != "." {
					names = append(names, n)
				}
			}
			if len(names) == 0 {
				return fmt.Sprintf("The archive %s is empty (it holds no entries).", path)
			}
			const maxArchiveAnswer = 40
			shown := names
			more := ""
			if len(shown) > maxArchiveAnswer {
				more = fmt.Sprintf(" … (%d entries in all)", len(names))
				shown = shown[:maxArchiveAnswer]
			}
			return fmt.Sprintf("The archive %s holds: %s%s.", path, strings.Join(shown, ", "), more)
		}
	}
	data, err := os.ReadFile(path)
	if err != nil {
		return fmt.Sprintf("The file %s could not be read: %v", path, err)
	}
	body := strings.Join(strings.Fields(string(data)), " ")
	if body == "" {
		return fmt.Sprintf("The file %s is empty.", path)
	}
	const maxFileAnswer = 400
	if runes := []rune(body); len(runes) > maxFileAnswer {
		body = string(runes[:maxFileAnswer]) + "…"
	}
	return fmt.Sprintf("The file %s contains: %s", path, body)
}

// resolveFileQueryPath turns the file a question names into a path: an
// absolute or ~ path as written, else a bare name looked for in the folder
// shown, the terminal's folder and home.
func (r *Runner) resolveFileQueryPath(p string) string {
	if strings.HasPrefix(p, "/") || strings.HasPrefix(p, "~") {
		return expandPath(p)
	}
	if strings.Contains(p, "/") {
		return expandPath(p)
	}
	for _, dir := range r.foldersForFile(p) {
		cand := dir + "/" + p
		if st, err := os.Stat(cand); err == nil && !st.IsDir() {
			return cand
		}
	}
	for _, dir := range r.foldersForFile(p) {
		if st, err := os.Stat(dir); err == nil && st.IsDir() {
			return dir + "/" + p
		}
	}
	return expandPath(p)
}

// foldersForFile are the folders a bare file name is looked for in: the
// folder the file manager shows, the terminal's folder, and home.
func (r *Runner) foldersForFile(name string) []string {
	var out []string
	for _, key := range []string{"fm.folder", "terminal.cwd"} {
		if f, ok := r.s.Memory().GetFact(key); ok {
			if p, ok := f.Value.(string); ok && p != "" {
				out = append(out, filepath.Clean(expandPath(p)))
			}
		}
	}
	if h := homeDir(); h != "" {
		out = append(out, h)
	}
	return uniq(out)
}

// recentFilePath is the file most recently named in the session (an opened
// file, a path the user gave), "" when none exists.
func (r *Runner) recentFilePath() string {
	if f, ok := r.s.Memory().GetFact("last.file"); ok {
		if p, ok := f.Value.(string); ok && p != "" {
			return expandPath(p)
		}
	}
	els := r.s.Memory().ElementsOfKind(ElemValue)
	sort.SliceStable(els, func(i, j int) bool { return els[i].LastSeen.After(els[j].LastSeen) })
	for _, el := range els {
		t := strings.TrimSpace(el.Text)
		if !strings.HasPrefix(t, "/") && !strings.HasPrefix(t, "~/") && !strings.HasPrefix(t, "./") {
			continue
		}
		p := expandPath(t)
		if st, err := os.Stat(p); err == nil && !st.IsDir() {
			return p
		}
	}
	return ""
}

// thingValueAnswer answers what a named thing shows: the calculator's display
// value, the terminal's last lines, a file's contents. "" when the thing is
// not one whose value the engine can read.
func (r *Runner) thingValueAnswer(ctx context.Context, about string) string {
	g := r.s.graph
	switch {
	case about == "file" || about == "file.text" || g.IsA(about, "file"):
		return r.fileContentsAnswer(ctx, &Question{Kind: "file"})
	case about == "app.calculator" || about == "desktop.calculator" || about == "calc.display" || g.IsA(about, "desktop.calculator"):
		obs := r.observe(ctx, true)
		if obs == nil {
			return ""
		}
		on := false
		minimized := false
		for _, w := range x11WindowsOf(obs) {
			if w.app() && r.windowNamesProgram(w, "desktop.calculator") {
				if w.Minimized {
					minimized = true
					continue
				}
				on = true
				break
			}
		}
		if !on {
			if minimized {
				return "The calculator is minimized — its window is not on screen."
			}
			return "No calculator window is on screen."
		}
		r.ensureCalcDisplay(ctx, obs)
		disp := r.calcDisplay(obs)
		if disp.Empty() {
			return "The calculator is on screen, but its display could not be found."
		}
		val := strings.TrimSpace(readDisplay(obs, disp))
		if val == "" || !isNumericReading(val) {
			// A reading that is not a number is the display's neighbors (a
			// menu open over it, the keys' edges): one more look before
			// saying it cannot be read.
			if o := r.observe(ctx, true); o != nil {
				r.ensureCalcDisplay(ctx, o)
				if d2 := r.calcDisplay(o); !d2.Empty() {
					if v2 := strings.TrimSpace(readDisplay(o, d2)); v2 != "" && isNumericReading(v2) {
						val = v2
					}
				}
			}
		}
		if val == "" {
			return "The calculator's display could not be read."
		}
		if !isNumericReading(val) {
			r.event("judge", "calc.display", "", fmt.Sprintf("the display reads %q, not a number (a menu over it?)", val))
			return fmt.Sprintf("The calculator's display could not be read as a number (it shows %q — a menu may be open over it).", val)
		}
		r.event("met", "calc.display", "", "the calculator's display reads "+val)
		return fmt.Sprintf("The calculator shows %s.", val)
	case about == "desktop.terminal" || about == "terminal.output" || about == "terminal.prompt" || g.IsA(about, "desktop.terminal"):
		lines := r.terminalTailLines(ctx, 8)
		if len(lines) == 0 {
			return "No terminal window is on screen."
		}
		return "The terminal shows: " + strings.Join(lines, " | ")
	}
	return ""
}

// colorAnswer answers what colour the desktop background is: the colour it was
// last observed to have, or the one it was given, named by the closest colour
// the concept space knows.
func (r *Runner) colorAnswer(ctx context.Context, q *Question) string {
	about := ""
	if q != nil {
		about = q.About
	}
	low := strings.ToLower(q.Text)
	if about != "" && about != "display" && about != "desktop" && about != "desktop.wallpaper" && about != "background" &&
		!strings.Contains(low, "background") && !strings.Contains(low, "desktop") && !strings.Contains(low, "wallpaper") {
		return ""
	}
	// Look at the screen as it is now: what the background's colour is.
	if r.deps.Capture != nil {
		r.observe(ctx, true)
	}
	hex := ""
	if f, ok := r.s.Memory().GetFact("background.color"); ok {
		if s, ok := f.Value.(string); ok && strings.HasPrefix(s, "#") {
			hex = s
		}
	}
	if hex == "" {
		if c, ok := r.s.DesktopColor(); ok {
			hex = rgbHex(c)
		}
	}
	if hex == "" {
		return ""
	}
	if name := r.colorNameForHex(hex); name != "" {
		return fmt.Sprintf("The desktop background is %s (%s).", name, hex)
	}
	return fmt.Sprintf("The desktop background is %s.", hex)
}

// colorNameForHex names a colour by the closest colour concept (or its family
// when no concept is close): "#ffc0cb" is pink.
func (r *Runner) colorNameForHex(hex string) string {
	c, ok := parseHexColor(hex)
	if !ok {
		return ""
	}
	best, bestD := "", 1<<30
	for _, con := range r.s.graph.Concepts() {
		if con.Attributes == nil {
			continue
		}
		rgbStr, _ := con.Attributes["rgb"].(string)
		if rgbStr == "" {
			continue
		}
		cc, ok := parseHexColor(rgbStr)
		if !ok {
			continue
		}
		if d := dist(c, cc); d < bestD {
			best, bestD = con.Name, d
		}
	}
	if best != "" && bestD <= 80 {
		return best
	}
	return nearestColorFamily(c)
}

// Read runs a command to completion and returns its output (how a fact about
// the computer is read: `uname -r`, `hostname`, `free -h`).
func (HostActuator) Read(ctx context.Context, command string) (string, error) {
	sessionEnvOnce.Do(func() {
		if addr := sessionBusAddress(); addr != "" {
			_ = os.Setenv("DBUS_SESSION_BUS_ADDRESS", addr)
		}
	})
	cmd := exec.CommandContext(ctx, "sh", "-c", command)
	cmd.Env = append(os.Environ(), "DISPLAY="+*config.Display)
	out, err := cmd.CombinedOutput()
	if err != nil {
		return "", fmt.Errorf("%s: %v: %s", command, err, strings.TrimSpace(string(out)))
	}
	return string(out), nil
}

// ---- questions about goals and memory ------------------------------------------

var (
	reAskMemory     = regexp.MustCompile(`(?i)\b(?:do|did)\s+you\s+(?:remember|recall|know|keep)\b|\bwhat\s+(?:do|did)\s+you\s+(?:remember|recall|know)\b|\bwhat\s+did\s+i\s+(?:ask|tell)\s+you\b|\bwhat\s+(?:is|was)\s+in\s+(?:your\s+|the\s+)?memory\b|\bwhat\s+was\s+i\s+doing\b|\bwhat\s+am\s+i\s+doing\b|\bwhat\s+did\s+i\s+just\s+do\b|\bwhat\s+was\s+(?:my|the)\s+last\s+(?:task|request|command|goal|action|question)\b|\bwhere\s+was\s+i\b|\bwhat\s+(?:have|did)\s+you\s+(?:remembered|stored|kept)\b`)
	reAskGoals      = regexp.MustCompile(`(?i)\b(?:my|our|the|any|all)\s+(?:long[- ]term\s+|short[- ]term\s+|current\s+|active\s+|pending\s+)?goals?\b|\bwhat\s+(?:are|were)\s+(?:my|our|your)\s+(?:goals?|objectives?|plans?|tasks?)\b|\bwhat(?:'s|\s+is)\s+next\b|\bwhat\s+(?:should|do)\s+i\s+do\s+next\b|\bwhat\s+(?:am|was)\s+i\s+(?:working\s+(?:on|toward)|trying\s+to\s+do)\b|\b(?:show|list|tell)\s+me\s+(?:my|our|the)?\s*(?:goals?|objectives?|plans?)\b|\b(?:am|are)\s+(?:i|we)\s+making\s+progress\b|\bhow(?:'s|\s+is)\s+(?:my|the)\s+progress\b`)
	reQuestionAbout = regexp.MustCompile(`(?i)\babout\s+(.+?)[?.!]*$`)
	reRememberAbout = regexp.MustCompile(`(?i)\b(?:remember|remembered|recall)\s+(?:that\s+|about\s+)?(.+?)[?.!]*$`)
	reAskChanges    = regexp.MustCompile(`(?i)\bwhat\s+(?:has\s+|have\s+|did\s+)?change(?:d|s)?\b|\bwhat(?:'s|\s+is)\s+new\b|\b(?:recent\s+)?changes\b|\bhistory\s+of\b|\bwhat\s+happened\s+to\b|\bprevious\s+(?:version|value|state)\b`)
)

// memoryQuestion reads a question about the goals or the memory of the user:
// what they are working toward, what they asked to remember, what they were
// doing. It asks only when the message is shaped like a question.
func memoryQuestion(t string) *Question {
	if !looksAsked(t) {
		return nil
	}
	if reAskMemory.MatchString(t) {
		q := &Question{Kind: "memory"}
		if m := reQuestionAbout.FindStringSubmatch(t); m != nil {
			q.Query = strings.TrimSpace(m[1])
		} else if m := reRememberAbout.FindStringSubmatch(t); m != nil {
			q.Query = strings.TrimSpace(m[1])
		}
		return q
	}
	if reAskGoals.MatchString(t) {
		q := &Question{Kind: "goal"}
		if strings.Contains(t, "next") || strings.Contains(t, "progress") {
			q.Query = "next"
		}
		return q
	}
	if reAskChanges.MatchString(t) {
		q := &Question{Kind: "changes"}
		if m := reQuestionAbout.FindStringSubmatch(t); m != nil {
			q.Query = strings.TrimSpace(m[1])
		} else if m := reRememberAbout.FindStringSubmatch(t); m != nil {
			q.Query = strings.TrimSpace(m[1])
		}
		return q
	}
	return nil
}

// changesAnswer answers "what changed?" / "what changed about the background?"
// from the revision history: the latest revisions of the concepts and working
// memory, newest first, each with what changed and why.
func (r *Runner) changesAnswer(q *Question) string {
	query := strings.TrimSpace(q.Query)
	// "what changed about the background?" names the thing without the article.
	for _, prefix := range []string{"the ", "a ", "an ", "my ", "our "} {
		if strings.HasPrefix(strings.ToLower(query), prefix) {
			query = strings.TrimSpace(query[len(prefix):])
			break
		}
	}
	var revs []Revision
	if query != "" {
		revs = r.s.SearchRevisions(RevisionQuery{Contains: query, Desc: true, Limit: 5})
		if len(revs) == 0 {
			if c, ok := r.s.graph.Get(query); ok {
				revs = r.s.ConceptHistory(c.ID)
			}
		}
	} else {
		revs = r.s.RecentRevisions(time.Time{}, 5)
	}
	if len(revs) == 0 {
		if query != "" {
			return fmt.Sprintf("I have no recorded changes about %s.", query)
		}
		return "Nothing has changed yet."
	}
	sort.SliceStable(revs, func(i, j int) bool { return revs[i].Seq > revs[j].Seq })
	lines := make([]string, 0, 5)
	for _, rev := range revs {
		if len(lines) >= 5 {
			break
		}
		lines = append(lines, DescribeRevision(rev))
	}
	return "Recent changes: " + strings.Join(lines, "; ") + "."
}

func looksAsked(t string) bool {
	return strings.HasSuffix(strings.TrimSpace(t), "?") || questionStart.MatchString(t) || ambiguousOpener.MatchString(t)
}

// goalAnswer answers "what are my goals?" / "what's next?" from the goal
// tree: long-term goals with their progress, then what is still in play.
func (r *Runner) goalAnswer(q *Question) string {
	m := r.s.Memory()
	if q != nil && strings.Contains(strings.ToLower(q.Query), "next") {
		if g := m.ResumableGoal(r.s.graph); g != nil {
			return "Next: " + g.Title + "."
		}
	}
	return goalSummaryText(m)
}

// memoryAnswer answers what the engine remembers: the last task it did or
// what the user asked to keep (and what it recalls about a named thing).
func (r *Runner) memoryAnswer(q *Question) string {
	m := r.s.Memory()
	low := strings.ToLower(q.Text)
	if low == "" {
		low = strings.ToLower(q.Query)
	}
	for _, w := range []string{"doing", "just do", "last task", "last request", "last action", "last command", "last goal", "last question", "where was i"} {
		if !strings.Contains(low, w) {
			continue
		}
		el, ok := m.RecentElement("last.task")
		if !ok {
			return "No task is remembered yet."
		}
		summary := ""
		if v, ok := el.Value.(map[string]any); ok {
			if s, ok := v["summary"].(string); ok {
				summary = s
			}
		}
		if summary != "" {
			return fmt.Sprintf("The last task was %q — %s.", el.Text, summary)
		}
		return "The last task was " + el.Text + "."
	}
	if about := strings.TrimSpace(q.Query); about != "" {
		if el, ok := m.RecentElement("last.answer"); ok && strings.Contains(strings.ToLower(el.Text), strings.ToLower(about)) {
			return el.Text
		}
		els := m.RecallElements(about, 5)
		if len(els) == 0 {
			return fmt.Sprintf("I do not remember anything about %s.", about)
		}
		return "I remember: " + summarizeElements(els) + "."
	}
	var els []SemanticElement
	for _, kind := range []string{ElemInstruction, ElemPreference, ElemConstraint, ElemGoal} {
		els = append(els, m.ElementsOfKind(kind)...)
	}
	sort.SliceStable(els, func(i, j int) bool {
		if els[i].Importance != els[j].Importance {
			return els[i].Importance > els[j].Importance
		}
		return els[i].LastSeen.After(els[j].LastSeen)
	})
	if len(els) == 0 {
		if gs := m.ShortTermGoals(); len(gs) > 0 {
			return goalSummaryText(m)
		}
		return "I do not remember anything yet."
	}
	return "I remember: " + summarizeElements(els) + "."
}

// summarizeElements renders remembered elements as a short list (at most five,
// deduplicated by text).
func summarizeElements(els []SemanticElement) string {
	var items []string
	seen := map[string]bool{}
	for _, el := range els {
		if len(items) >= 5 {
			break
		}
		t := strings.TrimSpace(el.Text)
		if t == "" || seen[strings.ToLower(t)] {
			continue
		}
		seen[strings.ToLower(t)] = true
		items = append(items, t)
	}
	return strings.Join(items, "; ")
}

// showQuestion recognises a request to show where something is on the screen
// ("show me where you see freeBSD text on the screen", "point out the
// terminal on the screen"): the question's Query is the thing to find (a
// word read off the screen, or a concept found elsewhere in the request).
func showQuestion(low string, conceptID string) *Question {
	m := reShowPrefix.FindStringSubmatch(low)
	if m == nil {
		return nil
	}
	if !reShowWhere.MatchString(low) && !reShowScreen.MatchString(low) {
		return nil
	}
	rest := strings.ToLower(strings.TrimSpace(m[1]))
	var words, kindWords []string
	for _, w := range strings.Fields(rest) {
		w = strings.Trim(w, "?,.;:!\"'")
		if w == "" || showStop[w] {
			continue
		}
		if showKindWords[w] {
			kindWords = append(kindWords, w)
			continue
		}
		words = append(words, w)
	}
	q := &Question{Kind: "show", About: conceptID, Query: strings.Join(words, " "), Text: low}
	if len(kindWords) > 0 {
		q.About = ""
	}
	if q.Query == "" {
		return nil
	}
	return q
}

// showAnswer shows where a thing is on the screen: a box is drawn around it
// and where it is is reported; when it cannot be seen, a message on the
// screen says so.
func (r *Runner) showAnswer(ctx context.Context, res *Resolution, q *Question) string {
	obs := r.observe(ctx, true)
	if obs == nil {
		return ""
	}
	about := q.About
	switch about {
	case "desktop.display-area", "desktop", "display", "screen":
		about = ""
	}
	var rect Rect
	var what string
	// A described look ("show me where you see the yellow circle"): the look
	// staircase finds the thing that looks as described, in the context the
	// request named (the page, the window, else the screen).
	if hints := r.s.VisualHints(); hints != nil && len(hints.Colors) > 0 {
		if b, w := r.lookOnScreen(ctx, obs, hints); !b.Empty() {
			rect, what = b, w
		}
	}
	// A word asked about ("freeBSD text"): the text is looked for on screen.
	if rect.Empty() && q.Query != "" {
		if b, w := r.findTextOnScreen(ctx, obs, q.Query); !b.Empty() {
			rect, what = b, w
		}
	}
	// A thing asked about by name ("the terminal"): the concept is looked for.
	if rect.Empty() && about != "" {
		for _, inst := range r.s.NewEvaluator(obs).Evaluate(ctx, about, 8) {
			if !inst.Identified {
				continue
			}
			if rect.Empty() || inst.Posterior > 0.5 {
				rect, what = inst.Rect, inst.ConceptName
			}
			break
		}
	}
	if rect.Empty() {
		miss := strings.TrimSpace(q.Query)
		if miss == "" {
			miss = q.Text
		}
		return fmt.Sprintf("I cannot see %s on the screen, so I cannot show you where it is.", miss)
	}
	screen := obsRectSize(r)
	var parts []string
	for _, side := range []string{"left", "right", "top", "bottom"} {
		if inScreenRegion(rect, side, screen) {
			parts = append(parts, map[string]string{"left": "left half", "right": "right half", "top": "upper half", "bottom": "lower half"}[side])
		}
	}
	boxed := ""
	if err := ShowBox(ctx, rect, showBoxSeconds); err == nil {
		boxed = " (a box marks it on the screen)"
	}
	where := strings.Join(parts, ", ")
	if where != "" {
		where = ", " + where
	}
	name := what
	if name == "" {
		name = "thing"
	}
	return fmt.Sprintf("I see it here: %s — the %s at (%d,%d)–(%d,%d)%s%s.", strings.TrimSpace(q.Query), name, rect.X0, rect.Y0, rect.X1, rect.Y1, where, boxed)
}

// showBoxSeconds is how long the highlight box stays on the screen.
const showBoxSeconds = 6

// lookOnScreen runs the described-look prober over the context the request
// named (the page a browser shows, the window named or the whole screen) and
// returns the region that fits the description best.
func (r *Runner) lookOnScreen(ctx context.Context, obs *Observation, hints *VisualHints) (Rect, string) {
	if obs == nil || hints == nil || len(hints.Colors) == 0 {
		return Rect{}, ""
	}
	px := &Pixels{obs: obs, prober: "pixel.look"}
	area := lookArea(ctx, obs, Scope{Space: r.s})
	boxes := findLooks(ctx, px, area, hints)
	if len(boxes) == 0 {
		return Rect{}, ""
	}
	return boxes[0].Rect, describeLook(hints)
}

// findTextOnScreen looks for a word on the screen among the labels read off
// it: the page shown in the browser first, then the rest of the screen, top
// to bottom. A word matches when the reading has it (allowing for the letter
// reader's misreads). It returns the box of the word's label and what was
// read there.
func (r *Runner) findTextOnScreen(ctx context.Context, obs *Observation, query string) (Rect, string) {
	q := strings.ToLower(strings.TrimSpace(query))
	if q == "" {
		return Rect{}, ""
	}
	vocab := r.s.words()
	px := &Pixels{obs: obs, prober: "qa"}
	// The page shown in the browser, when one is: its content is what the
	// person looks at.
	page := Rect{}
	for _, e := range obs.Evidence("web.page") {
		if e.Rect.Empty() {
			continue
		}
		if page.Empty() {
			page = e.Rect
		} else {
			page = unionRect(page, e.Rect)
		}
	}
	// The page's own elements were read where they are (a navigation item on
	// a coloured bar, a button): a word among them is shown without reading
	// the screen again — the page pass reads rows the labels here cannot see.
	if !page.Empty() {
		if err := r.s.ensureEvidence(ctx, obs, "web.page.link", 0); err != nil && ctx.Err() != nil {
			return Rect{}, ""
		}
		for _, cid := range []string{"web.page.link", "web.page.button", "web.page.text-block"} {
			for _, e := range obs.Evidence(cid) {
				if e.Rect.Empty() || !page.ContainsRect(e.Rect.Pad(-1)) {
					continue
				}
				for _, w := range splitWords(e.DetailString("text") + " " + e.DetailString("word")) {
					if textWordMatches(w, q) {
						return e.Rect.Pad(4).Clamp(obs.W, obs.H), fmt.Sprintf("%q", e.DetailString("text"))
					}
				}
			}
		}
	}
	labels := append([]*Evidence(nil), obs.Evidence("desktop.label")...)
	inPage := func(l *Evidence) bool {
		if page.Empty() {
			return false
		}
		cx, cy := l.Rect.Center()
		return page.ContainsPoint(cx, cy)
	}
	sort.SliceStable(labels, func(i, j int) bool {
		a, b := inPage(labels[i]), inPage(labels[j])
		if a != b {
			return a
		}
		return labels[i].Rect.Y0 < labels[j].Rect.Y0
	})
	readBudget := 10
	read := 0
	started := time.Now()
	for _, l := range labels {
		if ctx.Err() != nil {
			break
		}
		// A label is expensive to read: the first rows are looked at, a
		// band across the whole screen (a page row merged into one label) is
		// not read (it is no single word), and the look stops after a few
		// seconds rather than read the whole screen.
		if l.Rect.W() < 14 || l.Rect.H() < 7 || l.Rect.H() > 60 || l.Rect.W() > 700 {
			continue
		}
		if time.Since(started) > 8*time.Second {
			break
		}
		if l.DetailFloat("glyphs") >= 0 && l.DetailFloat("glyphs") < 3 {
			continue
		}
		if !inPage(l) && !page.Empty() && read >= readBudget/2 {
			break // the page was looked at first; the rest of the screen only when nothing was read there
		}
		if read >= readBudget {
			break
		}
		read++
		for _, sp := range readInkSpans(obs, px, l.Rect, vocab) {
			for _, w := range splitWords(sp.Text) {
				if textWordMatches(w, q) {
					box := sp.Rect.Pad(4).Clamp(obs.W, obs.H)
					return box, fmt.Sprintf("%q", sp.Text)
				}
			}
		}
	}
	return Rect{}, ""
}

// splitWords splits a reading into its words (letters and digits only).
func splitWords(s string) []string {
	return strings.FieldsFunc(strings.ToLower(s), func(r rune) bool {
		return !(r >= 'a' && r <= 'z' || r >= '0' && r <= '9')
	})
}

// textWordMatches reports whether a word read off the screen is the one asked
// for, allowing for the letter reader's misreads ("FreeB5D", "frecbsd").
func textWordMatches(w, q string) bool {
	if w == "" || q == "" {
		return false
	}
	if w == q {
		return true
	}
	if len(q) >= 4 && (strings.HasPrefix(w, q) || strings.HasPrefix(q, w)) {
		return true
	}
	if len(w) < 3 || len(q) < 4 {
		return false
	}
	if abs64(len(w)-len(q)) > 2 {
		return false
	}
	maxD := 1
	if len(q) >= 7 {
		maxD = 2
	}
	return editDistance(w, q) <= maxD
}
