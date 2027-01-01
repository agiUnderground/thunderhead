package conceptspace

import (
	"context"
	"fmt"
	"html"
	"net/url"
	"regexp"
	"sort"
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

// installPlan is one documented way to install a program: the commands the
// documentation page lists, in order (the "Install using the repository"
// steps: key → repository → apt update → install), or a single convenience
// command ("curl -fsSL https://get.docker.com | sh").
type installPlan struct {
	Steps []string // shell commands, in order
	Label string   // "the repository steps" / "the convenience script" / ...
}

// summary is one line describing the plan: its steps joined ("a; b; c"),
// clipped when long.
func (p installPlan) summary() string {
	parts := make([]string, 0, len(p.Steps))
	for _, st := range p.Steps {
		parts = append(parts, firstLineOf(st))
	}
	out := strings.Join(parts, "; ")
	if r := []rune(out); len(r) > 360 {
		out = string(r[:360]) + "…"
	}
	return out
}

func firstLineOf(s string) string {
	if i := strings.Index(s, "\n"); i >= 0 {
		return strings.TrimSpace(s[:i]) + " …"
	}
	return strings.TrimSpace(s)
}

// docsBlock is one <pre>/<code> block of a documentation page read as the
// shell commands it lists, in order.
type docsBlock struct {
	Steps []string
}

// docsCommandWords are the first words of the lines of a documentation
// page's command block. A line that starts with anything else is prose (or
// the output a command printed) and ends the block's commands.
var docsCommandWords = map[string]bool{
	"apt": true, "apt-get": true, "dnf": true, "yum": true, "pacman": true, "zypper": true, "snap": true,
	"flatpak": true, "add-apt-repository": true, "dpkg": true, "rpm": true, "install": true, "mkdir": true,
	"curl": true, "wget": true, "tee": true, "chmod": true, "chown": true, "echo": true, "printf": true,
	"sh": true, "bash": true, "gpg": true, "apt-key": true, "systemctl": true, "usermod": true,
	"groupadd": true, "newgrp": true, "tar": true, "unzip": true, "export": true, "source": true,
	"cd": true, "rm": true, "cp": true, "mv": true, "ln": true, "set": true, "cat": true,
}

// looksLikeShellCommand reports whether a line of a docs block is a shell
// command rather than prose or command output.
func looksLikeShellCommand(line string) bool {
	fields := strings.Fields(line)
	if len(fields) == 0 {
		return false
	}
	word := strings.Trim(fields[0], `"'`)
	if i := strings.Index(word, "="); i > 0 {
		if i == len(word)-1 {
			return false // "Types:" style prose is not "VAR=value cmd"
		}
		word = word[:i] // VAR=value cmd
	}
	if docsCommandWords[word] {
		return true
	}
	// A pipeline, a chain or a redirect ("… | sh", "… && …", "… > /dev/null")
	// is a command whatever its first word.
	return strings.Contains(line, " | ") || strings.Contains(line, "&&")
}

// reHeredoc reads the here-document delimiter a line opens
// ("tee /etc/apt/sources.list.d/docker.sources <<EOF").
var reHeredoc = regexp.MustCompile(`<<-?\s*['"]?([A-Za-z_][A-Za-z0-9_]*)['"]?`)

// heredocDelim returns the delimiter of the here-document line opens ("" none).
func heredocDelim(line string) string {
	m := reHeredoc.FindStringSubmatch(line)
	if m == nil {
		return ""
	}
	return m[1]
}

// blockSteps reads one docs block as the shell commands it lists: the "$ "
// prompt and a leading "sudo" are dropped (the command runs in a root shell
// or through the terminal as the user), comment lines are skipped, a
// backslash continues the command on the next line, and a here-document
// ("tee file <<EOF … EOF") is one step whose lines are kept. Reading stops at
// the first line that is not a command (the output a command printed).
func blockSteps(block string) []string {
	var steps []string
	lines := strings.Split(strings.ReplaceAll(block, "\r\n", "\n"), "\n")
	for i := 0; i < len(lines); i++ {
		line := strings.TrimSpace(lines[i])
		if line == "" || strings.HasPrefix(line, "#") {
			continue
		}
		line = strings.TrimSpace(strings.TrimPrefix(strings.TrimPrefix(line, "$ "), "$"))
		if line == "" || strings.HasPrefix(line, "#") {
			continue
		}
		for strings.HasSuffix(line, "\\") && i+1 < len(lines) {
			i++
			line = strings.TrimRight(strings.TrimSuffix(line, "\\"), " \t") + " " + strings.TrimSpace(lines[i])
		}
		if strings.HasPrefix(strings.ToLower(line), "sudo ") {
			line = strings.TrimSpace(line[5:])
		}
		if delim := heredocDelim(line); delim != "" {
			body := []string{line}
			closed := false
			for i+1 < len(lines) {
				i++
				l := strings.TrimRight(lines[i], " \t")
				body = append(body, l)
				if strings.TrimSpace(l) == delim {
					closed = true
					break
				}
			}
			if !closed {
				return nil
			}
			steps = append(steps, strings.Join(body, "\n"))
			continue
		}
		if !looksLikeShellCommand(line) {
			break
		}
		steps = append(steps, line)
	}
	return steps
}

// docsBlocks reads the command blocks a documentation page prints, in
// document order, each block being one "run these commands" list. A block's
// text is repeated once per <pre> and once per <code> inside it: identical
// neighbours are folded into one.
func docsBlocks(page string) []docsBlock {
	var out []docsBlock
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
			steps := blockSteps(block)
			if len(steps) == 0 {
				continue
			}
			if n := len(out); n > 0 && strings.Join(out[n-1].Steps, "\n") == strings.Join(steps, "\n") {
				continue
			}
			out = append(out, docsBlock{Steps: steps})
		}
	}
	return out
}

