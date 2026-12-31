package conceptspace

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"runtime"
	"strings"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// ---- Downloading a program ---------------------------------------------------
//
// "download gimp installer" (or any program, or a kind of program: "download
// a video player") asks for the program's installer FILE, not an install:
//
//  1. The distribution's package, fetched by its package manager without
//     installing it (apt-get download, dnf download, pacman -Sw, zypper
//     download) into the Downloads folder — deterministic, no website to
//     trust. The package is checked to exist in the package index first (a
//     fresh system may need `apt-get update`), and a package that is only a
//     snap wrapper is skipped: it is not the program.
//  2. Otherwise the program's official website: web search in the browser,
//     the candidate domain CROSS-CHECKED against Wikipedia (Wikidata P856 /
//     the article's own links), never trusted for its search rank; then the
//     site is opened and its download link for this computer's architecture
//     (uname -m / runtime.GOARCH) clicked, and the file landing in Downloads
//     is the confirmation.

// downloadProgramStep runs a request to download a program. It reports
// whether the request was such a download (false: the usual ways).
func (r *Runner) downloadProgramStep(ctx context.Context, res *Resolution) (bool, error) {
	if res == nil || res.ActionID != "act.download" || r.deps.Actuator == nil {
		return false, nil
	}
	actOn := res.ActOn
	if actOn == "" {
		actOn = res.ConceptID
	}
	// A link on a page, or the site of a page, is the browser's download
	// flow (the link is clicked on the page shown).
	if actOn == "" || actOn == "program" || r.s.graph.IsA(actOn, "web.page.link") || r.s.graph.IsA(actOn, "web.site") {
		return false, nil
	}
	prog := actOn
	if !r.s.graph.IsA(prog, "program") {
		// A kind of program ("a video player"): one of the programs that are
		// it is realized, as installing a kind does.
		sub := r.realizeKind(prog)
		if sub == "" {
			return false, nil
		}
		prog = sub
	}
	name := res.ConceptName
	if c, ok := r.s.graph.Get(prog); ok && c.Name != "" {
		name = c.Name
	}
	var notes []string
	// The browser shows the program's official website ("go to its official
	// website and download it"): "download it" is the download link on the
	// page the person is looking at — the package manager is the fallback
	// (the official site gives Linux users the distribution's package).
	if did, derr := r.downloadFromShownSite(ctx, prog, name, &notes); did {
		if derr == nil {
			return true, nil
		}
		r.event("explore", prog, "", fmt.Sprintf("the download from the shown site did not land: %v", derr))
		// The package way that follows is the site's own route for Linux.
		r.downloadSiteName = name
	}
	// 1. The distribution's package (no install).
	if did, err := r.downloadProgramPackage(ctx, prog, name, &notes); did {
		return true, err
	}
	// 2. The program's official website, validated against Wikipedia.
	if did, err := r.downloadProgramFromWebsite(ctx, prog, name, &notes); did {
		return true, err
	}
	if len(notes) == 0 {
		notes = append(notes, "no package and no official website could be found for it")
	}
	return true, r.fail(ctx, fmt.Sprintf("%s was not downloaded: %s", name, strings.Join(notes, "; ")))
}

// downloadFromShownSite downloads a program from its official website when
// the browser shows that site now: the site is checked against Wikipedia's
// official website of the program (the page shown is trusted only when its
// domain is that one). It reports whether the shown site was the official
// one (false: no browser on screen, or another site is shown).
func (r *Runner) downloadFromShownSite(ctx context.Context, prog, name string, notes *[]string) (bool, error) {
	_, site := r.browserShowsSite(ctx)
	if site == "" || isSearchEngineDomain(registrableDomain(domainOfURL(site))) {
		return false, nil
	}
	official, err := wikipediaOfficialURL(ctx, name)
	if err != nil || official == "" {
		return false, nil
	}
	officialDomain := registrableDomain(domainOfURL(official))
	if officialDomain == "" || !domainIsOfficial(site, officialDomain) {
		return false, nil
	}
	r.event("plan", prog, "wikipedia", fmt.Sprintf("the browser shows %s, the official website of %s (%s): the download link on it is clicked", site, name, officialDomain))
	r.downloadSiteDomain = officialDomain
	return r.downloadFromOfficialSite(ctx, prog, name, officialDomain, "https://"+registrableDomain(domainOfURL(site)), notes)
}

// ---- 1. The package manager way ---------------------------------------------

