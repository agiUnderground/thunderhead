package conceptspace

import (
	"context"
	"fmt"
	"net/url"
	"regexp"
	"strings"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// ---- The official website of a program --------------------------------------
//
// "search what is vlc, go to its official website and download it" is a
// chain: a web search, then the site of the program the search was about,
// then its download. Each step names the program only through the step
// before ("its official website", "download it"), so the subject of a web
// search is the thing it was about ("vlc"), and a site request that names a
// program is the program's official website — the site Wikipedia names for
// it — never the program itself ("open the official website of vlc" must not
// install VLC).

var (
	reSiteGoVerb   = regexp.MustCompile(`(?i)^(?:please\s+)?(?:go\s+to|open|visit|show(?:\s+me)?|navigate\s+to|take\s+me\s+to|bring\s+up|check\s+out|look\s+at)\s+`)
	reSiteWord     = regexp.MustCompile(`(?i)\b(?:official\s+)?(?:web\s*site|website|home\s*page|homepage|site|web\s*page|page)\b`)
	rePossessiveIt = regexp.MustCompile(`(?i)\b(?:its|their)\s+((?:official\s+)?(?:website|web\s*site|site|home\s*page|homepage|page|download\s+page)\b)`)
)

// officialWebsiteRequest resolves "go to VLC's official website", "open the
// official website of vlc", "visit the gimp website": the site of a program
// the space knows. The program is a parameter (officialOf) of the site
// request; nil when the request is not about a known program's site.
func officialWebsiteRequest(g *Graph, text string) *Resolution {
	text = strings.TrimSpace(text)
	m := reSiteGoVerb.FindStringSubmatch(text)
	if m == nil {
		return nil
	}
	rest := strings.TrimSpace(text[len(m[0]):])
	loc := reSiteWord.FindStringIndex(rest)
	if loc == nil {
		return nil
	}
	before := strings.TrimSpace(rest[:loc[0]])
	after := strings.TrimSpace(rest[loc[1]:])
	// What names the program: the possessive before the site word ("vlc's",
	// "the vlc"), or "of vlc" / "for vlc" after it.
	var named []string
	b := before
	b = strings.TrimSuffix(b, "official")
	b = strings.TrimSpace(strings.Trim(b, " ,;:-'"))
	if b != "" {
		named = append(named, strings.TrimSuffix(b, "'s"))
		named = append(named, strings.TrimSuffix(b, "’s"))
	}
	a := after
	a = strings.TrimPrefix(a, "official")
	a = strings.TrimSpace(strings.TrimPrefix(strings.TrimPrefix(a, "of "), "for "))
	if a != "" {
		named = append(named, a)
	}
	vocab := vocabulary(g)
	for _, n := range named {
		n = strings.Trim(strings.TrimSpace(n), " ,;:")
		if n == "" || strings.ContainsAny(n, "./") {
			continue // an address ("videolan.org website") is the usual site request
		}
		tokens := Tokenize(n)
		if len(tokens) == 0 {
			continue
		}
		officialOf, name := "", ""
		progs := programsInText(g, tokens, vocab)
		if len(progs) == 1 && progs[0].at == 0 && progs[0].end == len(tokens) && !notAProgramWord(tokens, progs[0]) {
			// The whole name is a program the space knows ("vlc's",
			// "the gimp").
			c, _ := g.Get(progs[0].id)
			if c == nil {
				continue
			}
			officialOf, name = progs[0].id, c.Name
			if name == "" {
				name = n
			}
		} else if strings.Contains(strings.ToLower(rest), "official") && len(tokens) >= 1 && len(tokens) <= 6 {
			// "the official website of the linux kernel": a topic that is
			// not a program — the name is looked up on Wikipedia as written.
			officialOf, name = "web.site", strings.TrimSpace(n)
		} else {
			continue // the whole name must be the program's
		}
		return withSemantics(g, text, &Resolution{
			ConceptID: "web.site", ConceptName: "the official website of " + name, ActionID: "act.open", ActionName: "open",
			ActOn: "web.site", Confidence: 0.9, Tokens: Tokenize(text),
			Params: map[string]any{"officialOf": officialOf, "name": name},
			Reason: fmt.Sprintf("the official website of %s (the site Wikipedia names for it)", name),
		})
	}
	return nil
}

// searchTopic is what a web search is about: the question words are dropped
// ("what is vlc" → "vlc") and the words that name a program the space knows
// are that program's name ("vlc" → "VLC"). "" when nothing is left.
func searchTopic(g *Graph, query string) string {
	q := strings.ToLower(strings.TrimSpace(query))
	for _, pre := range []string{"what is ", "what are ", "what's ", "who is ", "who was ", "tell me about ", "where can i find ", "where can i download ", "how to download ", "how do i download ", "how to install ", "how do i install ", "download ", "install "} {
		if strings.HasPrefix(q, pre) {
			q = strings.TrimSpace(strings.TrimPrefix(q, pre))
		}
	}
	q = strings.Trim(q, " ?!.,")
	q = strings.TrimSpace(strings.TrimPrefix(q, "the "))
	if q == "" {
		return ""
	}
	if g != nil {
		vocab := vocabulary(g)
		tokens := Tokenize(q)
		if len(tokens) > 0 {
			if progs := programsInText(g, tokens, vocab); len(progs) > 0 && progs[0].at == 0 {
				if c, ok := g.Get(progs[0].id); ok && c.Name != "" {
					return c.Name
				}
			}
		}
	}
	return q
}

// resolutionSubject is what a resolution is about — the subject a bare
// pronoun or a possessive ("its") in the next clause stands for. A web
// search is about its topic ("what is vlc" → "VLC"), anything else about
// its concept.
func resolutionSubject(g *Graph, res *Resolution) string {
	if res == nil {
		return ""
	}
	if _, ok := res.Params["officialOf"]; ok {
		// The site of a program: "download it" after "go to VLC's official
		// website" is the program's download.
		if n, _ := res.Params["name"].(string); n != "" {
			return n
		}
	}
	if web, _ := res.Params["web"].(bool); web {
		q, _ := res.Params["query"].(string)
		if t := searchTopic(g, q); t != "" {
			return t
		}
	}
	return res.ConceptName
}

// possessiveRequest puts the subject in place of a possessive pronoun
// before a site word ("go to its official website" → "go to VLC's official
// website"): ok is false when the request has no such pronoun.
func possessiveRequest(request, subject string) (string, bool) {
	if subject == "" {
		return request, false
	}
	loc := rePossessiveIt.FindStringSubmatchIndex(request)
	if loc == nil {
		return request, false
	}
	return strings.TrimSpace(request[:loc[0]] + subject + "'s " + request[loc[2]:]), true
}

// bareOfficialSite reports whether a request asks for an official website
// without naming whose ("open the official website"): after a web search the
// search's subject is whose website is meant.
func bareOfficialSite(request string) bool {
	m := reSiteGoVerb.FindStringSubmatch(strings.TrimSpace(request))
	if m == nil {
		return false
	}
	rest := strings.ToLower(strings.TrimSpace(request[len(m[0]):]))
	rest = strings.TrimSpace(strings.TrimPrefix(rest, "the "))
	rest = strings.TrimSuffix(rest, ".")
	switch rest {
	case "official website", "official web site", "official site", "official homepage", "official home page":
		return true
	}
	return false
}

// withOfficialSiteOf puts the subject into a bare official-website request:
// "open the official website" → "open linux kernel's official website".
func withOfficialSiteOf(request, subject string) string {
	if subject == "" || !bareOfficialSite(request) {
		return request
	}
	m := reSiteGoVerb.FindStringSubmatch(strings.TrimSpace(request))
	if m == nil {
		return request
	}
	rest := strings.TrimSpace(request[len(m[0]):])
	i := strings.Index(strings.ToLower(rest), "the ")
	if i < 0 {
		return request
	}
	return strings.TrimSpace(request[:len(m[0])] + rest[:i] + subject + "'s " + rest[i+len("the "):])
}

// ---- Opening the official website -------------------------------------------

// officialWebsiteStep opens the official website of a program: the domain
// Wikipedia names for it is the official one; the search results a browser
// shows now are clicked when one of them is that site, else the site is
// opened by its address. It reports whether the request was such a step.
func (r *Runner) officialWebsiteStep(ctx context.Context, res *Resolution) (bool, error) {
	prog, _ := res.Params["officialOf"].(string)
	if prog == "" {
		return false, nil
	}
	name, _ := res.Params["name"].(string)
	if name == "" {
		name = res.ConceptName
	}
	official, err := wikipediaOfficialURL(ctx, name)
	if err != nil {
		return true, r.fail(ctx, fmt.Sprintf("the official website of %s could not be looked up (Wikipedia: %v)", name, err))
	}
	if official == "" {
		return true, r.fail(ctx, fmt.Sprintf("Wikipedia names no official website for %s: not opening an unverified site", name))
	}
	officialDomain := registrableDomain(domainOfURL(official))
	r.event("plan", prog, "wikipedia", fmt.Sprintf("the official website of %s on Wikipedia is %s (%s)", name, official, officialDomain))
	if officialDomain == "" {
		return true, r.fail(ctx, fmt.Sprintf("the official website %q of %s is not a usable address", official, name))
	}
	shown, site := r.browserShowsSite(ctx)
	_ = shown
	if site != "" && domainIsOfficial(site, officialDomain) {
		// Already there: the search results step may have landed on it.
		r.event("judge", prog, "wikipedia", fmt.Sprintf("the browser already shows %s, the official website of %s", site, name))
		return true, r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s's official website %s is shown in the browser (the site Wikipedia names for it)", name, officialDomain))
	}
	// The search results on screen are candidates: the one on the official
	// domain is clicked — the way a person goes from the results to the site.
	if obs := r.observe(ctx, true); obs != nil {
		if link := officialResultLink(obs, officialDomain); link != nil {
			cx, cy := link.Rect.Center()
			r.subtask(3, fmt.Sprintf("Opening the official website of %s (%s) from the search results", name, officialDomain), true, nil)
			r.event("act", "web.page.link", "", fmt.Sprintf("click the search result %q at (%d,%d): the official website of %s", link.DetailString("word"), cx, cy, name))
			if err := r.deps.Actuator.Click(ctx, cx, cy); err == nil {
				if r.waitSiteShown(ctx, officialDomain, 25e9) {
					return true, r.finish(executionengine.StatusCompleted, fmt.Sprintf("opened %s's official website %s (the search result on the domain Wikipedia names for it)", name, officialDomain))
				}
				r.event("explore", "web.page.link", "", "the search result did not open the official site: the site is opened by its address")
			}
		}
	}
	target := official
	if !strings.Contains(target, "://") {
		target = "https://" + target
	}
	r.subtask(3, fmt.Sprintf("Opening the official website of %s (%s)", name, officialDomain), true, nil)
	if err := r.runSubRequest(ctx, "go to "+target, "opening the official website of "+name); err != nil {
		return true, r.fail(ctx, fmt.Sprintf("%s's official website %s did not open: %v", name, officialDomain, err))
	}
	return true, r.finish(executionengine.StatusCompleted, fmt.Sprintf("opened %s's official website %s (the site Wikipedia names for it)", name, officialDomain))
}

// browserShowsSite reads the site the browser's address bar shows now
// ("" when no browser is on screen or the bar shows no site).
func (r *Runner) browserShowsSite(ctx context.Context) (*Observation, string) {
	obs := r.observe(ctx, true)
	if obs == nil {
		return nil, ""
	}
	if err := r.s.ensureEvidence(ctx, obs, "web.site", 0); err != nil && ctx.Err() != nil {
		return obs, ""
	}
	for _, e := range obs.Evidence("web.site") {
		if v := e.DetailString("site"); v != "" {
			return obs, v
		}
	}
	return obs, ""
}

// browserAddress reads the address the browser's address bar shows now
// ("" when no browser is on screen or the bar shows no address).
func (r *Runner) browserAddress(ctx context.Context) string {
	obs := r.observe(ctx, true)
	if obs == nil {
		return ""
	}
	if err := r.s.ensureEvidence(ctx, obs, "web.site", 0); err != nil && ctx.Err() != nil {
		return ""
	}
	for _, e := range obs.Evidence("web.site") {
		if v := e.DetailString("url"); v != "" {
			return v
		}
		if v := e.DetailString("site"); v != "" {
			return v
		}
	}
	for _, e := range obs.Evidence("browser.url-bar") {
		if v := e.DetailString("url"); v != "" {
			return v
		}
		if v := e.DetailString("text"); v != "" {
			return v
		}
	}
	return ""
}

// addressHasQuery reports whether an address carries the search words
// (duckduckgo.com/?q=what+is+vlc for "what is vlc"); spaces, plus signs and
// escapes are read alike, so a lossy read of the small address text still
// matches.
func addressHasQuery(address, query string) bool {
	norm := func(s string) string {
		if d, err := url.QueryUnescape(s); err == nil {
			s = d
		}
		s = strings.ToLower(s)
		for _, c := range []string{" ", "+", "%20"} {
			s = strings.ReplaceAll(s, c, "")
		}
		return s
	}
	q := norm(strings.TrimSpace(query))
	if q == "" {
		return false
	}
	a := strings.ToLower(address)
	for _, sep := range []string{"q=", "query=", "search="} {
		if i := strings.Index(a, sep); i >= 0 {
			rest := a[i+len(sep):]
			if j := strings.IndexAny(rest, "&#"); j >= 0 {
				rest = rest[:j]
			}
			return norm(rest) == q
		}
	}
	return false
}

// waitSiteShown waits until the browser's address bar shows the domain.
func (r *Runner) waitSiteShown(ctx context.Context, want string, timeout time.Duration) bool {
	deadline := scaledDeadline(timeout)
	for time.Now().Before(deadline) && ctx.Err() == nil {
		if _, site := r.browserShowsSite(ctx); site != "" && siteShownMatches(site, want) {
			return true
		}
		sleepCtx(ctx, 700*time.Millisecond)
	}
	return false
}

// officialResultLink picks among the page links on screen one whose text
// names the official domain (a search result's displayed address
// "videolan.org"), the first one on screen.
func officialResultLink(obs *Observation, officialDomain string) *Evidence {
	if obs == nil {
		return nil
	}
	_ = obs
	var best *Evidence
	for _, e := range obs.Evidence("web.page.link") {
		hay := strings.ToLower(e.DetailString("line") + " " + e.DetailString("text") + " " + e.DetailString("word") + " " + e.DetailString("url"))
		for _, m := range domainTokenRe.FindAllString(hay, -1) {
			d := registrableDomain(strings.ToLower(m))
			if d != "" && domainIsOfficial(d, officialDomain) {
				if best == nil || e.Rect.Y0 < best.Rect.Y0 {
					best = e
				}
			}
		}
	}
	return best
}
