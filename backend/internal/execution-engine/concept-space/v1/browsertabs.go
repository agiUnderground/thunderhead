package conceptspace

import (
	"fmt"
	"strings"
)

// ---- Requests about the browser's tabs ----------------------------------------
//
// "switch to the tab with wikipedia", "close the tab with kernel", "close the
// last tab", "close other tabs", "reopen the closed tab": the words name one
// tab of the strip (by its title, by its place) or every tab but one, and the
// browser's own tab strip is what is acted on — never a link of the page
// (a request that says "tab" means the strip) and never the browser window.
// The tab picked is read in the engine from the strip's labels (browsertab.go).

// tabPosition is where a request places the tab it means: "last", "first",
// "next", "previous", "active", or "nth:N" (1-based from the left).
type tabPosition string

// tabSelector reads which tab a request names: the words that are its title
// ("wikipedia" in "switch to the tab with wikipedia") and its place on the
// strip when the request says so ("the last tab", "the second tab", "the next
// tab", "the active tab"). The request's own words (its action, "tab", the
// joiners) are not part of the title.
func tabSelector(text string) (sel string, pos string) {
	words := strings.Fields(strings.ToLower(text))
	stop := map[string]bool{
		"the": true, "a": true, "an": true, "this": true, "that": true, "these": true, "those": true, "my": true,
		"tab": true, "tabs": true, "browser": true, "chromium": true, "chrome": true, "firefox": true, "web": true,
		"with": true, "named": true, "called": true, "titled": true, "showing": true, "shows": true, "displaying": true, "for": true, "of": true, "in": true, "on": true, "to": true, "at": true, "and": true, "then": true, "please": true,
		"open": true, "opened": true, "go": true, "switch": true, "change": true, "select": true, "choose": true, "click": true, "press": true, "tap": true, "hit": true, "focus": true, "activate": true, "bring": true, "show": true, "make": true,
		"close": true, "closed": true, "closing": true, "kill": true, "shut": true, "reopen": true, "restore": true, "back": true,
		"all": true, "every": true, "each": true, "other": true, "others": true, "another": true, "except": true, "excepting": true, "but": true, "apart": true, "aside": true, "from": true, "than": true, "keep": true, "keeping": true, "leaving": true, "leave": true, "one": true, "ones": true,
		"right": true, "left": true, "window": true, "windows": true, "page": true, "site": true, "website": true,
	}
	posWords := map[string]string{
		"last": "last", "rightmost": "last", "end": "last", "final": "last",
		"first": "first", "leftmost": "first", "beginning": "first",
		"second": "nth:2", "third": "nth:3", "fourth": "nth:4", "fifth": "nth:5", "sixth": "nth:6", "seventh": "nth:7", "eighth": "nth:8", "ninth": "nth:9", "tenth": "nth:10",
		"next": "next", "following": "next", "after": "next",
		"previous": "previous", "preceding": "previous", "before": "previous", "prior": "previous",
		"active": "active", "current": "active", "shown": "active", "visible": "active", "selected": "active", "focused": "active", "front": "active",
	}
	var selWords []string
	for _, w := range words {
		w = strings.Trim(w, ",;:!?\"'()[]")
		if w == "" || stop[w] {
			continue
		}
		if p, ok := posWords[w]; ok && sel == "" {
			// "the last tab": a place; "the wikipedia tab" has no such word.
			// A number word right before "tab(s)" is a place only for a
			// single tab ("the second tab"); "three tabs" is a count and is
			// left to the count logic.
			if !strings.HasPrefix(p, "nth:") || !tabCountWord(w, words) {
				pos = p
			}
			continue
		}
		if isActionWord(w) {
			continue
		}
		if _, isNum := numberWords[w]; isNum {
			continue // a count ("three tabs"), not a title
		}
		selWords = append(selWords, w)
	}
	sel = strings.Join(selWords, " ")
	return sel, pos
}

