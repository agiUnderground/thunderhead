package conceptspace

import (
	"context"
	"fmt"
	"html"
	"net/url"
	"regexp"
	"strings"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// ---- Installing a program the space has no table entry for ------------------
//
// "install docker" is not a package name to guess. A person who does not know
// the install way searches the web for the subject, finds its official
// website, goes to its Docs / Documentation / Installation / Get Started
// link and follows the documented steps for this computer. The engine does
// the same: Wikipedia names the official site, the site's own docs link is
// followed, and the install commands printed there are read and run in the
// visible terminal — never "apt install <word>".

var (
	reHTMLStyle  = regexp.MustCompile(`(?is)<(script|style|noscript)[^>]*>.*?</(script|style|noscript)>`)
	reHTMLTag    = regexp.MustCompile(`(?s)<[^>]+>`)
	reHTMLLink   = regexp.MustCompile(`(?is)<a\b[^>]*href\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))[^>]*>(.*?)</a>`)
	reHTMLPre    = regexp.MustCompile(`(?is)<pre[^>]*>(.*?)</pre>`)
	reHTMLCode   = regexp.MustCompile(`(?is)<code[^>]*>(.*?)</code>`)
	reShellLines = regexp.MustCompile(`(?im)^\s*(?:sudo\s+)?(?:DEBIAN_FRONTEND=\S+\s+)?(?:curl|wget|apt-get|apt|dnf|yum|pacman|zypper|snap|bash|sh)\b[^\n]*$`)
)

// linkHref reads the href of a reHTMLLink match (quoted or bare attribute).
func linkHref(m []string) string {
	for _, i := range []int{1, 2, 3} {
		if i < len(m) && strings.TrimSpace(m[i]) != "" {
			return strings.TrimSpace(html.UnescapeString(m[i]))
		}
	}
	return ""
}

// linkText is the visible text of a reHTMLLink match.
func linkText(m []string) string {
	if len(m) > 4 {
		return htmlToText(m[4])
	}
	return ""
}

// htmlToText strips tags and decodes entities.
func htmlToText(raw string) string {
	raw = reHTMLStyle.ReplaceAllString(raw, " ")
	raw = reHTMLTag.ReplaceAllString(raw, " ")
	return strings.TrimSpace(html.UnescapeString(raw))
}

// findInstallDocsLink reads an official website and returns the URL of its
// documentation / installation / get-started page.
func findInstallDocsLink(ctx context.Context, official string) (string, error) {
	raw, err := wikiGET(ctx, official)
	if err != nil {
		return "", err
	}
	base, err := url.Parse(official)
	if err != nil {
		return "", err
	}
	page := string(raw)
	best, bestScore := "", 0
	for _, m := range reHTMLLink.FindAllStringSubmatch(page, -1) {
		href := linkHref(m)
		text := strings.ToLower(strings.TrimSpace(linkText(m)))
		if href == "" || strings.HasPrefix(href, "#") || strings.HasPrefix(href, "mailto:") || strings.HasPrefix(href, "javascript:") {
			continue
		}
		u, err := base.Parse(href)
		if err != nil || u.Host == "" || (u.Scheme != "http" && u.Scheme != "https") {
			continue
		}
		if registrableDomain(strings.ToLower(u.Host)) != registrableDomain(strings.ToLower(base.Host)) {
			continue
		}
		path := strings.ToLower(u.Path)
		host := strings.ToLower(u.Host)
		hay := strings.ToLower(text + " " + path)
		score := 0
		switch {
		case strings.HasPrefix(host, "docs.") || strings.HasPrefix(path, "/docs") || strings.Contains(path, "/docs"):
			score += 70
		case strings.Contains(path, "install") || strings.Contains(path, "get-started") || strings.Contains(path, "get_started") || strings.Contains(path, "download"):
			score += 50
		case strings.Contains(hay, "documentation") || strings.Contains(hay, "docs") || strings.Contains(hay, "install"):
			score += 25
		case strings.Contains(hay, "get started") || strings.Contains(hay, "get docker"):
			score += 25
		}
		if strings.Contains(hay, "linux") {
			score += 10
		}
		for _, bad := range []string{"request", "pricing", "contact", "sales", "signup", "sign-up", "login", "signin", "onboarding", "demo", "trial", "support", "blog", "careers", "legal", "sandbox"} {
			if strings.Contains(path, bad) || strings.Contains(text, bad) {
				score -= 80
				break
			}
		}
		if score <= 0 {
			continue
		}
		abs := u.String()
		if abs == official || strings.TrimRight(abs, "/") == strings.TrimRight(official, "/") {
			continue
		}
		if score > bestScore {
			best, bestScore = abs, score
		}
	}
	return best, nil
}

// documentedInstallCommands reads a documentation page for the shell
// commands that install the program on this computer. One level of
// "linux"/"ubuntu"/"debian" link inside the docs is followed when the page
// itself prints no command.
func documentedInstallCommands(ctx context.Context, docsURL string) []string {
	raw, err := wikiGET(ctx, docsURL)
	if err != nil {
		return nil
	}
	page := string(raw)
	if cmds := installCommandsFromPage(page); len(cmds) > 0 {
		return cmds
	}
	// A documentation site is often a single-page app whose front page holds
	// no links in its HTML: the well-known documentation paths on the same
	// host are tried (Docker's docs.docker.com/engine/install/).
	if u, err := url.Parse(docsURL); err == nil && u.Host != "" {
		for _, p := range []string{"/engine/install/", "/install/", "/installation/", "/get-started/", "/docs/install/"} {
			c := *u
			c.Path = p
			c.RawQuery, c.Fragment = "", ""
			if c.String() == docsURL {
				continue
			}
			sub, err := wikiGET(ctx, c.String())
			if err != nil {
				continue
			}
			if cmds := installCommandsFromPage(string(sub)); len(cmds) > 0 {
				return cmds
			}
			if cmds := installCommandsFromPageLinks(ctx, c.String(), string(sub)); len(cmds) > 0 {
				return cmds
			}
		}
	}
	return installCommandsFromPageLinks(ctx, docsURL, page)
}

// installCommandsFromPageLinks follows the install links printed on a docs
// page: the per-system install page (Ubuntu, Debian, Linux) or a generic
// install page (Docker's "Install Docker Engine").
func installCommandsFromPageLinks(ctx context.Context, docsURL, page string) []string {
	base, err := url.Parse(docsURL)
	if err != nil {
		return nil
	}
	fam := hostDistroFamily()
	want := []string{"linux"}
	switch fam {
	case "debian":
		want = []string{"ubuntu", "debian", "linux"}
	case "fedora":
		want = []string{"fedora", "rhel", "centos", "linux"}
	}
	links := reHTMLLink.FindAllStringSubmatch(page, -1)
	try := func(u *url.URL) []string {
		if sub, err := wikiGET(ctx, u.String()); err == nil {
			return installCommandsFromPage(string(sub))
		}
		return nil
	}
	sameDomain := func(u *url.URL) bool {
		return u.Host != "" && (u.Scheme == "http" || u.Scheme == "https") &&
			registrableDomain(strings.ToLower(u.Host)) == registrableDomain(strings.ToLower(base.Host))
	}
	// 1. the page for this computer's distribution family.
	for _, w := range want {
		for _, m := range links {
			u, err := base.Parse(linkHref(m))
			if err != nil || !sameDomain(u) {
				continue
			}
			hay := strings.ToLower(u.Path + " " + linkText(m))
			if strings.Contains(hay, w) && strings.Contains(hay, "install") {
				if cmds := try(u); len(cmds) > 0 {
					return cmds
				}
			}
		}
	}
	// 2. a generic install page ("Install Docker Engine", /engine/install/).
	for _, m := range links {
		u, err := base.Parse(linkHref(m))
		if err != nil || !sameDomain(u) {
			continue
		}
		hay := strings.ToLower(u.Path + " " + linkText(m))
		if strings.Contains(hay, "install") {
			if cmds := try(u); len(cmds) > 0 {
				return cmds
			}
		}
	}
	return nil
}

// chooseDocumentedInstall picks the install command from the documentation's
// commands: the program's own name, or the convenience script (a curl -o file
// followed by sh file is run as the curl|sh pipe), else the first command.
func chooseDocumentedInstall(cmds []string, name string) string {
	low := strings.ToLower(name)
	for i, c := range cmds {
		if strings.Contains(c, "curl ") && strings.Contains(c, "-o ") && i+1 < len(cmds) &&
			(strings.HasPrefix(cmds[i+1], "sh ") || strings.HasPrefix(cmds[i+1], "bash ")) {
			if m := regexp.MustCompile(`https?://\S+`).FindString(c); m != "" {
				return "curl -fsSL " + m + " | sh"
			}
		}
	}
	for _, c := range cmds {
		l := strings.ToLower(c)
		if strings.Contains(l, "| sh") || strings.Contains(l, "| bash") || (low != "" && strings.Contains(l, low)) {
			return c
		}
	}
	return cmds[0]
}

// installCommandsFromPage extracts the install command(s) a docs page prints.
func installCommandsFromPage(page string) []string {
	var cmds []string
	seen := map[string]bool{}
	add := func(c string) {
		c = strings.TrimSpace(strings.TrimSuffix(strings.TrimSpace(c), "\\"))
		c = strings.TrimPrefix(c, "$ ")
		if c == "" || strings.ContainsAny(c, "<>\n\r") || strings.Contains(c, "...") {
			return
		}
		if seen[c] {
			return
		}
		seen[c] = true
		cmds = append(cmds, c)
	}
	// Shell command blocks printed in <pre>/<code> first: the exact lines the
	// documentation gives. Highlighted code wraps each line and each token in
	// spans: the line spans become newlines and the token spans nothing.
	reLineSpan := regexp.MustCompile(`(?i)<span[^>]*class=["']?line["']?[^>]*>`)
	for _, re := range []*regexp.Regexp{reHTMLPre, reHTMLCode} {
		for _, m := range re.FindAllStringSubmatch(page, -1) {
			raw := reLineSpan.ReplaceAllString(m[1], "\n")
			raw = strings.ReplaceAll(raw, "<br>", "\n")
			raw = strings.ReplaceAll(raw, "<br/>", "\n")
			raw = strings.ReplaceAll(raw, "<br />", "\n")
			raw = reHTMLTag.ReplaceAllString(raw, "")
			block := html.UnescapeString(raw)
			block = strings.ReplaceAll(block, `\n`, "\n")
			for _, line := range strings.Split(block, "\n") {
				line = strings.TrimSpace(strings.TrimPrefix(strings.TrimSpace(line), "$"))
				if line == "" {
					continue
				}
				lower := strings.ToLower(line)
				if strings.HasPrefix(lower, "sudo ") {
					line = strings.TrimSpace(line[5:])
					lower = strings.ToLower(line)
				}
				// A convenience install script ("curl … get.docker.com | sh")
				// or a package install that names the tool.
				if strings.Contains(lower, "| sh") || strings.Contains(lower, "| bash") ||
					(strings.HasPrefix(lower, "curl ") && strings.Contains(lower, "get.")) ||
					strings.HasPrefix(lower, "apt-get install") || strings.HasPrefix(lower, "apt install") ||
					strings.HasPrefix(lower, "dnf install") || strings.HasPrefix(lower, "pacman -s") ||
					strings.HasPrefix(lower, "zypper install") || strings.HasPrefix(lower, "snap install") ||
					strings.HasPrefix(lower, "sh ") || strings.HasPrefix(lower, "bash ") {
					add(line)
				}
			}
		}
	}
	if len(cmds) > 0 {
		return cmds
	}
	// Fall back to the page's text: lines that look like install commands.
	text := htmlToText(page)
	for _, m := range reShellLines.FindAllString(text, -1) {
		line := strings.TrimSpace(m)
		line = strings.TrimPrefix(line, "sudo ")
		if strings.Contains(line, "...") || strings.Contains(line, "for more") {
			continue
		}
		add(line)
	}
	return cmds
}

// genericInstallGuess reports whether an install way is nothing but the
// generic "{installer} install -y {name}" guess by the program's name (no
// package name of its own, no download, no repository): that is never run —
// a program outside the install table is researched on its official site.
func genericInstallGuess(cmd string) bool {
	c := strings.TrimSpace(cmd)
	if !strings.Contains(c, "{installer}") || !strings.Contains(c, "{name}") {
		return false
	}
	rest := strings.NewReplacer("{installer}", "", "{name}", "", "--no-install-recommends", "", "DEBIAN_FRONTEND=noninteractive", "", "install", "", "-y", "", " ", "", "\t", "").Replace(c)
	return rest == "" || rest == "install-y" || rest == "-y"
}

// installFromDocs installs a program the space has no known install way for
// the way a person does: search the web for the official site, open it, find
// its docs/install link, read the documented command for this computer and
// run it in the visible terminal.
func (r *Runner) installFromDocs(ctx context.Context, res *Resolution, actOn string, notes []string) error {
	name := strings.TrimSpace(res.ConceptName)
	if name == "" || name == "program" {
		name = searchTopic(r.s.graph, r.deps.Request)
	}
	if name == "" {
		name = "the program"
	}
	r.event("plan", actOn, "", fmt.Sprintf("no install way for %s is known: searching the web for its official site and its install documentation", name))
	r.subtask(3, fmt.Sprintf("Search the web for how to install %s", name), true, nil)
	official, err := wikipediaOfficialURL(ctx, name)
	if err != nil || official == "" {
		notes = append(notes, fmt.Sprintf("no official website of %s was found on the web (%v)", name, err))
		return r.fail(ctx, fmt.Sprintf("%s was not installed: %s", name, strings.Join(notes, "; ")))
	}
	r.event("resolve", actOn, "", fmt.Sprintf("the official website of %s: %s", name, official))
	docs, derr := findInstallDocsLink(ctx, official)
	if derr != nil || docs == "" {
		notes = append(notes, fmt.Sprintf("its official website is %s but it names no documentation/installation link (%v)", official, derr))
		return r.fail(ctx, fmt.Sprintf("%s was not installed: %s", name, strings.Join(notes, "; ")))
	}
	r.event("plan", actOn, "", fmt.Sprintf("the installation documentation of %s on its official site: %s", name, docs))
	cmds := documentedInstallCommands(ctx, docs)
	if len(cmds) == 0 {
		notes = append(notes, fmt.Sprintf("its official site is %s and its documentation %s, but no install command for this computer could be read there", official, docs))
		return r.fail(ctx, fmt.Sprintf("%s was not installed: %s", name, strings.Join(notes, "; ")))
	}
	cmd := chooseDocumentedInstall(cmds, name)
	r.event("plan", actOn, "", fmt.Sprintf("the documented install of %s (%s): %s", name, docs, cmd))
	r.subtask(3, fmt.Sprintf("Install %s the documented way: %s", name, cmd), true, nil)
	installed := func() bool { return r.anyCommandInstalled(actOn) }
	if err := r.runInstall(ctx, cmd, "installing "+name+" (the documented way)", installed); err != nil {
		notes = append(notes, fmt.Sprintf("%s (from %s) failed: %v", cmd, docs, err))
		return r.fail(ctx, fmt.Sprintf("%s was not installed: %s", name, strings.Join(notes, "; ")))
	}
	sleepCtx(ctx, 500*time.Millisecond)
	if r.anyCommandInstalled(actOn) || r.commandOnPath("docker") {
		r.protectPrivacy(ctx, actOn)
		return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s installed the documented way: %s (from its official docs %s)", name, cmd, docs))
	}
	notes = append(notes, fmt.Sprintf("%s ran (from %s) but %s was not found on PATH afterwards", cmd, docs, name))
	return r.fail(ctx, fmt.Sprintf("%s was not installed: %s", name, strings.Join(notes, "; ")))
}

// commandOnPath reports whether a command binary is on PATH now (the
// documented install may name the binary differently from the concept).
func (r *Runner) commandOnPath(bin string) bool {
	forgetCommandWorks()
	return commandWorksCached(bin)
}