// isInstallStep reports whether a documented command is a package install.
func isInstallStep(cmd string) bool {
	low := strings.ToLower(strings.TrimSpace(cmd))
	for _, pre := range []string{"apt-get install", "apt install", "dnf install", "yum install", "pacman -s", "zypper install", "snap install", "flatpak install"} {
		if strings.HasPrefix(low, pre) {
			return true
		}
	}
	return false
}

// blockSetsUpRepo reports whether a block configures a package repository
// (a signing key, an apt source list, a yum repo file): the steps a "install
// using the repository" section prints before the install command.
func blockSetsUpRepo(b docsBlock) bool {
	if len(b.Steps) == 0 {
		return false
	}
	// A block that only installs packages (no repository file written) is
	// not a repository setup ("apt install ca-certificates curl" alone).
	for _, st := range b.Steps {
		low := strings.ToLower(st)
		if strings.Contains(low, "/etc/apt/") || strings.Contains(low, "sources.list") ||
			strings.Contains(low, "keyring") || strings.Contains(low, "apt-key") ||
			strings.Contains(low, "yum.repos.d") || strings.Contains(low, "gpg --dearmor") ||
			strings.Contains(low, "repo.d") {
			return true
		}
	}
	return false
}

// urlInCommand returns the https URL a documented command downloads from.
func urlInCommand(cmd string) string {
	return regexp.MustCompile(`https?://[^\s"'<>|]+`).FindString(cmd)
}