// downloadProgramPackage downloads a program's distribution package into the
// Downloads folder without installing it. It reports whether the package way
// could be used at all (false: no package for this distribution, the index
// does not know it, it is only a snap wrapper, or the package manager failed
// — notes says why, and the website way is tried next).
//
// The download is tried DIRECTLY first with the package lists the system has
// (it works when they are there and fails at once when they are not); only
// when the lists are missing or stale is the index refreshed — and that
// refresh has a bounded budget, so a slow mirror never holds the task for
// minutes.
func (r *Runner) downloadProgramPackage(ctx context.Context, prog, name string, notes *[]string) (bool, error) {
	pkg := r.packageNameFor(prog)
	if pkg == "" {
		*notes = append(*notes, "no package name is known for "+name)
		return false, nil
	}
	tool := downloadToolHere()
	if tool == "" {
		*notes = append(*notes, "no package manager (apt-get, dnf, pacman, zypper) is installed")
		return false, nil
	}
	dir := downloadsDirOrMake()
	if dir == "" {
		*notes = append(*notes, "the Downloads folder could not be made")
		return false, nil
	}
	cmd := packageDownloadCommand(tool, pkg, dir)
	if cmd == "" {
		*notes = append(*notes, "no download command is known for "+tool)
		return false, nil
	}
	// What the package index says now (apt-cache show, dnf info …), read
	// once: a package it knows and that is only a snap wrapper is skipped
	// outright — it is not the program.
	inIndex := r.packageInIndex(ctx, tool, pkg)
	if inIndex && snapStubPackage(pkg) {
		*notes = append(*notes, fmt.Sprintf("the %s package is only a snap wrapper, not the program", pkg))
		return false, nil
	}
	// A fresh system (a container) ships with an empty package list: nothing
	// can be downloaded until it is refreshed — bounded, on the host, so a
	// slow mirror never holds the task for minutes.
	if !inIndex && !packageIndexPresentFn(tool) {
		if !r.refreshPackageIndexBounded(ctx, tool) {
			*notes = append(*notes, fmt.Sprintf("the %s package index is empty and refreshing it did not finish within %s", tool, indexUpdateBudget))
			return false, nil
		}
		inIndex = r.packageInIndex(ctx, tool, pkg)
		if inIndex && snapStubPackage(pkg) {
			*notes = append(*notes, fmt.Sprintf("the %s package is only a snap wrapper, not the program", pkg))
			return false, nil
		}
	}
	// The download itself, with the lists the system has now: it works when
	// they are there and fails at once when they are not (then the website
	// way is tried).
	before := downloadFiles(dir)
	err := r.runPackageDownload(ctx, prog, pkg, tool, cmd, dir, before)
	if err == nil {
		return r.finishPackageDownload(pkg, tool, dir, before)
	}
	*notes = append(*notes, fmt.Sprintf("%s failed: %v", cmd, err))
	return false, nil
}

// refreshPackageIndexBounded refreshes the package index with the bounded
// budget (see indexUpdateBudget), recording what happened.
func (r *Runner) refreshPackageIndexBounded(ctx context.Context, tool string) bool {
	r.event("act", "act.update", "", fmt.Sprintf("refresh the %s package index (at most %s) before trying the download again", tool, indexUpdateBudget))
	if r.updatePackageIndexBounded(ctx, indexUpdateBudget) {
		return true
	}
	r.event("explore", "act.update", "", fmt.Sprintf("the package index was not refreshed within %s: not waiting longer", indexUpdateBudget))
	return false
}

// runPackageDownload runs the download command (visible in a shell terminal
// when there is one, on the host otherwise) and checks the package file
// landed in dir.
func (r *Runner) runPackageDownload(ctx context.Context, prog, pkg, tool, cmd, dir string, before downloadBaseline) error {
	r.event("act", prog, "", fmt.Sprintf("download the %s package with %s (no install): %s", pkg, tool, cmd))
	r.subtask(3, fmt.Sprintf("Downloading the %s package (%s) into %s", pkg, tool, dir), true, nil)
	done := func() bool { return findPackageFile(dir, before, pkg) != "" }
	if err := r.runInstall(ctx, cmd, "downloading "+pkg, done); err != nil {
		return err
	}
	deadline := time.Now().Add(10 * time.Second)
	for {
		if findPackageFile(dir, before, pkg) != "" {
			return nil
		}
		if time.Now().After(deadline) || ctx.Err() != nil {
			break
		}
		sleepCtx(ctx, 250*time.Millisecond)
	}
	return fmt.Errorf("no package file appeared in %s", dir)
}

// finishPackageDownload records the downloaded package as last.downloaded
// and completes the task with its path.
func (r *Runner) finishPackageDownload(pkg, tool, dir string, before downloadBaseline) (bool, error) {
	file := findPackageFile(dir, before, pkg)
	if file == "" {
		return false, nil
	}
	r.s.Memory().SetFact("last.downloaded", "file", file, 0.95, "action", 30*time.Minute)
	msg := fmt.Sprintf("downloaded %s (%s for this system via %s; not installed)", file, pkg, tool)
	if r.downloadSiteDomain != "" {
		// The official website was shown and its download link led to no
		// file: on Linux a project's download page points to the
		// distribution's package, which is what the package manager fetches.
		msg = fmt.Sprintf("downloaded %s: %s's official website %s gives Linux users the distribution's package, fetched with %s (not installed)", file, r.downloadSiteName, r.downloadSiteDomain, tool)
		r.downloadSiteDomain, r.downloadSiteName = "", ""
	}
	return true, r.finish(executionengine.StatusCompleted, msg)
}

// packageIndexPresentFn is packageIndexPresent; tests replace it to simulate
// a system whose package lists are empty.
var packageIndexPresentFn = packageIndexPresent

// packageIndexPresent reports whether the package manager has a package
// index on disk at all: a fresh container has none until it is updated.
func packageIndexPresent(tool string) bool {
	has := func(pattern string) bool {
		matches, _ := filepath.Glob(pattern)
		for _, m := range matches {
			if st, err := os.Stat(m); err == nil && !st.IsDir() && st.Size() > 0 {
				return true
			}
		}
		return false
	}
	switch tool {
	case "apt-get":
		return has("/var/lib/apt/lists/*_Packages*") || has("/var/lib/apt/lists/*_packages*")
	case "dnf":
		return has("/var/cache/dnf/*/repodata/*") || has("/var/cache/dnf/repodata/*")
	case "pacman":
		return has("/var/lib/pacman/sync/*.db")
	case "zypper":
		return has("/var/cache/zypp/solv/*/solv") || has("/var/cache/zypp/raw/*")
	}
	return false
}

