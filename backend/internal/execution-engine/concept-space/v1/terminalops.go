package conceptspace

import (
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"strconv"
	"strings"
)

// ---- More shell jobs: counting occurrences, archives, folder sizes ---------
//
// The GNU tools a person reaches for at a prompt:
//   - "how many times does each host appear in hosts.txt" → sort | uniq -c
//   - "extract the archive /root/x.tar.gz into /root/dst" → tar -xzf … -C …
//   - "list the contents of the archive /root/x.tar.gz" → tar -tzf … (or unzip -Z1)
//   - "how much disk space does /root/office use?" → du -sh /root/office

// reExtractVerb matches the verb of unpacking an archive (not the noun
// "archive" of a request that asks for something else with it).
var reExtractVerb = regexp.MustCompile(`(?i)\b(?:extract|unpack|untar|unzip|decompress|unarchive)\b`)

// reUniqCount matches a request to count how often each line (or value)
// appears in a file: "how many times does each host appear in …", "count
// how many times each line occurs in …", "sort and count duplicates in …".
var reUniqCount = regexp.MustCompile(`(?i)\b(?:how\s+many\s+times|times\s+each|each\s+\w+\s+appear|count\s+each|each\s+line|duplicates?|unique\s+lines|uniq|most\s+(?:frequent|common)|frequency)\b`)

// uniqCountOp turns "how many times does each host appear in F" into
// `sort F | uniq -c`: every distinct line of the file with how often it is in
// it.
func uniqCountOp(req string, paths []string) (*shellOp, string) {
	low := strings.ToLower(req)
	if !reUniqCount.MatchString(low) {
		return nil, ""
	}
	if len(paths) == 0 {
		return nil, ""
	}
	p := paths[len(paths)-1]
	target := expandPath(p)
	if !hostExists(p) {
		return nil, fmt.Sprintf("the file %s is not there to count in", p)
	}
	if hostDir(p) {
		return nil, ""
	}
	cmd := fmt.Sprintf("sort -- %s | uniq -c", shellQuote(target))
	return &shellOp{
		cmd: cmd, what: fmt.Sprintf("counting how many times each line appears in %s", p), readOut: true,
		message: func(out string) string {
			counts := parseUniqCounts(out)
			if len(counts) == 0 {
				return fmt.Sprintf("%s has no lines to count", p)
			}
			return fmt.Sprintf("in %s each line and how many times it appears: %s", p, strings.Join(counts, ", "))
		},
	}, ""
}

// parseUniqCounts turns `uniq -c` output ("      3 server1") into
// "server1 (3)" items, most frequent first as printed.
func parseUniqCounts(out string) []string {
	var items []string
	for _, ln := range strings.Split(out, "\n") {
		ln = strings.TrimSpace(ln)
		if ln == "" {
			continue
		}
		i := strings.IndexAny(ln, " \t")
		if i < 0 {
			continue
		}
		n, err := strconv.Atoi(strings.TrimSpace(ln[:i]))
		if err != nil {
			continue
		}
		val := strings.TrimSpace(ln[i:])
		if val == "" {
			continue
		}
		items = append(items, fmt.Sprintf("%s (%d)", val, n))
	}
	return items
}

// isArchiveFile reports whether a path names a tar (possibly compressed) or
// zip archive by its suffix.
func isArchiveFile(path string) bool {
	l := strings.ToLower(path)
	for _, suf := range []string{".zip", ".jar", ".tar", ".tar.gz", ".tgz", ".tar.bz2", ".tbz2", ".tar.xz", ".txz", ".tar.zst", ".7z", ".rar", ".deb", ".gz", ".xz", ".bz2"} {
		if strings.HasSuffix(l, suf) {
			return true
		}
	}
	return false
}

// archiveListCmd lists an archive's entries: tar's own listing or unzip's.
func archiveListCmd(target string) string {
	l := strings.ToLower(target)
	q := shellQuote(target)
	switch {
	case strings.HasSuffix(l, ".zip") || strings.HasSuffix(l, ".jar"):
		return "unzip -Z1 " + q + " 2>/dev/null || unzip -l " + q
	case strings.HasSuffix(l, ".tar.gz") || strings.HasSuffix(l, ".tgz"):
		return "tar -tzf " + q
	case strings.HasSuffix(l, ".tar.bz2") || strings.HasSuffix(l, ".tbz2"):
		return "tar -tjf " + q
	case strings.HasSuffix(l, ".tar.xz") || strings.HasSuffix(l, ".txz"):
		return "tar -tJf " + q
	default:
		return "tar -tf " + q
	}
}

// archiveListOp reads the entries of an archive instead of its bytes: a
// tar/zip is not text, so "list the contents of /root/x.tar.gz" runs tar -t
// (or unzip) and names what is inside.
func archiveListOp(low, p, target string) (*shellOp, string) {
	if !isArchiveFile(target) {
		return nil, ""
	}
	wantsList := strings.Contains(low, "list") || strings.Contains(low, "contents") || strings.Contains(low, "content") ||
		strings.Contains(low, "entries") || strings.Contains(low, "inside") || strings.Contains(low, "files in") ||
		strings.Contains(low, "what is in") || strings.Contains(low, "archive")
	if !wantsList {
		return nil, ""
	}
	cmd := archiveListCmd(target)
	return &shellOp{
		cmd: cmd, what: fmt.Sprintf("listing the archive %s", p), readOut: true,
		message: func(out string) string {
			var names []string
			for _, ln := range strings.Split(out, "\n") {
				ln = strings.TrimSpace(ln)
				if ln == "" || strings.HasPrefix(ln, "Archive:") || strings.HasPrefix(ln, "Length ") || strings.HasPrefix(ln, "---------") || strings.HasSuffix(ln, "files") {
					continue
				}
				names = append(names, ln)
			}
			if len(names) == 0 {
				return fmt.Sprintf("the archive %s has no entries", p)
			}
			return fmt.Sprintf("the archive %s contains: %s", p, strings.Join(names, ", "))
		},
	}, ""
}