// installPlansFromBlocks turns the command blocks a docs page prints into the
// ways it documents to install name, in the order they are followed:
//
//  1. the multi-step repository install — the source/key steps printed right
//     before the install command that names the program (Docker's "Install
//     using the repository": ca-certificates/curl → GPG key → apt source →
//     apt update → install docker-ce);
//  2. the convenience script (curl -o file; sh file → curl -fsSL … | sh);
//  3. a single documented command naming the program.
//
// Duplicates are dropped.
func installPlansFromBlocks(blocks []docsBlock, name string) []installPlan {
	lowName := strings.ToLower(strings.TrimSpace(name))
	var repo, conv, single []installPlan
	seen := map[string]bool{}
	add := func(dst *[]installPlan, p installPlan) {
		key := strings.Join(p.Steps, "\n")
		if len(p.Steps) == 0 || seen[key] {
			return
		}
		seen[key] = true
		*dst = append(*dst, p)
	}
	for i, b := range blocks {
		for j, st := range b.Steps {
			// 1/3. the install command that names the program.
			if isInstallStep(st) && (lowName == "" || strings.Contains(strings.ToLower(st), lowName)) {
				switch {
				case len(b.Steps) > 1:
					// The block itself is the "run these commands" list.
					add(&repo, installPlan{Steps: append([]string(nil), b.Steps...), Label: "the documented steps"})
				case i > 0 && blockSetsUpRepo(blocks[i-1]):
					// The repository is set up in the block printed just
					// before the install: the section's steps are one way.
					steps := append(append([]string(nil), blocks[i-1].Steps...), st)
					add(&repo, installPlan{Steps: steps, Label: "the repository steps"})
				default:
					add(&single, installPlan{Steps: []string{st}, Label: "the documented command"})
				}
			}
			// 2. the convenience script.
			low := strings.ToLower(st)
			if strings.Contains(low, "--dry-run") {
				continue
			}
			if strings.Contains(low, "| sh") || strings.Contains(low, "| bash") {
				if u := urlInCommand(st); u != "" {
					add(&conv, installPlan{Steps: []string{"curl -fsSL " + u + " | sh"}, Label: "the convenience script"})
				}
				continue
			}
			if (strings.HasPrefix(low, "curl ") || strings.HasPrefix(low, "wget ")) && j+1 < len(b.Steps) {
				nxt := strings.ToLower(b.Steps[j+1])
				if (strings.HasPrefix(nxt, "sh ") || strings.HasPrefix(nxt, "bash ")) && !strings.Contains(nxt, "--dry-run") {
					if u := urlInCommand(st); u != "" {
						add(&conv, installPlan{Steps: []string{"curl -fsSL " + u + " | sh"}, Label: "the convenience script"})
					}
				}
			}
		}
	}
	// The get.docker.com script comes before a test-channel one
	// (test.docker.com), and a test channel is only a last resort: it
	// installs the test build.
	real := conv[:0]
	for _, p := range conv {
		if !strings.Contains(p.Steps[0], "test.") {
			real = append(real, p)
		}
	}
	if len(real) > 0 {
		conv = real
	}
	sort.SliceStable(conv, func(i, j int) bool {
		return strings.Contains(conv[i].Steps[0], "get.") && !strings.Contains(conv[j].Steps[0], "get.")
	})
	out := append(append(append([]installPlan{}, repo...), conv...), single...)
	return out
}