// packageNameFor is the package a program is distributed as: the name of its
// start command (gimp, firefox, vlc), else the concept's own short name.
func (r *Runner) packageNameFor(prog string) string {
	if pkg := launchPackage(r, prog); pkg != "" {
		return pkg
	}
	if c, ok := r.s.graph.Get(prog); ok {
		n := strings.ToLower(shortName(prog))
		if strings.ContainsAny(n, " ") {
			n = strings.ToLower(strings.ReplaceAll(c.Name, " ", "-"))
		}
		if n != "" && n != "program" {
			return n
		}
	}
	return ""
}

// distroIdentity reads the distribution's ID and ID_LIKE from /etc/os-release.
func distroIdentity() (id, like string) {
	raw, err := os.ReadFile("/etc/os-release")
	if err != nil {
		return "", ""
	}
	for _, line := range strings.Split(string(raw), "\n") {
		line = strings.TrimSpace(line)
		switch {
		case strings.HasPrefix(line, "ID="):
			id = strings.ToLower(strings.Trim(strings.TrimPrefix(line, "ID="), `"`))
		case strings.HasPrefix(line, "ID_LIKE="):
			like = strings.ToLower(strings.Trim(strings.TrimPrefix(line, "ID_LIKE="), `"`))
		}
	}
	return id, like
}

// pickDownloadTool is the package manager to fetch a package with on a
// distribution: the distribution's own first (apt-get on Debian/Ubuntu, dnf
// on Fedora, pacman on Arch, zypper on openSUSE), else any installed one.
// has says whether a tool exists on this computer.
func pickDownloadTool(id, like string, has func(string) bool) string {
	family := id + " " + like
	switch {
	case strings.Contains(family, "debian") || strings.Contains(family, "ubuntu"):
		if has("apt-get") {
			return "apt-get"
		}
	case strings.Contains(family, "fedora") || strings.Contains(family, "rhel") || strings.Contains(family, "centos"):
		if has("dnf") {
			return "dnf"
		}
	case strings.Contains(family, "arch") || strings.Contains(family, "manjaro"):
		if has("pacman") {
			return "pacman"
		}
	case strings.Contains(family, "suse"):
		if has("zypper") {
			return "zypper"
		}
	}
	for _, t := range []string{"apt-get", "dnf", "pacman", "zypper"} {
		if has(t) {
			return t
		}
	}
	return ""
}

// downloadToolHere is pickDownloadTool for this computer.
func downloadToolHere() string {
	id, like := distroIdentity()
	return pickDownloadTool(id, like, toolAvailable)
}

// packageDownloadCommand is the command that fetches a package into dir
// WITHOUT installing it, or "" for an unknown package manager.
func packageDownloadCommand(tool, pkg, dir string) string {
	if pkg == "" || dir == "" {
		return ""
	}
	q := shellQuote(pkg)
	var c string
	switch tool {
	case "apt-get":
		c = "apt-get download " + q
	case "dnf":
		c = "dnf download " + q
	case "pacman":
		c = "pacman -Sw --noconfirm " + q
	case "zypper":
		c = "zypper --non-interactive download " + q
	default:
		return ""
	}
	return fmt.Sprintf("cd %s && %s", shellQuote(dir), c)
}

// packageInIndex reports whether the package index knows pkg (apt-cache show,
// dnf info, pacman -Si, zypper info).
func (r *Runner) packageInIndex(ctx context.Context, tool, pkg string) bool {
	if pkg == "" {
		return false
	}
	var args []string
	switch tool {
	case "apt-get":
		args = []string{"apt-cache", "show", pkg}
	case "dnf":
		args = []string{"dnf", "--cacheonly", "info", pkg}
	case "pacman":
		args = []string{"pacman", "-Si", pkg}
	case "zypper":
		args = []string{"zypper", "--non-interactive", "--no-refresh", "info", pkg}
	default:
		return false
	}
	cctx, cancel := context.WithTimeout(ctx, 20*time.Second)
	defer cancel()
	out, err := exec.CommandContext(cctx, args[0], args[1:]...).CombinedOutput()
	if err != nil {
		return false
	}
	text := string(out)
	if tool == "apt-get" {
		return aptCacheShowHasPackage(text, pkg)
	}
	return strings.TrimSpace(text) != ""
}

// aptCacheShowHasPackage reads `apt-cache show` output and reports whether it
// describes the package pkg (a paragraph with a "Package: pkg" header).
func aptCacheShowHasPackage(show, pkg string) bool {
	want := strings.ToLower(strings.TrimSpace(pkg))
	if want == "" {
		return false
	}
	for _, para := range strings.Split(show, "\n\n") {
		for _, line := range strings.Split(para, "\n") {
			line = strings.TrimSpace(line)
			if !strings.HasPrefix(strings.ToLower(line), "package:") {
				continue
			}
			name := strings.TrimSpace(line[len("package:"):])
			if strings.EqualFold(name, want) {
				return true
			}
		}
	}
	return false
}