// extractOp unpacks a named archive into a folder ("extract the archive
// /root/x.tar.gz into /root/dst"): tar -xf / unzip -d typed in the terminal,
// and the files appearing in the folder is the proof. A request that names
// no path ("unpack the downloaded archive") is left to the artifact step.
func extractOp(req, low string, paths []string) (*shellOp, string) {
	if !reExtractVerb.MatchString(low) {
		return nil, ""
	}
	if len(paths) == 0 {
		return nil, ""
	}
	// A folder named as the place to unpack into ("extract the downloaded
	// zip to /root/out") is the destination, not the archive: the archive is
	// named by state ("downloaded") and the artifact step unpacks it there.
	if len(paths) == 1 && hostDir(paths[0]) && (strings.Contains(low, " to ") || strings.Contains(low, " into ")) {
		return nil, ""
	}
	src := paths[0]
	if !hostExists(src) {
		return nil, fmt.Sprintf("the archive %s is not there to extract", src)
	}
	if hostDir(src) {
		return nil, fmt.Sprintf("%s is a folder, not an archive: nothing to extract", src)
	}
	if !isArchiveFile(src) {
		return nil, fmt.Sprintf("%s is not an archive (not a tar or a zip): nothing to extract", src)
	}
	dst := filepath.Dir(expandPath(src))
	if len(paths) >= 2 {
		dst = expandPath(paths[len(paths)-1])
		if st, err := os.Stat(dst); err != nil || !st.IsDir() {
			return nil, fmt.Sprintf("the folder %s is not there to extract into", dst)
		}
	} else if archiveTopDir(expandPath(src)) == "" {
		// No destination named: a tarball carrying its own top folder
		// unpacks next to the archive into it; loose files (a zip, a .deb)
		// go into a folder named after the archive.
		dst = filepath.Join(dst, archiveStem(filepath.Base(expandPath(src))))
	}
	before := dirEntries(dst)
	cmd, why := archiveUnpackLine(expandPath(src), dst)
	if cmd == "" {
		if why == "" {
			why = "no tool to unpack it is installed"
		}
		return nil, fmt.Sprintf("%s cannot be unpacked: %s", src, why)
	}
	srcName := src
	if !filepath.IsAbs(srcName) && !strings.HasPrefix(srcName, "~") {
		srcName = dst + "/" + filepath.Base(src)
	}
	return &shellOp{
		cmd: cmd, what: fmt.Sprintf("extracting %s into %s", srcName, dst), readOut: true,
		check: func() bool {
			now := dirEntries(dst)
			for k := range now {
				if !before[k] {
					return true
				}
			}
			return false
		},
		message: func(out string) string {
			now := dirEntries(dst)
			var added []string
			for k := range now {
				if !before[k] {
					added = append(added, k)
				}
			}
			if len(added) == 0 {
				added = expectedNames(dst, false)
			}
			if len(added) == 0 {
				return fmt.Sprintf("extracted %s into %s (the folder is still empty)", srcName, dst)
			}
			return fmt.Sprintf("extracted %s into %s: %s is there now (%s)", srcName, dst, strings.Join(added, ", "), dst)
		},
	}, ""
}

// duQuestionOp answers "how much disk space does FOLDER use?" (du -sh) —
// the folder's own size, not the whole disk's free space (df): the df answer
// is for "how much disk space is free?".
func duQuestionOp(low string, paths []string) *shellOp {
	if len(paths) == 0 {
		return nil
	}
	asksUsage := strings.Contains(low, "use") || strings.Contains(low, "uses") || strings.Contains(low, "taking") ||
		strings.Contains(low, "takes") || strings.Contains(low, "how big") || strings.Contains(low, "size of") ||
		strings.Contains(low, "how large")
	if !asksUsage {
		return nil
	}
	aboutDisk := strings.Contains(low, "disk") || strings.Contains(low, "space") || strings.Contains(low, "storage") ||
		strings.Contains(low, "how big") || strings.Contains(low, "size") || strings.Contains(low, "how large")
	if !aboutDisk {
		return nil
	}
	p := paths[len(paths)-1]
	if !hostExists(p) {
		return nil
	}
	target := expandPath(p)
	return &shellOp{
		cmd: fmt.Sprintf("du -sh -- %s", shellQuote(target)), what: fmt.Sprintf("asking how much disk space %s uses", p), readOut: true,
		message: func(out string) string {
			line := firstLine(out)
			size := line
			if i := strings.IndexAny(line, " \t"); i > 0 {
				size = strings.TrimSpace(line[:i])
			}
			if size == "" {
				return fmt.Sprintf("%s does not use any disk space (du printed nothing)", p)
			}
			return fmt.Sprintf("%s uses %s on disk", p, size)
		},
	}
}