// tabCountWord reports whether an ordinal/number word in the request counts
// tabs ("close three tabs", "the three tabs") rather than placing one ("the
// second tab"): the word "tab"/"tabs" follows it directly.
func tabCountWord(w string, words []string) bool {
	for i, x := range words {
		if x == w && i+1 < len(words) && (words[i+1] == "tabs" || words[i+1] == "tab") {
			return words[i+1] == "tabs"
		}
	}
	return false
}

func isActionWord(w string) bool {
	return actionWords_[w] || actionWords_[w+"e"]
}

// browserTabRequest routes a request about the browser's tabs to the tab
// strip of the browser open now: the tab named (by title or place) is kept
// as the target's selector, closing the other tabs, reopening the closed tab
// and switching to a tab become the browser's own ways, and a question about
// tabs ("which tab is active?", "what tabs are open?") is answered from the
// strip. nil when the request is not about the browser's tabs.
// tabDomainRequest reports whether a request that names a website address is
// about a tab of the browser's strip ("switch to the tab with python.org",
// "close the tab with example.com", "right click on the tab with example.com")
// rather than a page to open: the address names the tab, it is not navigated
// to. "open a new tab and go to example.com" is still a navigation.
func tabDomainRequest(text string) bool {
	low := strings.ToLower(text)
	hasTab := false
	for _, w := range strings.Fields(low) {
		w = strings.Trim(w, ",;:!?\"'()[]")
		if w == "tab" || w == "tabs" {
			hasTab = true
			break
		}
	}
	if !hasTab {
		return false
	}
	for _, nav := range []string{"new tab", "another tab", "fresh tab", "go to", "navigate", "visit ", "browse ", "load "} {
		if strings.Contains(low, nav) {
			return false
		}
	}
	return true
}