// downloadsDirOrMake is the user's Downloads folder, made if it does not
// exist yet (a fresh account may have none).
func downloadsDirOrMake() string {
	if d := downloadsDir(); d != "" {
		return d
	}
	home := homeDir()
	if home == "" {
		return ""
	}
	d := filepath.Join(home, "Downloads")
	if err := os.MkdirAll(d, 0o755); err != nil {
		return ""
	}
	return d
}

// downloadBaseline is a folder's files with their modification times, taken
// before a download: what is already there (and unchanged) is not this
// download.
type downloadBaseline map[string]time.Time

// downloadFiles records the files in a folder and when they were changed.
func downloadFiles(dir string) downloadBaseline {
	out := downloadBaseline{}
	entries, err := os.ReadDir(dir)
	if err != nil {
		return out
	}
	for _, e := range entries {
		if e.IsDir() || strings.HasPrefix(e.Name(), ".") {
			continue
		}
		if st, err := e.Info(); err == nil {
			out[e.Name()] = st.ModTime()
		}
	}
	return out
}

// newDownloadFile finds the file a download added to dir: a new, non-empty,
// finished file (not a ".part"/".crdownload" in progress) — or an existing
// one the download replaced (its modification time moved) — preferring one
// named after pkg (gimp_3.2.2_amd64.deb) and a package extension.
func newDownloadFile(dir string, before downloadBaseline, pkg string) string {
	entries, err := os.ReadDir(dir)
	if err != nil {
		return ""
	}
	lowPkg := strings.ToLower(pkg)
	best, bestScore := "", 0
	for _, e := range entries {
		if e.IsDir() || strings.HasPrefix(e.Name(), ".") {
			continue
		}
		name := e.Name()
		low := strings.ToLower(name)
		if strings.HasSuffix(low, ".part") || strings.HasSuffix(low, ".crdownload") || strings.HasSuffix(low, ".tmp") || strings.HasSuffix(low, ".download") {
			continue
		}
		st, err := os.Stat(filepath.Join(dir, name))
		if err != nil || st.Size() == 0 {
			continue
		}
		if prev, existed := before[name]; existed && !st.ModTime().After(prev) {
			continue // already here before the download and not written since
		}
		score := 1
		if lowPkg != "" && strings.Contains(low, lowPkg) {
			score += 3
		}
		for _, ext := range []string{".deb", ".rpm", ".pkg.tar", ".dmg", ".msi", ".exe", ".appimage", ".tar.xz", ".tar.gz", ".flatpak"} {
			if strings.HasSuffix(low, ext) || strings.Contains(low, ext+".") {
				score += 2
				break
			}
		}
		if score > bestScore {
			best, bestScore = filepath.Join(dir, name), score
		}
	}
	return best
}

// findPackageFile is the package file a successful download left in dir: a
// new (or rewritten) file, else a package file named after pkg that was
// already in Downloads — apt-get download keeps the archive's own timestamp,
// so re-downloading the same version leaves the file looking unchanged.
func findPackageFile(dir string, before downloadBaseline, pkg string) string {
	if f := newDownloadFile(dir, before, pkg); f != "" {
		return f
	}
	return existingPackageFile(dir, pkg)
}

// existingPackageFile is a finished package file named after pkg in dir.
func existingPackageFile(dir, pkg string) string {
	lowPkg := strings.ToLower(pkg)
	if lowPkg == "" {
		return ""
	}
	entries, err := os.ReadDir(dir)
	if err != nil {
		return ""
	}
	best := ""
	for _, e := range entries {
		if e.IsDir() || strings.HasPrefix(e.Name(), ".") {
			continue
		}
		low := strings.ToLower(e.Name())
		if !strings.Contains(low, lowPkg) {
			continue
		}
		okExt := false
		for _, ext := range []string{".deb", ".rpm", ".pkg.tar", ".dmg", ".msi", ".exe", ".appimage", ".tar.xz", ".tar.gz", ".flatpak"} {
			if strings.HasSuffix(low, ext) || strings.Contains(low, ext+".") {
				okExt = true
				break
			}
		}
		if !okExt {
			continue
		}
		if st, err := os.Stat(filepath.Join(dir, e.Name())); err == nil && st.Size() > 0 {
			best = filepath.Join(dir, e.Name())
		}
	}
	return best
}

// ---- 2. The official website way ---------------------------------------------