// installPlansFromPageLinks follows the install links printed on a docs page
// to the per-system install page (Ubuntu, Debian, Linux) or a generic install
// page and returns the plans it documents.
func installPlansFromPageLinks(ctx context.Context, docsURL, page, name string) []installPlan {
	base, err := url.Parse(docsURL)
	if err != nil || base.Host == "" {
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
	sameDomain := func(u *url.URL) bool {
		return u.Host != "" && (u.Scheme == "http" || u.Scheme == "https") &&
			registrableDomain(strings.ToLower(u.Host)) == registrableDomain(strings.ToLower(base.Host))
	}
	try := func(u *url.URL) []installPlan {
		if sub, err := wikiGET(ctx, u.String()); err == nil {
			return installPlansFromBlocks(docsBlocks(string(sub)), name)
		}
		return nil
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
				if plans := try(u); len(plans) > 0 {
					return plans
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
			if plans := try(u); len(plans) > 0 {
				return plans
			}
		}
	}
	return nil
}

// documentedInstallPlans reads the install documentation of a program and
// returns the ways the pages document, in order of preference: the page
// itself, then the well-known documentation paths on the same host (Docker's
// docs.docker.com/engine/install/), then the install links it prints (the
// per-system install page). The first page that documents an install of the
// program wins — a landing page with code samples of its own (docker run
// hello-world) is not an install command and is skipped.
func documentedInstallPlans(ctx context.Context, docsURL, name string) []installPlan {
	raw, err := wikiGET(ctx, docsURL)
	if err != nil {
		return nil
	}
	page := string(raw)
	if plans := installPlansFromBlocks(docsBlocks(page), name); len(plans) > 0 {
		return plans
	}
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
			if plans := installPlansFromBlocks(docsBlocks(string(sub)), name); len(plans) > 0 {
				return plans
			}
			if plans := installPlansFromPageLinks(ctx, c.String(), string(sub), name); len(plans) > 0 {
				return plans
			}
		}
	}
	return installPlansFromPageLinks(ctx, docsURL, page, name)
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
	// The command blocks the page prints, read as the ordered lists of
	// commands they are ("run these commands": the repository steps, the
	// install command, the convenience script).
	var cmds []string
	seen := map[string]bool{}
	for _, b := range docsBlocks(page) {
		for _, st := range b.Steps {
			if !seen[st] {
				seen[st] = true
				cmds = append(cmds, st)
			}
		}
	}
	if len(cmds) > 0 {
		return cmds
	}
	seen = map[string]bool{}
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
	plans := documentedInstallPlans(ctx, docs, name)
	if len(plans) == 0 {
		notes = append(notes, fmt.Sprintf("its official site is %s and its documentation %s, but no install command for this computer could be read there", official, docs))
		return r.fail(ctx, fmt.Sprintf("%s was not installed: %s", name, strings.Join(notes, "; ")))
	}
	installed := func() bool { return r.anyCommandInstalled(actOn) }
	lowName := strings.ToLower(strings.TrimSpace(name))
	onPath := func() bool { return r.anyCommandInstalled(actOn) || (lowName != "" && r.commandOnPath(lowName)) }
	for i, plan := range plans {
		if i > 0 {
			r.event("plan", actOn, "", fmt.Sprintf("trying the other documented way of %s (%s): %s", name, plan.Label, plan.summary()))
		}
		r.event("plan", actOn, "", fmt.Sprintf("the documented install of %s (%s, %s, %d step(s)): %s", name, docs, plan.Label, len(plan.Steps), plan.summary()))
		r.subtask(3, fmt.Sprintf("Install %s (%s): %s", name, plan.Label, plan.summary()), true, nil)
		if err := r.runInstallPlan(ctx, plan, name, installed); err != nil {
			notes = append(notes, fmt.Sprintf("%s (from %s) failed: %v", plan.Label, docs, err))
			r.event("explore", actOn, "", fmt.Sprintf("the documented way of %s did not work: %v", name, err))
			continue
		}
		sleepCtx(ctx, 500*time.Millisecond)
		if onPath() {
			r.protectPrivacy(ctx, actOn)
			return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s installed the documented way (%s, from its official docs %s): %s", name, plan.Label, docs, plan.summary()))
		}
		notes = append(notes, fmt.Sprintf("%s ran (from %s) but %s was not found on PATH afterwards", plan.summary(), docs, name))
	}
	return r.fail(ctx, fmt.Sprintf("%s was not installed: %s", name, strings.Join(notes, "; ")))
}

// runInstallPlan runs the commands of a documented install plan in order in
// the visible terminal (one terminal, as a person following the docs would):
// each step is confirmed by its own exit status, and the last one also by the
// program being on PATH afterwards. A failing step stops the plan with the
// step that failed named.
func (r *Runner) runInstallPlan(ctx context.Context, plan installPlan, name string, installed func() bool) error {
	for i, step := range plan.Steps {
		what := fmt.Sprintf("installing %s (step %d of %d: %s)", name, i+1, len(plan.Steps), firstLineOf(step))
		var done func() bool
		if i == len(plan.Steps)-1 {
			done = installed
		}
		if err := r.runInstall(ctx, step, what, done); err != nil {
			return fmt.Errorf("step %d of %d (%s): %w", i+1, len(plan.Steps), firstLineOf(step), err)
		}
	}
	return nil
}

// commandOnPath reports whether a command binary is on PATH now (the
// documented install may name the binary differently from the concept).
func (r *Runner) commandOnPath(bin string) bool {
	forgetCommandWorks()
	return commandWorksCached(bin)
}
