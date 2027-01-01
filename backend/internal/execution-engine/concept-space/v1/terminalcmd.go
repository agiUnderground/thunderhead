package conceptspace

import (
	"context"
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// ---- Commands and file operations done at the terminal's prompt -----------
//
// A person's request about files is done in the terminal that is open (or one
// opened for it): the command line is typed at its prompt, run, and what it
// was for is checked — the file on disk, the text it printed. An explicit
// command the user names ("run the command echo hello > /root/greeting.txt",
// "run /root/hello.sh") is typed exactly as given; a file operation asked in
// words (rename, move, copy, delete, count, find, read a file, disk space,
// pwd, compress, write text into a file, mkdir/cd on a written-out path) is
// turned into the command a person would type.

// shellOp is one job for the terminal: the command line to type, what it is
// doing (for the timeline), the check that proves the effect on disk, and
// whether what it printed is the answer to report.
type shellOp struct {
	cmd     string
	what    string
	check   func() bool // nil: the exit status is the proof
	readOut bool        // the command's output is the answer
	message func(out string) string
	after   func() // what is remembered once the command worked (e.g. the shell's folder)
}

// terminalCommandStep runs a request that names a shell command line or a
// file operation done with one. It reports whether the request was such a
// job (false: the usual ways, the file manager's or a program's).
var reCmdFilesCount = regexp.MustCompile(`\b([a-z0-9]+)\s+files?\b`)

func (r *Runner) terminalCommandStep(ctx context.Context, res *Resolution) (bool, error) {
	req := strings.TrimSpace(r.deps.Request)
	if req == "" {
		return false, nil
	}
	// Without the window manager's window list there is no terminal to type
	// into (a synthetic screen, a bare test): the local ways (find on the
	// computer, the editor step, ...) are what is left.
	if r.deps.Windows == nil {
		return false, nil
	}
	// A script file the user named to run ("run /root/hello.sh") and text to
	// write into a file ("write the text X into /root/f") carry their own
	// parameters from the resolution: the editor/script step runs them
	// through the interpreter its #! line names and writes/reads the file.
	if res != nil && res.Params != nil {
		if _, ok := res.Params["script"]; ok {
			return false, nil
		}
		if wt, _ := res.Params["writeText"].(bool); wt {
			return false, nil
		}
	}
	// "type ls in the terminal": the terminal's own act.type is handled by the
	// folder step (typed at the prompt, run when it is a command).
	if res != nil && res.ActionID == "act.type" &&
		(isTerminalConcept(r.s.graph, res.ActOn) || isTerminalConcept(r.s.graph, res.ConceptID)) {
		return false, nil
	}
	// "go to /etc in terminal": the folder step's own cd (checked with pwd
	// and seen on the prompt line). A request that names a shell job of its
	// own — "count the lines in /root/x.txt" when the file is missing fell
	// back to the open terminal window's own way (go to folder) — is that
	// job, not a cd.
	if res != nil && res.ActionID == "act.cd" {
		if !reGoToFolder.MatchString(strings.ToLower(req)) {
			if op, why := r.shellOpForRequest(req); op != nil || why != "" {
				if op == nil {
					return true, r.fail(ctx, why)
				}
				return true, r.runShellOp(ctx, op)
			}
		}
		return false, nil
	}
	// The user named the command line itself: typed as given, run, checked.
	if cmd := explicitShellCommand(req); cmd != "" {
		return true, r.runExplicitShellCommand(ctx, cmd)
	}
	// A file-system job a person does at a shell prompt ("find all .txt files
	// in /root/docs", "count the lines in F", "extract the archive X"): the
	// known job is matched first — its words may open with a program name
	// ("find", "sort") that is only the verb of the request.
	op, why := r.shellOpForRequest(req)
	if op != nil || why != "" {
		if op == nil {
			return true, r.fail(ctx, why)
		}
		return true, r.runShellOp(ctx, op)
	}
	// A program used as a verb in a terminal clause ("ping 9.9.9.9", "grep
	// asdf", "git status"): the command with its arguments is typed into the
	// terminal and run there.
	if cmd := verbCommandLine(req); cmd != "" {
		return true, r.runVerbCommand(ctx, cmd)
	}
	return false, nil
}

// runExplicitShellCommand types a command line the user named into the
// visible terminal and runs it: the exit status (and the file a redirection
// names) is what says it worked.
func (r *Runner) runExplicitShellCommand(ctx context.Context, cmd string) error {
	what := fmt.Sprintf("running %s", cmd)
	// "echo hello > /root/greeting.txt" names the file it should leave
	// behind: that file on disk is checked after the command ends.
	target := redirectTarget(cmd)
	var check func() bool
	if target != "" {
		p := expandPath(target)
		check = func() bool { _, err := os.Stat(p); return err == nil }
	}
	// The command line is typed exactly as the user named it — the person
	// sees the command and Enter, nothing else — and what it printed is read
	// off the terminal afterwards.
	ran, out, err := r.runVisiblePlain(ctx, cmd, what, check, true)
	if !ran {
		return r.fail(ctx, fmt.Sprintf("no terminal window could be opened to %s", what))
	}
	if err != nil {
		return r.fail(ctx, err.Error())
	}
	msg := fmt.Sprintf("ran %s in the terminal", cmd)
	if target != "" {
		msg += fmt.Sprintf("; %s is there", target)
	}
	// What the command printed is read off the terminal; a command that only
	// reads a fact of this computer (uname, whoami, hostname, ls, cat, df …)
	// prints the same here as in the terminal, and that exact text is what is
	// reported when the screen reading is noisy (the letter reader can
	// misread a glyph: the command ran in the terminal, its output is known).
	outText := strings.TrimSpace(out)
	if h := r.readOnlyCommandOutput(ctx, cmd); h != "" {
		outText = h
	}
	if s := strings.TrimSpace(outText); s != "" {
		msg += ": " + oneLine(s)
	}
	return r.finish(executionengine.StatusCompleted, msg)
}

// readOnlyCommandOutput returns what a command that only reads a fact of the
// computer prints, run on this computer: "" for a command that changes
// anything (a redirection, a pipe, a script — never run twice) or is not a
// known reader.
func (r *Runner) readOnlyCommandOutput(ctx context.Context, cmd string) string {
	c := strings.TrimSpace(cmd)
	if c == "" || strings.ContainsAny(c, ">|<;&$`\n") {
		return ""
	}
	fields := strings.Fields(c)
	word := fields[0]
	switch word {
	case "uname", "whoami", "hostname", "date", "pwd", "id", "ls", "cat", "df", "free", "uptime", "nproc", "lscpu", "arch", "echo":
	default:
		return ""
	}
	if r.raw == nil {
		return ""
	}
	rd, ok := r.raw.(interface {
		Read(ctx context.Context, command string) (string, error)
	})
	if !ok {
		return ""
	}
	out, err := rd.Read(ctx, c)
	if err != nil {
		return ""
	}
	return strings.TrimSpace(out)
}

// runShellOp runs one shell operation in the visible terminal.
func (r *Runner) runShellOp(ctx context.Context, op *shellOp) error {
	out, err := r.terminalRunCommand(ctx, op.cmd, op.what, op.check, op.readOut)
	if err != nil {
		return r.fail(ctx, err.Error())
	}
	msg := op.what
	if op.message != nil {
		msg = op.message(out)
	}
	if op.after != nil {
		op.after()
	}
	return r.finish(executionengine.StatusCompleted, msg)
}

// terminalRunCommand types a command line into the visible terminal, runs it
// and waits for its exit status (the marker the shell writes). When the
// output is the answer (cat, find, wc, grep, pwd, df) the output is shown in
// the terminal and kept in a small file to read back; the status kept is the
// command's own, not the cat's.
func (r *Runner) terminalRunCommand(ctx context.Context, cmd, what string, check func() bool, readOut bool) (string, error) {
	outFile := ""
	line := cmd
	if readOut {
		outFile = tempPath(".to-")
		defer os.Remove(outFile)
		// The path is typed once (into $o) and the redirect and the cat both
		// use it: a long line is what the keyboard can get wrong.
		line = fmt.Sprintf("o=%s; { %s; } > $o 2>&1; r=$?; cat $o; (exit $r)", outFile, cmd)
	}
	r.event("act", "desktop.terminal", "x11.windows", fmt.Sprintf("%s in the terminal: %s", what, cmd))
	r.subtask(3, fmt.Sprintf("%s: %s (typed in the terminal)", what, cmd), true, nil)
	done := check
	if readOut {
		done = func() bool {
			if check != nil && !check() {
				return false
			}
			_, err := os.Stat(outFile)
			return err == nil
		}
	}
	ran, err := r.runVisible(ctx, line, what, done)
	if !ran {
		return "", fmt.Errorf("no terminal window could be opened to %s", what)
	}
	var out string
	if readOut && outFile != "" {
		if b, rerr := os.ReadFile(outFile); rerr == nil {
			out = strings.TrimRight(string(b), "\r\n")
		}
	}
	return out, err
}

// ---- The command line the user named ---------------------------------------

var (
	// "run the command echo hello > /root/x", "execute the command ls",
	// "type the command ls in the terminal".
	reExplicitCmd = regexp.MustCompile(`(?i)^\s*(?:please\s+|can you\s+|could you\s+|would you\s+)?(?:run|execute|type|enter)\s+(?:the\s+|this\s+|a\s+)?(?:shell\s+)?(?:command|cmd|command\s+line|line)\s*:?\s*(.+?)\s*$`)
	// "run /root/hello.sh", "execute ls -la", "run echo hi > /tmp/x".
	reRunVerb = regexp.MustCompile(`(?i)^\s*(?:please\s+|can you\s+|could you\s+|would you\s+)?(?:run|execute|type)\s+(.+?)\s*$`)
	// The place a command is typed hangs at the end of the request and is
	// not part of the command: "… in the terminal", "… and press enter".
	reTerminalSuffix = regexp.MustCompile(`(?i)[\s,]+(?:in|into|at|on)\s+(?:the\s+|a\s+)?(?:terminal|console|shell|xterm)(?:\s+window)?\s*$`)
	reEnterSuffix    = regexp.MustCompile(`(?i)[\s,]+and\s+(?:then\s+)?(?:press|hit|type)\s+enter\s*$`)
	rePleaseSuffix   = regexp.MustCompile(`(?i)[\s,]+(?:for me|please)\s*$`)
)

// shellCommandWords are the standard shell commands a request may name
// without saying "command" ("execute ls -la", "run pwd"): a line starting
// with one is a command line, not a sentence about an app.
var shellCommandWords = map[string]bool{
	"echo": true, "ls": true, "cat": true, "pwd": true, "cd": true, "mkdir": true,
	"touch": true, "cp": true, "mv": true, "rm": true, "grep": true, "find": true,
	"wc": true, "df": true, "du": true, "tar": true, "head": true, "tail": true,
	"printf": true, "date": true, "whoami": true, "uname": true, "uptime": true,
	"ps": true, "free": true, "chmod": true, "chown": true, "ln": true, "stat": true,
	"file": true, "sort": true, "uniq": true, "cut": true, "awk": true, "sed": true,
	"python3": true, "python": true, "bash": true, "sh": true, "sleep": true,
	"clear": true, "exit": true, "xdg-open": true, "curl": true, "wget": true,
}

// shellVerbPrograms are programs and shell commands a request uses as a verb
// in a terminal clause ("ping 9.9.9.9", "grep asdf", "kill 1234", "df -h"):
// the clause runs that command with its arguments in the terminal.
var shellVerbPrograms = map[string]bool{
	"ping": true, "ping6": true, "traceroute": true, "tracepath": true, "mtr": true, "dig": true, "nslookup": true, "host": true, "whois": true,
	"grep": true, "egrep": true, "fgrep": true, "rg": true, "sed": true, "awk": true, "sort": true, "uniq": true, "wc": true, "head": true, "tail": true, "less": true, "more": true, "xargs": true,
	"curl": true, "wget": true, "aria2c": true, "ssh": true, "scp": true, "sftp": true, "rsync": true, "nc": true, "ncat": true, "socat": true, "tcpdump": true, "nmap": true,
	"kill": true, "pkill": true, "killall": true, "ps": true, "top": true, "htop": true, "df": true, "du": true, "free": true, "uptime": true, "uname": true, "whoami": true, "id": true, "date": true,
	"mount": true, "umount": true, "lsblk": true, "blkid": true, "ip": true, "ifconfig": true, "netstat": true, "ss": true, "iptables": true, "ufw": true,
	"git": true, "docker": true, "podman": true, "make": true, "cmake": true, "gcc": true, "python3": true, "python": true, "node": true, "npm": true, "pip": true, "pip3": true, "cargo": true,
	"apt": true, "apt-get": true, "apt-cache": true, "dpkg": true, "systemctl": true, "journalctl": true, "dmesg": true, "service": true, "loginctl": true, "xrandr": true, "xdotool": true, "wmctrl": true,
	"tar": true, "zip": true, "unzip": true, "gzip": true, "7z": true, "dd": true, "sync": true, "stat": true, "file": true, "find": true, "locate": true, "tree": true, "man": true, "which": true, "whereis": true,
	"echo": true, "cat": true, "ls": true, "cd": true, "pwd": true, "mkdir": true, "rm": true, "cp": true, "mv": true, "ln": true, "chmod": true, "chown": true, "touch": true, "sh": true, "bash": true, "zsh": true,
}

// verbCommandLine returns the command line a terminal clause opens with a
// program used as a verb ("ping 9.9.9.9", "grep asdf", "git status"), "" when
// the clause does not.
func verbCommandLine(text string) string {
	t := strings.TrimSpace(text)
	// A question ("which tab is active?", "which window is active?") is not
	// a command, even when it opens with a word that is also a program
	// ("which").
	if isQuestionClause(text) {
		return ""
	}
	t = strings.TrimSpace(reTerminalSuffix.ReplaceAllString(t, ""))
	t = strings.TrimSpace(rePleaseSuffix.ReplaceAllString(t, ""))
	f := strings.Fields(t)
	if len(f) == 0 {
		return ""
	}
	w := strings.ToLower(strings.Trim(f[0], "\"'"))
	if !shellVerbPrograms[w] {
		return ""
	}
	// "find and replace draft with final", "replace all occurrences of X
	// with Y": that is the text editor's own Find and Replace, never the
	// `find` program with "and replace draft with final" as its arguments
	// (typed at a terminal prompt it found nothing and the file was left
	// unchanged — the editor is where the request belongs).
	if _, _, ok := findReplaceRequest(t); ok {
		return ""
	}
	// "unzip it", "unpack the downloaded archive", "extract the archive": an
	// unpacking request with no archive named on the command line is the
	// archive step's job (it finds the archive in Downloads and runs the
	// right tool with the right destination) — never a literal "unzip it"
	// typed at the prompt.
	if w == "unzip" || w == "tar" || w == "gzip" || w == "7z" {
		lowT := strings.ToLower(t)
		hasTarget := strings.ContainsAny(t, "/~") || strings.Contains(lowT, ".zip") || strings.Contains(lowT, ".tar") ||
			strings.Contains(lowT, ".gz") || strings.Contains(lowT, ".tgz") || strings.Contains(lowT, ".xz") ||
			strings.Contains(lowT, ".bz2") || strings.Contains(lowT, ".deb") || strings.Contains(lowT, ".7z")
		if !hasTarget {
			return ""
		}
	}
	line := cleanCommandLine(t)
	// ping without a count never ends: four packets, the way a person pings
	// an address to see if it answers.
	if (w == "ping" || w == "ping6") && !strings.Contains(" "+line+" ", " -c ") {
		if fs := strings.Fields(line); len(fs) >= 2 {
			line = fs[0] + " -c 4 " + strings.Join(fs[1:], " ")
		}
	}
	return line
}

// verbNeedsInterrupt reports whether a verb command waits on input forever
// (grep with no file, cat with no file): it is shown running and then
// interrupted with Ctrl+C, as a person does.
func verbNeedsInterrupt(cmd string) bool {
	f := strings.Fields(cmd)
	if len(f) == 0 {
		return false
	}
	switch strings.ToLower(f[0]) {
	case "grep", "egrep", "fgrep", "rg":
		n := 0
		for _, a := range f[1:] {
			if !strings.HasPrefix(a, "-") {
				n++
			}
		}
		return n < 2
	case "cat", "sort", "uniq", "wc", "head", "tail", "sed", "awk":
		for _, a := range f[1:] {
			if strings.Contains(a, "/") || strings.HasPrefix(a, "~") || strings.HasPrefix(a, ".") {
				return false
			}
		}
		return true
	}
	return false
}

// runVerbCommand types a program used as a verb ("ping 9.9.9.9", "grep asdf")
// into a visible terminal and runs it there, bounded (a command waiting on
// input is interrupted with Ctrl+C after its output shows).
func (r *Runner) runVerbCommand(ctx context.Context, cmd string) error {
	what := "running " + cmd
	term := r.shellTerminal(ctx)
	if term == nil {
		for _, w := range r.terminalWindows(ctx) {
			ww := w
			r.raiseTerminal(ctx, &ww)
			if t := r.shellTerminal(ctx); t != nil {
				term = t
				break
			}
		}
	}
	if term == nil {
		r.recoverDeadTerminals(ctx)
		if !r.openTerminal(ctx) {
			return r.fail(ctx, fmt.Sprintf("no terminal window could be opened to %s", what))
		}
		term = r.shellTerminal(ctx)
		if term == nil {
			return r.fail(ctx, fmt.Sprintf("no terminal window could be opened to %s", what))
		}
		r.termOwned = true
	}
	if cur := r.raiseTerminal(ctx, term); cur != nil {
		term = cur
	}
	tr := term.rect()
	r.event("act", "desktop.terminal", "x11.windows", fmt.Sprintf("%s in the terminal: %s", what, cmd))
	r.subtask(3, fmt.Sprintf("%s: %s (typed in the terminal)", what, cmd), true, nil)
	tx, ty := tr.X0+tr.W()/2, tr.Y1-max(24, tr.H()/10)
	_ = r.deps.Actuator.Click(ctx, tx, ty)
	sleepCtx(ctx, 200*time.Millisecond)
	before := r.observe(ctx, false)
	sleepCtx(ctx, 150*time.Millisecond)
	if err := r.deps.Actuator.TypeText(ctx, " "+cmd); err != nil {
		return r.fail(ctx, fmt.Sprintf("could not type %s into the terminal: %v", cmd, err))
	}
	if err := r.deps.Actuator.TapKey(ctx, "enter", nil); err != nil {
		return r.fail(ctx, fmt.Sprintf("could not press Enter for %s: %v", cmd, err))
	}
	interactive := verbNeedsInterrupt(cmd)
	echoed := false
	sawChange := false
	deadline := time.Now().Add(scaledDur(4500 * time.Millisecond))
	wait := time.Now()
	for time.Now().Before(deadline) && ctx.Err() == nil {
		sleepCtx(ctx, 250*time.Millisecond)
		obs := r.observe(ctx, false)
		if obs == nil {
			break
		}
		if before != nil && regionDiffRatio(obs, before, tr) > 0.0005 {
			sawChange = true
		}
		lines, promptBack, ech, _ := terminalCommandResult(obs, term, cmd)
		if ech || strings.Contains(compactForMatch(strings.Join(lines, " ")), compactForMatch(strings.Fields(cmd)[0])) {
			echoed = true
		}
		if !interactive && promptBack && time.Since(wait) > 700*time.Millisecond {
			break
		}
		if interactive && time.Since(wait) > 2500*time.Millisecond {
			break
		}
	}
	if interactive {
		_ = r.deps.Actuator.TapKey(ctx, "c", []string{"ctrl"})
		sleepCtx(ctx, 500*time.Millisecond)
	}
	if !echoed && !sawChange {
		return r.fail(ctx, fmt.Sprintf("%s did not appear in the terminal (the typing went elsewhere)", what))
	}
	out := ""
	if obs := r.observe(ctx, false); obs != nil {
		lines, _, _, _ := terminalCommandResult(obs, term, cmd)
		out = oneLine(strings.Join(lines, " "))
	}
	msg := fmt.Sprintf("ran %s in the terminal", cmd)
	if interactive {
		msg += " (interrupted with Ctrl+C: it waits on input)"
	}
	if out != "" {
		msg += ": " + out
	}
	return r.finish(executionengine.StatusCompleted, msg)
}

// explicitShellCommand returns the command line a request names for the
// terminal, "" when it names none. What follows the verb must read as a
// command line: the request says "command", or it starts with a path or a
// shell command, or it uses shell syntax (a pipe, a redirection, &&).
func explicitShellCommand(text string) string {
	t := strings.TrimSpace(text)
	if m := reExplicitCmd.FindStringSubmatch(t); m != nil {
		if cmd := cleanCommandLine(m[1]); cmd != "" {
			return cmd
		}
	}
	m := reRunVerb.FindStringSubmatch(t)
	if m == nil {
		return ""
	}
	rest := cleanCommandLine(m[1])
	if rest == "" || !looksLikeCommandLine(rest) {
		return ""
	}
	return rest
}

// cleanCommandLine strips the place and the politeness a command line is
// wrapped in ("… in the terminal", "… and press enter", trailing punctuation)
// without touching the line itself.
func cleanCommandLine(s string) string {
	s = strings.TrimSpace(s)
	for {
		prev := s
		s = strings.TrimSpace(reEnterSuffix.ReplaceAllString(s, ""))
		s = strings.TrimSpace(reTerminalSuffix.ReplaceAllString(s, ""))
		s = strings.TrimSpace(rePleaseSuffix.ReplaceAllString(s, ""))
		if s == prev {
			break
		}
	}
	s = strings.TrimSpace(strings.Trim(s, `"'`))
	s = strings.TrimRight(s, ".")
	return strings.TrimSpace(s)
}

// looksLikeCommandLine reports whether a phrase reads as a shell command
// line and not as a sentence about a program ("run the browser").
func looksLikeCommandLine(s string) bool {
	f := strings.Fields(s)
	if len(f) == 0 {
		return false
	}
	if strings.ContainsAny(s, ">|<&;$`") {
		return true
	}
	if _, ok := pathToken(f[0]); ok {
		return true
	}
	word := strings.Trim(f[0], "\"'")
	return shellCommandWords[word]
}

// redirectTarget returns the file a command line redirects into ("echo hi >
// /root/x" → "/root/x"), "" when it redirects nowhere.
var reRedirect = regexp.MustCompile(`(?:^|[^>])>>?\s*([^\s&|;]+)`)

func redirectTarget(cmd string) string {
	m := reRedirect.FindStringSubmatch(cmd)
	if m == nil {
		return ""
	}
	p := strings.Trim(m[1], `"'`)
	if p == "" || strings.HasPrefix(p, "&") || strings.HasPrefix(p, ">") {
		return ""
	}
	if pp, ok := pathToken(p); ok {
		return pp
	}
	return ""
}

// ---- A file operation asked in words ---------------------------------------

// shellOpForRequest turns a file-system request into the shell command a
// person would type for it. It returns (nil, "") when the request is not such
// a job (or is the file manager's: a name without a path when no terminal is
// the context), and (nil, why) when the request asks for something that
// cannot be done (its file is not there).
func (r *Runner) shellOpForRequest(req string) (*shellOp, string) {
	low := strings.ToLower(req)
	paths := pathsIn(req)

	// Questions about the shell itself: where it is, how full the disk is,
	// how much space a folder takes (du).
	if op := duQuestionOp(low, paths); op != nil {
		return op, ""
	}
	if op := shellQuestionOp(low); op != nil {
		return op, ""
	}

	// The terminal is the context when the task opened one, the request names
	// one, or the path is written out in full (a person does that with a
	// command, not by clicking through folders).
	termCtx := r.terminalFS()
	if !termCtx {
		for _, p := range paths {
			if strings.HasPrefix(p, "/") || strings.HasPrefix(p, "~") {
				termCtx = true
				break
			}
		}
	}
	if !termCtx {
		return nil, ""
	}

	// Reading a file's contents (cat).
	if op, why := readFileOp(low, paths); op != nil || why != "" {
		return op, why
	}
	// rename / move / copy: two paths ("rename the file A to B").
	if op, why := transferOp(req, paths); op != nil || why != "" {
		return op, why
	}
	// delete ("delete the file /root/junk.txt", "delete the folder X and
	// everything in it").
	if op, why := deleteOp(req, paths); op != nil || why != "" {
		return op, why
	}
	// how many times each line appears in a file ("sort | uniq -c").
	if op, why := uniqCountOp(req, paths); op != nil || why != "" {
		return op, why
	}
	// count ("count the .txt files in /root/samples", "count the lines in F").
	if op, why := countOp(req, paths); op != nil || why != "" {
		return op, why
	}
	// search / find ("find all .txt files in /root/docs", "search for
	// banana in /root/fruits.txt").
	if op, why := findOp(req, paths); op != nil || why != "" {
		return op, why
	}
	// extract an archive ("extract the archive /root/x.tar.gz into /root/dst").
	if op, why := extractOp(req, low, paths); op != nil || why != "" {
		return op, why
	}
	// compress ("compress the folder X into Y").
	if op, why := compressOp(low, paths); op != nil || why != "" {
		return op, why
	}
	// write text into a file ("write the text hello world into /root/hello.txt").
	if op, why := writeTextOp(req, low, paths); op != nil || why != "" {
		return op, why
	}
	// make a folder by its path ("create the folder /root/nest/a/b/c").
	if op, why := mkdirPathOp(req, paths); op != nil || why != "" {
		return op, why
	}
	// go to a folder ("go to /root/samples"): only when the terminal is the
	// context (the file manager's own go-to keeps its verified navigation).
	if r.terminalFS() {
		if op, why := r.cdOp(low, paths); op != nil || why != "" {
			return op, why
		}
	}
	return nil, ""
}

// ---- Questions about the shell ---------------------------------------------

func shellQuestionOp(low string) *shellOp {
	switch {
	case strings.Contains(low, "disk space") || strings.Contains(low, "disk free") || strings.Contains(low, "free space") ||
		strings.Contains(low, "free disk") || strings.Contains(low, "space is free") || strings.Contains(low, "how much space"):
		return &shellOp{
			cmd: "df -h /", what: "asking how much disk space is free", readOut: true,
			message: func(out string) string { return "disk space free: " + oneLine(out) },
		}
	case strings.Contains(low, "current directory") || strings.Contains(low, "current folder") ||
		strings.Contains(low, "working directory") || strings.Contains(low, "working folder") ||
		strings.Contains(low, "where am i") || strings.TrimSpace(low) == "pwd" || strings.Contains(low, "print working"):
		return &shellOp{
			cmd: "pwd", what: "asking the terminal where it is", readOut: true,
			message: func(out string) string { return "the terminal is in " + firstLine(out) },
		}
	}
	return nil
}

// ---- Reading a file ---------------------------------------------------------

var reReadFileCmd = regexp.MustCompile(`(?i)\b(?:contents?\s+of|content\s+of|read|cat|show(?:\s+me)?|print|display|what(?:'s| is| does| do)?|tell me)\b`)

func readFileOp(low string, paths []string) (*shellOp, string) {
	if len(paths) == 0 {
		return nil, ""
	}
	if !reReadFileCmd.MatchString(low) {
		return nil, ""
	}
	// The file being read is the last path named — it must be a file, not
	// a folder.
	p := paths[len(paths)-1]
	if !hostExists(p) {
		return nil, fmt.Sprintf("the file %s is not there to read", p)
	}
	if hostDir(p) {
		return nil, "" // a folder: the listing's job
	}
	target := expandPath(p)
	// An archive is not text: "list the contents of /root/x.tar.gz" reads
	// its entries with tar/unzip instead of printing its bytes.
	if op, why := archiveListOp(low, p, target); op != nil || why != "" {
		return op, why
	}
	return &shellOp{
		cmd: "cat -- " + shellQuote(target), what: fmt.Sprintf("reading %s", p), readOut: true,
		check: func() bool { _, err := os.Stat(target); return err == nil },
		message: func(out string) string {
			if strings.TrimSpace(out) == "" {
				return fmt.Sprintf("%s is empty", p)
			}
			return fmt.Sprintf("%s contains: %s", p, oneLine(out))
		},
	}, ""
}

// ---- rename / move / copy ----------------------------------------------------

var reTransfer = regexp.MustCompile(`(?i)\b(rename|move|copy)\b(.*)$`)

func transferOp(req string, paths []string) (*shellOp, string) {
	m := reTransfer.FindStringSubmatch(req)
	if m == nil {
		return nil, ""
	}
	verb := strings.ToLower(m[1])
	rest := m[2]
	_, right, ok := splitTo(rest)
	if !ok {
		return nil, ""
	}
	// Both sides are written as paths ("rename /root/a.txt to /root/b.txt",
	// "copy /root/keep.txt to /root/backup/").
	leftPaths := pathsIn(rest[:strings.Index(rest, right)])
	rightPaths := pathsIn(right)
	if len(leftPaths) == 0 || len(rightPaths) == 0 {
		return nil, "" // names only: the file manager's job
	}
	src, dst := leftPaths[len(leftPaths)-1], rightPaths[0]
	if !hostExists(src) {
		return nil, fmt.Sprintf("the file %s is not there to %s", src, verb)
	}

	dirInto := strings.HasSuffix(dst, "/") || hostDir(dst)
	expSrc, expDst := expandPath(src), expandPath(dst)
	var target string
	var cmd string
	switch verb {
	case "rename":
		target = expDst
		cmd = fmt.Sprintf("mv -- %s %s", shellQuote(expSrc), shellQuote(expDst))
	case "move":
		if dirInto {
			target = filepath.Join(expDst, filepath.Base(expSrc))
			cmd = fmt.Sprintf("mkdir -p -- %s && mv -- %s %s", shellQuote(expDst), shellQuote(expSrc), shellQuote(expDst))
		} else {
			target = expDst
			cmd = fmt.Sprintf("mv -- %s %s", shellQuote(expSrc), shellQuote(expDst))
		}
	case "copy":
		if dirInto {
			target = filepath.Join(expDst, filepath.Base(expSrc))
			cmd = fmt.Sprintf("mkdir -p -- %s && cp -r -- %s %s", shellQuote(expDst), shellQuote(expSrc), shellQuote(expDst))
		} else {
			target = expDst
			cmd = fmt.Sprintf("cp -r -- %s %s", shellQuote(expSrc), shellQuote(expDst))
		}
	}
	what := fmt.Sprintf("%s %s to %s", verb+"ing", src, dst)
	done := func() bool {
		if _, err := os.Stat(target); err != nil {
			return false
		}
		if verb == "copy" {
			return true // the source stays
		}
		_, err := os.Stat(expSrc)
		return err != nil // the source is gone after a rename or move
	}
	return &shellOp{
		cmd: cmd, what: what, check: done,
		message: func(string) string {
			past := map[string]string{"rename": "renamed", "move": "moved", "copy": "copied"}[verb]
			return fmt.Sprintf("%s %s to %s (typed in the terminal; %s is there)", past, src, dst, target)
		},
	}, ""
}

// splitTo splits "A to B" ("as", "into", "->" too) into both sides.
func splitTo(rest string) (left, right string, ok bool) {
	r := strings.TrimSpace(rest)
	for _, sep := range []string{" to ", " into ", " as ", " -> "} {
		if i := strings.Index(r, sep); i > 0 {
			l, rr := strings.TrimSpace(r[:i]), strings.TrimSpace(r[i+len(sep):])
			if l != "" && rr != "" {
				return l, rr, true
			}
		}
	}
	return "", "", false
}

// ---- delete ------------------------------------------------------------------

var reDelete = regexp.MustCompile(`(?i)\b(?:delete|remove|erase)\b`)

func deleteOp(req string, paths []string) (*shellOp, string) {
	low := strings.ToLower(req)
	if !reDelete.MatchString(low) {
		return nil, ""
	}
	if len(paths) == 0 {
		return nil, ""
	}
	p := paths[len(paths)-1]
	target := expandPath(p)
	if _, err := os.Stat(target); err != nil {
		return nil, fmt.Sprintf("the file %s is not there to delete", p)
	}
	dir := hostDir(p) || strings.Contains(low, "folder") || strings.Contains(low, "directory") || strings.Contains(low, "everything in it")
	cmd := fmt.Sprintf("rm -f -- %s", shellQuote(target))
	what := fmt.Sprintf("deleting %s", p)
	if dir {
		cmd = fmt.Sprintf("rm -rf -- %s", shellQuote(target))
		what = fmt.Sprintf("deleting the folder %s", p)
	}
	return &shellOp{
		cmd: cmd, what: what,
		check: func() bool { _, err := os.Stat(target); return err != nil },
		message: func(string) string {
			return fmt.Sprintf("deleted %s (rm in the terminal; it is gone)", p)
		},
	}, ""
}

// ---- count -------------------------------------------------------------------

var (
	reCount    = regexp.MustCompile(`(?i)\bcount\b`)
	reExtToken = regexp.MustCompile(`\.([A-Za-z0-9]+)\b`)
)

func countOp(req string, paths []string) (*shellOp, string) {
	low := strings.ToLower(req)
	if !reCount.MatchString(low) {
		return nil, ""
	}
	if len(paths) == 0 {
		return nil, ""
	}
	p := paths[len(paths)-1]
	target := expandPath(p)
	if !hostExists(p) {
		return nil, fmt.Sprintf("%s is not there to count in", p)
	}
	// "count the lines in /root/countme.txt": lines of a file.
	if strings.Contains(low, "line") {
		if hostDir(p) {
			return nil, fmt.Sprintf("%s is a folder, not a file to count lines in", p)
		}
		return &shellOp{
			cmd:     fmt.Sprintf("wc -l < %s", shellQuote(target)),
			what:    fmt.Sprintf("counting the lines in %s", p),
			readOut: true,
			message: func(out string) string {
				return fmt.Sprintf("%s has %s lines", p, firstLine(out))
			},
		}, ""
	}
	// "count the .txt files in /root/samples": files (of a kind) in a folder.
	if !hostDir(p) {
		return nil, ""
	}
	ext := ""
	if m := reExtToken.FindStringSubmatch(low); m != nil {
		ext = "." + m[1]
	} else if m := reCmdFilesCount.FindStringSubmatch(low); m != nil && m[1] != "the" && m[1] != "all" && m[1] != "of" {
		ext = "." + m[1]
	}
	cmd := fmt.Sprintf("find %s -maxdepth 1 -type f | wc -l", shellQuote(target))
	kind := "files"
	if ext != "" {
		cmd = fmt.Sprintf("find %s -maxdepth 1 -type f -name %s | wc -l", shellQuote(target), shellQuote("*"+ext))
		kind = ext + " files"
	}
	return &shellOp{
		cmd: cmd, what: fmt.Sprintf("counting the %s in %s", kind, p), readOut: true,
		message: func(out string) string {
			n := firstLine(out)
			if n == "" {
				n = "0"
			}
			return fmt.Sprintf("%s %s in %s", n, kind, p)
		},
	}, ""
}

// ---- find / search -------------------------------------------------------------

var (
	reFindSearch = regexp.MustCompile(`(?i)\b(?:find|locate|look\s+for|search(?:\s+for)?|grep)\b(.*)$`)
	reGlobToken  = regexp.MustCompile(`[*?][^\s]*|^[A-Za-z0-9_.-]+\.[A-Za-z0-9]+$`)
)

func findOp(req string, paths []string) (*shellOp, string) {
	low := strings.ToLower(req)
	m := reFindSearch.FindStringSubmatch(req)
	if m == nil || len(paths) == 0 {
		return nil, ""
	}
	rest := m[1]
	p := paths[len(paths)-1]
	target := expandPath(p)
	if !hostExists(p) {
		return nil, fmt.Sprintf("%s is not there to search in", p)
	}
	// "search for banana in /root/fruits.txt": the text is in a file.
	if !hostDir(p) {
		term := searchTerm(rest, low, p)
		if term == "" {
			return nil, ""
		}
		return &shellOp{
			// grep exits 1 when no line matches: that is the answer "not
			// found", not a failed command.
			cmd:     fmt.Sprintf("grep -n -- %s %s || [ $? -eq 1 ]", shellQuote(term), shellQuote(target)),
			what:    fmt.Sprintf("searching for %q in %s", term, p),
			readOut: true,
			message: func(out string) string {
				if strings.TrimSpace(out) == "" {
					return fmt.Sprintf("%q was not found in %s", term, p)
				}
				return fmt.Sprintf("%q is in %s: %s", term, p, oneLine(out))
			},
		}, ""
	}
	// "find all .txt files in /root/docs": files whose name matches, in a folder.
	pattern := findPattern(rest, p)
	cmd := fmt.Sprintf("find %s -type f -name %s", shellQuote(target), shellQuote(pattern))
	return &shellOp{
		cmd: cmd, what: fmt.Sprintf("finding %s in %s", pattern, p), readOut: true,
		message: func(out string) string {
			names := baseNames(out)
			if len(names) == 0 {
				return fmt.Sprintf("no files matching %s in %s", pattern, p)
			}
			return fmt.Sprintf("found in %s: %s", p, strings.Join(names, ", "))
		},
	}, ""
}

// searchTerm reads the text to search for from "search for X in <path>".
func searchTerm(rest, low, path string) string {
	r := rest
	lowRest := strings.ToLower(r)
	if i := strings.Index(lowRest, " in "); i >= 0 {
		// The path may have been normalised in low: cut at the last " in ".
		if j := strings.LastIndex(lowRest, " in "); j >= 0 && strings.Contains(r[j:], strings.TrimPrefix(path, "/")) {
			r = r[:j]
		} else if i >= 0 {
			r = r[:i]
		}
	}
	r = strings.TrimSpace(r)
	for _, pre := range []string{"for", "the", "text", "word", "string"} {
		if strings.HasPrefix(strings.ToLower(r), pre+" ") {
			r = strings.TrimSpace(r[len(pre):])
		}
	}
	// The term is kept as written (the search is case-sensitive like grep:
	// "grep ERROR in app.log" searches for ERROR, not error).
	for _, suf := range []string{" in", " inside"} {
		if len(r) >= len(suf) && strings.EqualFold(r[len(r)-len(suf):], suf) {
			r = r[:len(r)-len(suf)]
		}
	}
	return strings.Trim(strings.TrimSpace(r), `"'`)
}

// findPattern reads the file-name pattern from "find all .txt files in DIR"
// ("*.txt"), "find *.go in DIR" ("*.go") or "find config.json in DIR".
func findPattern(rest, path string) string {
	lowRest := strings.ToLower(rest)
	if j := strings.LastIndex(lowRest, " in "); j >= 0 {
		rest = rest[:j]
	}
	fields := strings.Fields(rest)
	for _, f := range fields {
		f = strings.Trim(f, `"'.,;:`)
		if f == "" || strings.EqualFold(f, "in") {
			continue
		}
		l := strings.ToLower(f)
		if strings.HasPrefix(l, "*.") || strings.ContainsAny(l, "*?") {
			return f
		}
		if strings.Contains(l, ".") && !strings.HasPrefix(l, ".") {
			return f
		}
	}
	if m := reExtToken.FindStringSubmatch(rest); m != nil {
		return "*." + m[1]
	}
	return "*"
}

// ---- compress --------------------------------------------------------------------

var reCompress = regexp.MustCompile(`(?i)\b(?:compress|pack|tarball|create\s+(?:an?\s+)?archive|make\s+(?:an?\s+)?archive|archive\s+[^\s]+\s+into)\b`)

func compressOp(low string, paths []string) (*shellOp, string) {
	if reExtractVerb.MatchString(low) || !reCompress.MatchString(low) {
		return nil, ""
	}
	if len(paths) < 2 {
		return nil, ""
	}
	src, dst := paths[0], paths[1]
	if !hostExists(src) {
		return nil, fmt.Sprintf("the folder %s is not there to compress", src)
	}
	expSrc, expDst := expandPath(src), expandPath(dst)
	cmd := fmt.Sprintf("tar -czf %s -C %s %s", shellQuote(expDst), shellQuote(filepath.Dir(expSrc)), shellQuote(filepath.Base(expSrc)))
	return &shellOp{
		cmd:   cmd,
		what:  fmt.Sprintf("compressing %s into %s", src, dst),
		check: func() bool { _, err := os.Stat(expDst); return err == nil },
		message: func(string) string {
			return fmt.Sprintf("compressed %s into %s (tar in the terminal; %s is there)", src, dst, dst)
		},
	}, ""
}

// ---- write text into a file --------------------------------------------------------

var reWriteText = regexp.MustCompile(`(?i)\b(?:write|put|save)\s+(?:the\s+)?(?:text\s+)?(.+?)\s+(?:into|to|in)\s+(\S+)\s*$`)

func writeTextOp(req, low string, paths []string) (*shellOp, string) {
	if len(paths) == 0 || !strings.Contains(low, "write") {
		return nil, ""
	}
	m := reWriteText.FindStringSubmatch(req)
	if m == nil {
		return nil, ""
	}
	text := strings.Trim(strings.TrimSpace(m[1]), `"'`)
	path, ok := pathToken(m[2])
	if !ok || text == "" {
		return nil, ""
	}
	target := expandPath(path)
	cmd := fmt.Sprintf("printf '%%s\\n' %s > %s", shellQuote(text), shellQuote(target))
	return &shellOp{
		cmd: cmd, what: fmt.Sprintf("writing %q into %s", text, path),
		check: func() bool {
			b, err := os.ReadFile(target)
			return err == nil && strings.Contains(string(b), text)
		},
		message: func(string) string {
			return fmt.Sprintf("wrote %q into %s (printf in the terminal; the file holds it)", text, path)
		},
	}, ""
}

// ---- mkdir / cd on a written-out path ----------------------------------------------

var reMkdirPath = regexp.MustCompile(`(?i)^\s*(?:create|make)\s+(?:(?:a|the)\s+)?(?:new\s+)?(?:folder|directory|dir)\s+(?:at\s+)?(.+?)\s*$`)

// mkdirPathOp makes a folder whose whole target is written out as a path
// ("create the folder /root/nest/a/b/c"). A name in a folder ("create dir
// wassup in /etc") is not this: that is the folder step's job, in the
// terminal or in the file manager.
func mkdirPathOp(req string, paths []string) (*shellOp, string) {
	if len(paths) == 0 {
		return nil, ""
	}
	m := reMkdirPath.FindStringSubmatch(req)
	if m == nil {
		return nil, ""
	}
	p, ok := pathToken(strings.TrimSpace(m[1]))
	if !ok || (!strings.HasPrefix(p, "/") && !strings.HasPrefix(p, "~")) {
		return nil, ""
	}
	target := expandPath(p)
	if hostDir(p) {
		return &shellOp{
			cmd: fmt.Sprintf("ls -d -- %s", shellQuote(target)), what: fmt.Sprintf("checking the folder %s", p),
			message: func(string) string { return fmt.Sprintf("the folder %s is already there", p) },
		}, ""
	}
	return &shellOp{
		cmd:  fmt.Sprintf("mkdir -p -- %s && ls -d -- %s", shellQuote(target), shellQuote(target)),
		what: fmt.Sprintf("making the folder %s", p),
		check: func() bool {
			st, err := os.Stat(target)
			return err == nil && st.IsDir()
		},
		message: func(string) string {
			return fmt.Sprintf("made the folder %s (mkdir in the terminal; it is there)", p)
		},
	}, ""
}

var reCdPath = regexp.MustCompile(`(?i)^\s*(?:go\s+to|cd\s+to|cd|change\s+(?:to|into)|enter|navigate\s+to|move\s+into)\s+(.+?)\s*$`)

// reGoToFolder matches a request to change the terminal's folder (the cd
// step's own wording).
var reGoToFolder = regexp.MustCompile(`(?i)\b(?:go to|go into|cd|change (?:to|directory|dir|folder)|enter|navigate|move (?:to|into))\b`)

func (r *Runner) cdOp(low string, paths []string) (*shellOp, string) {
	if !reCdPath.MatchString(low) || len(paths) == 0 {
		return nil, ""
	}
	p := paths[len(paths)-1]
	if !strings.HasPrefix(p, "/") && !strings.HasPrefix(p, "~") {
		return nil, ""
	}
	if !hostDir(p) {
		return nil, fmt.Sprintf("the folder %s is not there: the terminal cannot go into it", p)
	}
	target := expandPath(p)
	return &shellOp{
		cmd:  fmt.Sprintf("cd %s && pwd", shellQuote(target)),
		what: fmt.Sprintf("going to %s", p),
		check: func() bool {
			st, err := os.Stat(target)
			return err == nil && st.IsDir()
		},
		after: func() {
			r.s.Memory().SetFact("terminal.cwd", "folder", target, 0.95, "action", 30*time.Minute)
		},
		message: func(string) string {
			return fmt.Sprintf("the terminal is in %s (cd ran there and the folder is there)", p)
		},
	}, ""
}

// ---- shared helpers ---------------------------------------------------------------

// pathToken reports whether a word names a file system path (absolute, ~,
// ./ or ../), returning it clean of punctuation.
func pathToken(w string) (string, bool) {
	w = strings.Trim(w, "\"'`.,;:!?()[]{}")
	if w == "" {
		return "", false
	}
	if w == "~" || strings.HasPrefix(w, "~/") || strings.HasPrefix(w, "/") || strings.HasPrefix(w, "./") || strings.HasPrefix(w, "../") {
		return w, true
	}
	return "", false
}

// pathsIn returns the file system paths written in text, in order.
func pathsIn(text string) []string {
	var out []string
	for _, f := range strings.Fields(text) {
		if p, ok := pathToken(f); ok && !containsString(out, p) {
			out = append(out, p)
		}
	}
	return out
}

// hostExists reports whether a path (as written, ~ expanded) is on disk.
func hostExists(p string) bool {
	_, err := os.Stat(expandPath(p))
	return err == nil
}

// hostDir reports whether a path (as written, ~ expanded) is a folder.
func hostDir(p string) bool {
	st, err := os.Stat(expandPath(p))
	return err == nil && st.IsDir()
}

// oneLine joins the lines of a command's output into one readable line.
func oneLine(s string) string {
	var parts []string
	for _, ln := range strings.Split(s, "\n") {
		if t := strings.TrimSpace(ln); t != "" {
			parts = append(parts, t)
		}
	}
	out := strings.Join(parts, "; ")
	if len(out) > 400 {
		out = out[:400] + "…"
	}
	return out
}

// firstLine is the first non-empty line of a command's output.
func firstLine(s string) string {
	for _, ln := range strings.Split(s, "\n") {
		if t := strings.TrimSpace(ln); t != "" {
			return t
		}
	}
	return ""
}

// baseNames turns a find listing into the file names it reported.
func baseNames(out string) []string {
	var names []string
	for _, ln := range strings.Split(out, "\n") {
		t := strings.TrimSpace(ln)
		if t == "" {
			continue
		}
		names = append(names, filepath.Base(t))
	}
	return uniqStrings(names)
}