// downloadProgramFromWebsite downloads a program's installer from its official
// website: search the web, validate the candidate against Wikipedia's official
// website (the domain must be the same, subdomains allowed), open the site,
// click the download link for this computer's architecture, and verify the
// file landed in Downloads. It reports whether the website way could be
// attempted (false: Wikipedia knows no official site, the search matched no
// official domain, or no download link / file was found — notes says which).
func (r *Runner) downloadProgramFromWebsite(ctx context.Context, prog, name string, notes *[]string) (bool, error) {
	official, err := wikipediaOfficialURL(ctx, name)
	if err != nil {
		*notes = append(*notes, fmt.Sprintf("Wikipedia could not be asked for the official website of %s: %v", name, err))
		return false, nil
	}
	if official == "" {
		*notes = append(*notes, fmt.Sprintf("Wikipedia names no official website for %s: not downloading from an unverified site", name))
		return false, nil
	}
	officialDomain := registrableDomain(domainOfURL(official))
	if officialDomain == "" {
		*notes = append(*notes, fmt.Sprintf("the official website %q is not a usable address", official))
		return false, nil
	}
	r.event("plan", prog, "wikipedia", fmt.Sprintf("the official website of %s on Wikipedia is %s (%s)", name, official, officialDomain))

	// Search the web in the browser. The search results are only candidates:
	// the domain Wikipedia names is what decides which one is the real site.
	searchURL := "https://duckduckgo.com/?q=" + url.QueryEscape(name+" official download")
	if err := r.runSubRequest(ctx, "go to "+searchURL, "searching the web for the official download of "+name); err != nil {
		*notes = append(*notes, fmt.Sprintf("the web search did not open: %v", err))
		return false, nil
	}
	target := ""
	cands := pageLinkDomains(r.observe(ctx, true))
	if len(cands) == 0 {
		// The results could not be read as domains: the site Wikipedia names
		// is official by definition, so it is opened directly.
		target = official
	} else {
		for _, d := range cands {
			if domainIsOfficial(d, officialDomain) {
				target = "https://" + d
				r.event("judge", prog, "wikipedia", fmt.Sprintf("search result %s matches the official domain %s on Wikipedia", d, officialDomain))
				break
			}
		}
		if target == "" {
			*notes = append(*notes, fmt.Sprintf("the search results (%s) do not name the official website %s: not downloading from an unverified site", strings.Join(cands, ", "), officialDomain))
			return false, nil
		}
	}
	if err := r.runSubRequest(ctx, "go to "+target, "opening the official site of "+name); err != nil {
		*notes = append(*notes, fmt.Sprintf("the official site %s did not open: %v", target, err))
		return false, nil
	}
	return r.downloadFromOfficialSite(ctx, prog, name, officialDomain, target, notes)
}

// downloadFromOfficialSite clicks the download link on the program's official
// site shown in the browser and confirms the file landed in Downloads. Up to
// three pages are followed (a "download" button often opens the downloads
// page first). It reports whether the attempt was made (true) — err is nil
// when the file landed.
func (r *Runner) downloadFromOfficialSite(ctx context.Context, prog, name, officialDomain, target string, notes *[]string) (bool, error) {
	dir := downloadsDirOrMake()
	if dir == "" {
		*notes = append(*notes, "the Downloads folder could not be made")
		return false, nil
	}
	before := downloadFiles(dir)
	arch := runtime.GOARCH
	// A "download" button often opens the downloads page first: the page is
	// read, its download link clicked, and up to three pages followed.
	for hop := 0; hop < 3; hop++ {
		obs := r.observe(ctx, true)
		if obs == nil {
			*notes = append(*notes, "the page could not be looked at")
			return false, nil
		}
		if err := r.s.ensureEvidence(ctx, obs, "web.page.link", 0); err != nil && ctx.Err() != nil {
			return false, ctx.Err()
		}
		// A site's download link is often a button (videolan.org's orange
		// "Download VLC"): a filled box with its label, read as a page
		// button — as much a download link as a coloured word.
		evs := append(obs.Evidence("web.page.link"), obs.Evidence("web.page.button")...)
		link := pickArchDownloadLink(evs, arch)
		if link == nil && hop < 2 {
			link = pickGenericDownloadLink(evs)
		}
		if link == nil {
			if file := waitForNewDownload(ctx, dir, before, time.Now().Add(-60*time.Second), 2*time.Second); file != "" {
				return r.finishProgramDownload(prog, name, file, officialDomain, arch)
			}
			*notes = append(*notes, fmt.Sprintf("no download link for linux/%s was found on %s", arch, target))
			return false, nil
		}
		cx, cy := link.Rect.Center()
		r.event("act", "web.page.link", "", fmt.Sprintf("click the download link %q at (%d,%d)", link.DetailString("word"), cx, cy))
		r.subtask(3, fmt.Sprintf("Clicking the download link %q on %s", link.DetailString("word"), target), true, nil)
		if err := r.deps.Actuator.Click(ctx, cx, cy); err != nil {
			*notes = append(*notes, fmt.Sprintf("the download link could not be clicked: %v", err))
			return false, nil
		}
		if file := waitForNewDownload(ctx, dir, before, time.Now().Add(-5*time.Second), 20*time.Second); file != "" {
			return r.finishProgramDownload(prog, name, file, officialDomain, arch)
		}
		// Nothing landed: the link led to another page (the downloads page).
		*notes = append(*notes, fmt.Sprintf("clicking %q did not download a file", link.DetailString("word")))
		sleepCtx(ctx, 1500*time.Millisecond)
	}
	// Still on the site: a last look for a file that landed after the last click.
	if file := waitForNewDownload(ctx, dir, before, time.Now().Add(-30*time.Second), 2*time.Second); file != "" {
		return r.finishProgramDownload(prog, name, file, officialDomain, arch)
	}
	return false, fmt.Errorf("no file landed in %s after the download links on %s", dir, target)
}

// finishProgramDownload records the file and completes the task.
func (r *Runner) finishProgramDownload(prog, name, file, officialDomain, arch string) (bool, error) {
	r.s.Memory().SetFact("last.downloaded", "file", file, 0.95, "action", 30*time.Minute)
	return true, r.finish(executionengine.StatusCompleted,
		fmt.Sprintf("downloaded %s (the %s installer for linux/%s from its official site %s, whose domain was confirmed on Wikipedia)", file, name, arch, officialDomain))
}