func browserTabRequest(g *Graph, res *Resolution, text string, rc ResolveContext) *Resolution {
	if res == nil || res.Question != nil || !browserContextOnScreen(g, rc) {
		return nil
	}
	words := strings.Fields(strings.ToLower(text))
	has := func(want ...string) bool {
		for _, t := range words {
			t = strings.Trim(t, ",;:!?\"'()[]")
			for _, w := range want {
				if t == w {
					return true
				}
			}
		}
		return false
	}
	if !has("tab", "tabs") {
		return nil
	}
	tab, ok := g.Get("browser.tab")
	if !ok {
		return nil
	}
	onTabs := res.ConceptID == tab.ID || g.IsA(res.ConceptID, tab.ID) || res.ConceptID == "browser.state" ||
		(res.ActOn == tab.ID || res.ActOn == "browser.state")
	sel, pos := tabSelector(text)
	others := has("other", "others") || (has("all", "every", "each") && has("except", "but", "apart", "aside", "than", "excepting"))
	setTab := func(actID, reason string) {
		if a, ok := g.Get(actID); ok {
			res.ActionID, res.ActionName = a.ID, a.Name
		}
		res.ConceptID, res.ConceptName = tab.ID, tab.Name
		res.ActOn = tab.ID
		res.Reason = reason
		if res.Params == nil {
			res.Params = map[string]any{}
		}
		delete(res.Params, "select")
		delete(res.Params, "tabPos")
		if sel != "" {
			res.Params["select"] = sel
		}
		if pos != "" {
			res.Params["tabPos"] = pos
		}
		if others {
			// The tab kept is the one shown; no tab is named.
			delete(res.Params, "tabPos")
			delete(res.Params, "select")
			res.Params["others"] = true
		}
	}
	// "show the python.org tab", "switch to the kernel.org tab": a site
	// named with "tab" is the tab showing that site, not a page to open.
	if res.ConceptID == "web.site" && !has("new", "another", "fresh") &&
		has("switch", "show", "select", "choose", "activate", "focus", "bring", "jump", "go") && !has("open", "goto") {
		if domain, _ := res.Params["domain"].(string); domain != "" {
			sel = domain
			setTab("act.click", fmt.Sprintf("the tab showing %s on the browser's strip (a click on its label shows it)", domain))
			return res
		}
	}
	count := 0
	if n, ok := res.Params["count"].(int); ok {
		count = n
	}
	switch res.ActionID {
	case "act.close", "act.close-tab":
		if !onTabs {
			return nil
		}
		if others {
			// "close all tabs except the active one", "close other tabs":
			// every tab but the one shown is closed; the one shown stays.
			setTab("act.close-tab", "the tabs of the browser's strip except the active one")
			delete(res.Params, "count")
			delete(res.Params, "previous")
			return res
		}
		if count > 1 {
			return nil // "close the previous three tabs": the strip's count logic
		}
		if sel != "" || pos != "" {
			what := sel
			if what == "" {
				what = pos
			}
			setTab("act.close-tab", fmt.Sprintf("the %s tab of the browser's strip", what))
			return res
		}
		// "close the active tab", "close this tab": the tab shown now.
		if has("active", "current", "this", "shown") && pos == "" {
			setTab("act.close-tab", "the active tab of the browser's strip")
			res.Params["tabPos"] = "active"
			return res
		}
	case "act.close-other-tabs", "act.close-others", "act.close-all":
		if onTabs || res.ConceptID == "display" || res.ConceptID == "desktop" || has("tab", "tabs") {
			setTab("act.close-tab", "the tabs of the browser's strip except the active one")
			res.Params["others"] = true
			delete(res.Params, "count")
			return res
		}
	case "act.reopen-closed-tab", "act.reopen", "act.restore":
		setTab("act.reopen-closed-tab", "the tab closed last in the browser (Ctrl+Shift+T)")
		delete(res.Params, "select")
		delete(res.Params, "tabPos")
		return res
	case "act.right-click", "act.double-click":
		// "right click on the tab with wikipedia": the tab is picked by its
		// name on the strip; the click itself (and the menu it opens) is the
		// generic path's.
		if onTabs && (sel != "" || pos != "") {
			if res.Params == nil {
				res.Params = map[string]any{}
			}
			res.Params["select"] = sel
			if pos != "" {
				res.Params["tabPos"] = pos
			}
		}
		return nil
	case "act.enable", "act.select", "act.click", "act.switch-window", "act.open", "act.show", "act.focus":
		if !onTabs && !has("switch", "go", "show", "activate", "select", "choose", "focus", "bring", "click", "jump") {
			return nil
		}
		if !has("switch", "go", "show", "activate", "select", "choose", "focus", "bring", "click", "jump", "make", "tab", "tabs") {
			return nil
		}
		// "open a new tab" is the browser's new-tab way (browserTabAction).
		if has("new", "another", "fresh") {
			return nil
		}
		if res.ActionID == "act.open" && sel == "" && pos == "" {
			return nil // "open the tab" alone: nothing picks one
		}
		what := sel
		if what == "" {
			what = pos
		}
		setTab("act.click", fmt.Sprintf("the %s tab of the browser's strip (a click on its label shows it)", what))
		return res
	}
	return nil
}

// tabQuestion marks a question about the browser's tabs ("which tab is
// active?", "what tabs are open?", "how many tabs?"): the strip is read for
// the answer.
func tabQuestion(q *Question, text string) *Question {
	if q == nil {
		return nil
	}
	t := strings.ToLower(text)
	if !strings.Contains(t, "tab") {
		return nil
	}
	if q.Kind != "what" && q.Kind != "count" && q.Kind != "exists" && q.Kind != "where" {
		return nil
	}
	q.Kind = "tabs"
	q.Active = strings.Contains(t, "active") || strings.Contains(t, "current") || strings.Contains(t, "shown") || strings.Contains(t, "which tab")
	q.Count = q.Kind == "count" || strings.Contains(t, "how many")
	return q
}