// runSubRequest runs one page step (open a site, search) through the engine's
// own browser flow.
func (r *Runner) runSubRequest(ctx context.Context, request, why string) error {
	r.event("plan", "web.site", "browser", fmt.Sprintf("%s: %s", why, request))
	rd := r.deps
	rd.Reporter = &chainReporter{Reporter: r.deps.Reporter}
	rd.Request, rd.Context = request, request
	rd.PreferTerminal, rd.Hints = false, nil
	nr := NewRunner(rd)
	if err := nr.Run(ctx); err != nil {
		return err
	}
	if ep := nr.Episode(); ep != nil && ep.Outcome != "" && ep.Outcome != executionengine.StatusCompleted {
		return fmt.Errorf("%s", ep.Summary)
	}
	return nil
}

// waitForNewDownload waits for a file to land in dir (new since before, its
// size holding between two polls).
func waitForNewDownload(ctx context.Context, dir string, before downloadBaseline, since time.Time, timeout time.Duration) string {
	deadline := time.Now().Add(timeout)
	sizes := map[string]int64{}
	for time.Now().Before(deadline) && ctx.Err() == nil {
		entries, err := os.ReadDir(dir)
		if err == nil {
			for _, e := range entries {
				if e.IsDir() || strings.HasPrefix(e.Name(), ".") {
					continue
				}
				low := strings.ToLower(e.Name())
				if strings.HasSuffix(low, ".part") || strings.HasSuffix(low, ".crdownload") || strings.HasSuffix(low, ".tmp") || strings.HasSuffix(low, ".download") {
					continue
				}
				st, err := os.Stat(filepath.Join(dir, e.Name()))
				if err != nil || st.Size() == 0 {
					continue
				}
				if prev, existed := before[e.Name()]; existed && !st.ModTime().After(prev) {
					continue
				}
				if !since.IsZero() && st.ModTime().Before(since) {
					continue
				}
				if prev, ok := sizes[e.Name()]; ok && prev == st.Size() {
					return filepath.Join(dir, e.Name())
				}
				sizes[e.Name()] = st.Size()
			}
		}
		sleepCtx(ctx, 500*time.Millisecond)
	}
	return ""
}

// ---- Wikipedia: the official website -----------------------------------------

var wikiHTTP = &http.Client{Timeout: 15 * time.Second}

func wikiGET(ctx context.Context, rawURL string) ([]byte, error) {
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, rawURL, nil)
	if err != nil {
		return nil, err
	}
	req.Header.Set("User-Agent", "Thunderhead/1.0 (Linux desktop agent)")
	resp, err := wikiHTTP.Do(req)
	if err != nil {
		return nil, err
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		return nil, fmt.Errorf("HTTP %d", resp.StatusCode)
	}
	return io.ReadAll(io.LimitReader(resp.Body, 4<<20))
}

// wikipediaOfficialURL asks Wikipedia (through Wikidata) for a program's
// official website: the article's Wikidata item's "official website" (P856),
// else the article's external links voted by domain. "" when Wikipedia knows
// no article or no official site.
func wikipediaOfficialURL(ctx context.Context, title string) (string, error) {
	title = strings.TrimSpace(title)
	if title == "" {
		return "", nil
	}
	u, err := wikipediaArticleOfficialURL(ctx, title)
	if err != nil || u != "" {
		return u, err
	}
	// "VLC" is a disambiguation page (VLC media player, a village, a
	// stock ticker…): the article the name usually means is the one the
	// encyclopedia's own search puts first for the name as a program.
	titles, serr := wikipediaSearchTitles(ctx, title+" software")
	if serr != nil {
		return "", serr
	}
	for _, alt := range titles {
		if strings.EqualFold(alt, title) {
			continue
		}
		if u, err := wikipediaArticleOfficialURL(ctx, alt); err == nil && u != "" {
			return u, nil
		}
	}
	return "", nil
}

// wikipediaArticleOfficialURL asks for one article's official website: its
// Wikidata item's "official website" (P856), else the article's external
// links voted by domain.
func wikipediaArticleOfficialURL(ctx context.Context, title string) (string, error) {
	page := strings.ReplaceAll(title, " ", "_")
	raw, err := wikiGET(ctx, "https://en.wikipedia.org/w/api.php?action=query&prop=pageprops&redirects=1&format=json&titles="+url.QueryEscape(page))
	if err != nil {
		return "", err
	}
	if item := wikibaseItemOf(raw); item != "" {
		if data, err := wikiGET(ctx, "https://www.wikidata.org/wiki/Special:EntityData/"+url.PathEscape(item)+".json"); err == nil {
			if u := wikidataOfficialWebsite(data, item); u != "" {
				return u, nil
			}
		}
	}
	ext, err := wikiGET(ctx, "https://en.wikipedia.org/w/api.php?action=parse&prop=externallinks&redirects=1&format=json&page="+url.QueryEscape(page))
	if err != nil {
		return "", err
	}
	links := parseExternallinks(ext)
	if len(links) == 0 {
		return "", nil
	}
	return pickOfficialFromExtlinks(title, links), nil
}

// wikipediaSearchTitles lists the article titles the encyclopedia's search
// returns for the words (the best match first), at most three.
func wikipediaSearchTitles(ctx context.Context, query string) ([]string, error) {
	raw, err := wikiGET(ctx, "https://en.wikipedia.org/w/api.php?action=query&list=search&format=json&srlimit=3&srsearch="+url.QueryEscape(query))
	if err != nil {
		return nil, err
	}
	var doc struct {
		Query struct {
			Search []struct {
				Title string `json:"title"`
			} `json:"search"`
		} `json:"query"`
	}
	if err := json.Unmarshal(raw, &doc); err != nil {
		return nil, nil
	}
	var out []string
	for _, s := range doc.Query.Search {
		if s.Title != "" {
			out = append(out, s.Title)
		}
	}
	return out, nil
}

// wikibaseItemOf reads the Wikidata item id (Q…) of a pageprops answer.
func wikibaseItemOf(raw []byte) string {
	var doc struct {
		Query struct {
			Pages map[string]struct {
				PageProps struct {
					Item string `json:"wikibase_item"`
				} `json:"pageprops"`
			} `json:"pages"`
		} `json:"query"`
	}
	if err := json.Unmarshal(raw, &doc); err != nil {
		return ""
	}
	for _, p := range doc.Query.Pages {
		if p.PageProps.Item != "" {
			return p.PageProps.Item
		}
	}
	return ""
}

// wikidataOfficialWebsite reads the "official website" (P856) statement of a
// Wikidata entity's JSON (preferred rank first).
func wikidataOfficialWebsite(raw []byte, item string) string {
	var doc struct {
		Entities map[string]struct {
			Claims map[string][]struct {
				Rank     string `json:"rank"`
				MainSnak struct {
					DataValue struct {
						Value any `json:"value"`
					} `json:"datavalue"`
				} `json:"mainsnak"`
			} `json:"claims"`
		} `json:"entities"`
	}
	if err := json.Unmarshal(raw, &doc); err != nil {
		return ""
	}
	ent, ok := doc.Entities[item]
	if !ok {
		for _, e := range doc.Entities {
			ent = e
			break
		}
	}
	var fallback string
	for _, c := range ent.Claims["P856"] {
		s, _ := c.MainSnak.DataValue.Value.(string)
		if !strings.HasPrefix(s, "http://") && !strings.HasPrefix(s, "https://") {
			continue
		}
		if c.Rank == "preferred" {
			return s
		}
		if fallback == "" {
			fallback = s
		}
	}
	return fallback
}

// parseExternallinks reads the external links of an action=parse answer.
func parseExternallinks(raw []byte) []string {
	var doc struct {
		Parse struct {
			Externallinks []string `json:"externallinks"`
		} `json:"parse"`
	}
	if err := json.Unmarshal(raw, &doc); err != nil {
		return nil
	}
	return doc.Parse.Externallinks
}

// pickOfficialFromExtlinks picks the official website from an article's
// external links: the domain that carries the article's name (GIMP → gimp.org)
// or, failing that, the commonest non-reference domain.
func pickOfficialFromExtlinks(title string, links []string) string {
	counts := map[string]int{}
	for _, l := range links {
		d := registrableDomain(domainOfURL(l))
		if d == "" || isReferenceDomain(d) {
			continue
		}
		counts[d]++
	}
	if len(counts) == 0 {
		return ""
	}
	name := strings.Map(func(r rune) rune {
		if r >= 'a' && r <= 'z' || r >= '0' && r <= '9' {
			return r
		}
		return -1
	}, strings.ToLower(title))
	best, bestN := "", 0
	for d, n := range counts {
		label := strings.ReplaceAll(strings.SplitN(d, ".", 2)[0], "-", "")
		match := name != "" && label != "" && (label == name || strings.HasPrefix(name, label) || strings.HasPrefix(label, name))
		if !match {
			continue
		}
		if best == "" || n > bestN || (n == bestN && d < best) {
			best, bestN = d, n
		}
	}
	if best != "" {
		return "https://" + best
	}
	// No domain carries the name: the commonest domain named at least twice
	// (one stray link is not the official site).
	for d, n := range counts {
		if n < 2 {
			continue
		}
		if best == "" || n > bestN || (n == bestN && d < best) {
			best, bestN = d, n
		}
	}
	if best == "" {
		return ""
	}
	return "https://" + best
}

// isReferenceDomain reports whether a domain is a reference/wiki/archive site
// (never a program's own official website).
func isReferenceDomain(d string) bool {
	for _, bad := range []string{"wikipedia.org", "wikimedia.org", "wikidata.org", "archive.org", "doi.org", "jstor.org", "google.com", "books.google.com", "youtube.com", "webcitation.org"} {
		if d == bad || strings.HasSuffix(d, "."+bad) {
			return true
		}
	}
	return false
}

// domainOfURL is the host of a URL ("https://www.gimp.org/downloads" →
// "www.gimp.org"), "" when there is none.
func domainOfURL(raw string) string {
	raw = strings.TrimSpace(raw)
	if raw == "" {
		return ""
	}
	if !strings.Contains(raw, "://") {
		raw = "https://" + raw
	}
	u, err := url.Parse(raw)
	if err != nil {
		return ""
	}
	return strings.ToLower(strings.TrimSuffix(u.Hostname(), "."))
}

// registrableDomain is the host's domain ("www.gimp.org" → "gimp.org",
// "a.b.co.uk" → "b.co.uk").
func registrableDomain(host string) string {
	host = strings.ToLower(strings.TrimSpace(host))
	host = strings.TrimPrefix(host, "www.")
	host = strings.Trim(host, ".")
	if host == "" {
		return ""
	}
	parts := strings.Split(host, ".")
	if len(parts) <= 2 {
		return host
	}
	second := parts[len(parts)-2]
	if len(second) == 2 || second == "co" || second == "com" || second == "org" || second == "net" || second == "gov" || second == "ac" || second == "edu" {
		if len(parts) >= 3 {
			return strings.Join(parts[len(parts)-3:], ".")
		}
	}
	return strings.Join(parts[len(parts)-2:], ".")
}

// domainIsOfficial reports whether a candidate domain is the official domain
// (or a subdomain of it): "www.gimp.org" and "download.gimp.org" are gimp.org;
// "gimp-download.com" and "gimp.org.evil.com" are not.
func domainIsOfficial(candidate, official string) bool {
	c := registrableDomain(domainOfURL(candidate))
	o := registrableDomain(domainOfURL(official))
	if c == "" || o == "" {
		return false
	}
	// The registrable domain is the same: a subdomain (www.gimp.org,
	// download.mozilla.org) is the official site too, a lookalike
	// (gimp-download.com, gimp.org.evil.com) is not.
	return c == o
}

// ---- Page links: candidates and the architecture's download -----------------

var domainTokenRe = regexp.MustCompile(`(?i)\b((?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+(?:com|org|net|io|dev|app|info|edu|gov|co|uk|de|fr|nl|se|ch|it|es|ca|au|jp|ru|br|pl|cz|at|be|dk|fi|no|nz|ie|in|me|tv|cc|xyz|pub|site|online|tech))\b`)

// pageLinkDomains reads the domains the page's links and their rows name
// ("https://www.gimp.org/" → gimp.org), for the search results.
func pageLinkDomains(obs *Observation) []string {
	if obs == nil {
		return nil
	}
	var out []string
	seen := map[string]bool{}
	for _, e := range obs.Evidence("web.page.link") {
		hay := e.DetailString("line") + " " + e.DetailString("text") + " " + e.DetailString("word")
		for _, m := range domainTokenRe.FindAllString(hay, -1) {
			d := registrableDomain(strings.ToLower(m))
			if d == "" || seen[d] || isReferenceDomain(d) || isSearchEngineDomain(d) {
				continue
			}
			seen[d] = true
			out = append(out, d)
		}
	}
	return out
}

func isSearchEngineDomain(d string) bool {
	for _, s := range []string{"duckduckgo.com", "google.com", "bing.com", "search.brave.com", "startpage.com", "yandex.com"} {
		if d == s || strings.HasSuffix(d, "."+s) {
			return true
		}
	}
	return false
}

// archKeywords are the words a download page uses for this computer's CPU
// architecture.
func archKeywords(arch string) []string {
	if arch == "" {
		return nil
	}
	switch arch {
	case "amd64":
		return []string{"amd64", "x86_64", "x86-64", "x64", "64-bit", "64bit"}
	case "arm64":
		return []string{"arm64", "aarch64"}
	case "386":
		return []string{"i386", "i686", "x86", "32-bit", "32bit"}
	case "arm":
		return []string{"armhf", "armv7", "armv6"}
	}
	return []string{strings.ToLower(arch)}
}

// downloadLinkScore grades a page link as the installer for this computer:
// linux and the architecture first, a file/extension next, another system's
// build (windows, macos, another architecture) against it.
func downloadLinkScore(line, word, text string, isFile bool, arch string) int {
	hay := strings.ToLower(line + " " + word + " " + text)
	score := 0
	if strings.Contains(hay, "linux") {
		score += 3
	}
	for _, k := range archKeywords(arch) {
		if k != "" && strings.Contains(hay, k) {
			score += 3
			break
		}
	}
	if isFile {
		score += 2
	}
	for _, ext := range []string{".tar.xz", ".tar.gz", ".tar.bz2", ".appimage", ".deb", ".rpm", ".run", ".sh", ".flatpak"} {
		if strings.Contains(hay, ext) {
			score += 2
			break
		}
	}
	if strings.Contains(hay, "download") || strings.Contains(hay, "installer") || strings.Contains(hay, "binaries") {
		score += 1
	}
	fields := strings.Fields(hay)
	other := []string{"windows", "macos", "mac", "dmg", "msi", ".exe", "win64", "win32"}
	switch arch {
	case "amd64":
		other = append(other, "arm64", "aarch64", "armhf", "i386", "i686")
	case "arm64":
		other = append(other, "amd64", "x86_64", "i386", "i686")
	}
	if containsAnyToken(fields, other...) {
		score -= 4
	}
	return score
}

// pickArchDownloadLink picks the page link that downloads the installer for
// this computer (linux + this architecture): the highest-scoring link, and
// only one that actually names linux/the architecture or a package file (a
// bare "download" button is not it — pickGenericDownloadLink is for that).
func pickArchDownloadLink(evs []*Evidence, arch string) *Evidence {
	var best *Evidence
	bestScore := 0
	for _, e := range evs {
		s := downloadLinkScore(e.DetailString("line"), e.DetailString("word"), e.DetailString("text"), e.DetailBool("file"), arch)
		if s > bestScore {
			bestScore, best = s, e
		}
	}
	if bestScore < 4 {
		return nil
	}
	return best
}

// pickGenericDownloadLink picks a "download" link on the page (the button
// that opens the downloads page) when no architecture-specific link is shown.
func pickGenericDownloadLink(evs []*Evidence) *Evidence {
	var best *Evidence
	bestScore := 0
	for _, e := range evs {
		s := downloadLinkScore(e.DetailString("line"), e.DetailString("word"), e.DetailString("text"), e.DetailBool("file"), "")
		if s > bestScore {
			bestScore, best = s, e
		}
	}
	if bestScore < 1 {
		return nil
	}
	return best
}
