package conceptspace

import (
	"context"
	"fmt"
	"math"
	"regexp"
	"strconv"
	"strings"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// Calculations on a calculator, as the concept space knows them: a key does
// its function (calc.go's seed), a calculation is entered key by key,
// evaluated with =, the result read from the display and remembered, the
// display cleared for the next; a series of calculations ends in a
// comparison of the results, answered to the user.

var (
	calcNum     = `(\d+(?:\.\d+)?)`
	calcOpWord  = `(?:\+|plus|plus sign|-|minus|−|\*|x|×|times|multiplied by|/|÷|over|divided by)`
	calcExprRe  = regexp.MustCompile(`(?i)^` + calcNum + `(?:\s*` + calcOpWord + `\s*` + calcNum + `)+\s*(?:=|\?)?$`)
	calcBareNum = regexp.MustCompile(`(?i)^-?\s*` + calcNum + `\s*(?:=|\?)?$`)
	// A number signed at the start or after an operation ("-5 + 3",
	// "3 * -2"): the minus is part of the number, not a subtraction.
	calcSignedExprRe = regexp.MustCompile(`(?i)^-?\s*` + calcNum + `(?:\s*` + calcOpWord + `\s*-?\s*` + calcNum + `)+\s*(?:=|\?)?$`)
	calcLeadRe       = regexp.MustCompile(`(?i)^(?:please\s+)?(?:calculate|compute|evaluate|eval|work out|calc|what is|what's|what does|do|type|enter|press)\s+`)
	calcHowMuch      = regexp.MustCompile(`(?i)^how\s+much\s*(?:(?:is|does|would|will|are|do)\s+)?`)
	// The leads that mean "work this out" — a bare number after them is
	// entered on the calculator ("calculate 100"); after the leads that name
	// the keys ("press 77832 on the calculator", "type 12 on the calc") a
	// bare number is pressed, not calculated.
	calcKeyLeadRe = regexp.MustCompile(`(?i)^(?:please\s+)?(?:type|enter|press|tap|hit|key in)\s+`)
	// A share of a number ("15 percent of 200", "15% of 200"): so much of a
	// hundred of it. Adding or taking a percentage ("200 plus 15 percent",
	// "200 - 15%") is that share of the first number added or taken.
	calcPercentOfRe = regexp.MustCompile(`(?i)^(\d+(?:\.\d+)?)\s*(?:%|percent|per cent|percentage)\s+of\s+(\d+(?:\.\d+)?)$`)
	calcPercentOpRe = regexp.MustCompile(`(?i)^(\d+(?:\.\d+)?)\s*(\+|plus|-|minus|−)\s*(\d+(?:\.\d+)?)\s*(?:%|percent|per cent|percentage)$`)
	calcPercentBare = regexp.MustCompile(`(?i)^(\d+(?:\.\d+)?)\s*(?:%|percent|per cent|percentage)$`)
	// A comparison of the results of the calculations before it.
	compareRe = regexp.MustCompile(`(?i)\b(?:compare|comparison|which (?:one |number |result )?(?:is )?(?:bigger|larger|greater|smaller|less|biggest|largest|greatest|smallest|higher|lower)|what is (?:bigger|larger|greater|smaller|less|the biggest|the largest)|the (?:biggest|largest|greatest|smallest) (?:one|number|result))\b`)
	// Where the keys are pressed ("press 12 + 34 on the calculator", "press
	// 77832 on the calculator"): the calculator is named after the keys, not
	// as the object of the request.
	calcOnCalcRe = regexp.MustCompile(`(?i)\s+(?:(?:on|in|into)\s+)?(?:the\s+)?(?:calculator|calc|keypad|number pad)\s*[?.!]?\s*$`)
	// A number pressed on the calculator's keys ("press 77832 on the
	// calculator", "type 123 on the calc"): a number is one or more digits,
	// pressed in order — each digit its own key.
	calcPressRe = regexp.MustCompile(`(?i)^(?:please\s+)?(?:press|type|enter|tap|hit|key in)\s+(\d+(?:\.\d+)?)\s*(?:on|in|into)?\s*(?:the\s+)?(?:calculator|calc|keypad|number pad)?\s*[?.!]?\s*$`)
)

// calcExpr reads a clause that is a calculation ("calculate 5 + 5", "8 * 45",
// "what is 12 / 3", "calc how much 5 * 5", "how much is 5 times 5") into its
// symbols ("5+5"); ok is false for anything else ("open 3 calculators" has
// numbers but no operation).
var reCalcSpaces = regexp.MustCompile(`(?i)\s+`)

var (
	reCalcDividedBy    = regexp.MustCompile(`\bdivided\s+by\b`)
	reCalcMultipliedBy = regexp.MustCompile(`\bmultiplied\s+by\b`)
	reCalcSmaller      = regexp.MustCompile(`(?i)smaller|less|lowest|smallest`)
)

func calcExpr(clause string) (string, bool) {
	t := strings.TrimSpace(clause)
	bareNumber := false
	if calcKeyLeadRe.MatchString(t) {
		// "press 100 on the calculator": the keys are pressed, nothing is
		// worked out (a bare number is not a calculation after these leads).
		if stripped := strings.TrimSpace(calcKeyLeadRe.ReplaceAllString(t, "")); stripped != "" && calcBareNum.MatchString(strings.TrimSpace(calcOnCalcRe.ReplaceAllString(stripped, ""))) {
			return "", false
		}
	}
	t = strings.TrimSpace(calcLeadRe.ReplaceAllString(t, ""))
	if m := calcHowMuch.FindStringIndex(t); m != nil {
		t = strings.TrimSpace(t[m[1]:])
	}
	// "press 12 + 34 on the calculator": the keys are pressed on the
	// calculator, which is where, not part of the expression. The calculator
	// may also follow without "on" ("calculate 100 calculator": a follow-up
	// completed with the previous subject).
	t = strings.TrimSpace(calcOnCalcRe.ReplaceAllString(t, ""))
	if m := calcPercentOfRe.FindStringSubmatch(t); m != nil {
		t = m[1] + "/100*" + m[2]
	} else if m := calcPercentOpRe.FindStringSubmatch(t); m != nil {
		op := m[2]
		if strings.EqualFold(op, "plus") {
			op = "+"
		} else if op == "−" || strings.EqualFold(op, "minus") {
			op = "-"
		}
		t = m[1] + op + m[1] + "*" + m[3] + "/100"
	} else if m := calcPercentBare.FindStringSubmatch(t); m != nil {
		t = m[1] + "/100"
	}
	// A bare number after a lead that means working it out ("calculate
	// 100", "what is 7", "compute 42"): entered on the calculator, = pressed,
	// the number read back — the calculator shows it, as asked.
	if calcBareNum.MatchString(t) && !calcKeyLeadRe.MatchString(clause) {
		bareNumber = true
	}
	if !calcExprRe.MatchString(t) {
		if !bareNumber && !calcSignedExprRe.MatchString(t) {
			return "", false
		}
	}
	t = strings.TrimRight(strings.TrimSpace(t), "=?")
	t = reCalcSpaces.ReplaceAllString(t, " ")
	// Two-word operators are one symbol ("divided by", "multiplied by").
	low := strings.ToLower(t)
	low = reCalcDividedBy.ReplaceAllString(low, "/")
	low = reCalcMultipliedBy.ReplaceAllString(low, "*")
	words := strings.Fields(low)
	var out []string
	for _, w := range words {
		switch w {
		case "plus":
			out = append(out, "+")
		case "minus", "−":
			out = append(out, "-")
		case "x", "×", "times":
			out = append(out, "*")
		case "over", "÷":
			out = append(out, "/")
		case "+", "-", "*", "/":
			out = append(out, w)
		default:
			out = append(out, w)
		}
	}
	expr := strings.Join(out, "")
	// The value must mean something: "-5 + 3" does, "5 + -" does not.
	if _, ok := calcValue(expr); !ok {
		return "", false
	}
	return expr, true
}

// calcValue evaluates an expression of numbers and + - * / left to right.
func calcValue(expr string) (float64, bool) {
	var vals []float64
	var ops []byte
	for i := 0; i < len(expr); {
		c := expr[i]
		if c == ' ' {
			i++
			continue
		}
		if strings.ContainsRune("+-*/", rune(c)) && !(i == 0) && len(vals) > 0 && !(len(ops) > 0 && len(vals) == len(ops)) {
			ops = append(ops, c)
			i++
			continue
		}
		// A sign that is not an operation ("-5 + 3", "3 * -2", "+7"): it
		// belongs to the number that follows.
		if (c == '-' || c == '+') && (len(vals) == 0 || len(ops) == len(vals)) {
			neg := c == '-'
			j := i + 1
			for j < len(expr) && expr[j] == ' ' {
				j++
			}
			k := j
			for k < len(expr) && (expr[k] >= '0' && expr[k] <= '9' || expr[k] == '.') {
				k++
			}
			if k == j {
				return 0, false
			}
			v, err := strconv.ParseFloat(expr[j:k], 64)
			if err != nil {
				return 0, false
			}
			if neg {
				v = -v
			}
			vals = append(vals, v)
			i = k
			continue
		}
		j := i
		for j < len(expr) && (expr[j] >= '0' && expr[j] <= '9' || expr[j] == '.') {
			j++
		}
		if j == i {
			return 0, false
		}
		v, err := strconv.ParseFloat(expr[i:j], 64)
		if err != nil {
			return 0, false
		}
		vals = append(vals, v)
		i = j
	}
	if len(vals) == 0 || len(ops) != len(vals)-1 {
		return 0, false
	}
	// Precedence: * and / before + and -.
	for k := 0; k < len(ops); k++ {
		if ops[k] == '*' || ops[k] == '/' {
			if ops[k] == '/' && vals[k+1] == 0 {
				return 0, false
			}
			if ops[k] == '*' {
				vals[k] *= vals[k+1]
			} else {
				vals[k] /= vals[k+1]
			}
			vals = append(vals[:k+1], vals[k+2:]...)
			ops = append(ops[:k], ops[k+1:]...)
			k--
		}
	}
	for k := 0; k < len(ops); k++ {
		if ops[k] == '+' {
			vals[0] += vals[k+1]
		} else {
			vals[0] -= vals[k+1]
		}
	}
	return vals[0], true
}

// calcResult is one calculation of a series as it was done.
type calcResult struct {
	Expr     string
	Value    float64
	Display  string
	Verified bool // the calculator's display read the expected value
}

// calculate does one calculation on the calculator: the window is found (or
// opened), focused, cleared, the expression pressed key by key (the keys
// the pixels identified, else typed), = pressed, and the result read from
// the display.
func (r *Runner) calculate(ctx context.Context, expr string) (calcResult, error) {
	res := calcResult{Expr: expr}
	want, _ := calcValue(expr)
	res.Value = want
	win, err := r.findCalculator(ctx)
	if err != nil {
		return res, err
	}
	// One look, then the whole expression — a person reads the keys once and
	// presses them; looking again before every key cost four seconds a key
	// and, between a click and a typed key, lost keys (a clicked GTK button
	// keeps the keyboard focus and swallows Return: 5 + 5 came out as
	// sqrt(5)). So: every key on screen is pressed where it is, or the whole
	// expression is typed with no click before it — never both.
	byKeys := false
	if obs := r.observe(ctx, true); obs != nil {
		if keys, ok := r.calcKeyRects(obs, expr); ok {
			byKeys = true
			// The display is cleared first: by the all-clear key when it is
			// on screen, else by Escape — before any key is clicked (a
			// clicked button keeps the keyboard focus).
			if c := keyRect(obs, "desktop.button-op-all-clear"); !c.Empty() {
				cx, cy := c.Center()
				logf("calc: press all-clear at (%d,%d)", cx, cy)
				_ = r.deps.Actuator.Click(ctx, cx, cy)
			} else if act := r.deps.Actuator; act != nil {
				if win.ID != 0 {
					_ = act.RunSync(ctx, fmt.Sprintf("xdotool windowactivate %d", win.ID))
					sleepCtx(ctx, 120*time.Millisecond)
				}
				_ = act.RunSync(ctx, "xdotool key --clearmodifiers Escape")
				logf("calc: clear by keyboard (Escape)")
			}
			sleepCtx(ctx, 180*time.Millisecond)
			r.event("act", "calc.series", "", fmt.Sprintf("the keys of %s are on screen: pressed where they are", expr))
			for _, k := range keys {
				cx, cy := k.rect.Center()
				logf("calc: press %s at (%d,%d)", k.name, cx, cy)
				if err := r.deps.Actuator.Click(ctx, cx, cy); err != nil {
					return res, fmt.Errorf("pressing the %s key: %w", k.name, err)
				}
				sleepCtx(ctx, 160*time.Millisecond)
			}
		}
	}
	if !byKeys {
		if err := r.typeCalc(ctx, win, expr); err != nil {
			return res, err
		}
	}
	obs := r.observe(ctx, true)
	if obs == nil {
		return res, fmt.Errorf("no frame after =")
	}
	r.ensureCalcDisplay(ctx, obs)
	res.Display, res.Value, res.Verified = r.readResult(obs, res.Value)
	logf("calc: %s: the display reads %q (want %s, verified %v)", expr, res.Display, formatCalc(res.Value), res.Verified)
	if !res.Verified {
		// The calculator shows something else than the expression means: a
		// key press landed on the wrong key (or the display was misread).
		// Done again the other way — by keyboard when the keys were pressed,
		// by the keys when typed — and read once more.
		how := "by keyboard"
		if !byKeys {
			how = "on the keys"
		}
		r.event("judge", "calc.series", "", fmt.Sprintf("the display reads %q, not %s: a key was missed; doing it again %s", res.Display, formatCalc(res.Value), how))
		if byKeys {
			err = r.typeCalc(ctx, win, expr)
		} else if o := r.observe(ctx, true); o != nil {
			keys, ok := r.calcKeyRects(o, expr)
			if !ok {
				err = fmt.Errorf("the keys are not on screen")
			} else {
				for _, k := range keys {
					cx, cy := k.rect.Center()
					if err = r.deps.Actuator.Click(ctx, cx, cy); err != nil {
						break
					}
					sleepCtx(ctx, 160*time.Millisecond)
				}
			}
		}
		if err == nil {
			sleepCtx(ctx, 300*time.Millisecond)
			if o := r.observe(ctx, true); o != nil {
				r.ensureCalcDisplay(ctx, o)
				res.Display, res.Value, res.Verified = r.readResult(o, want)
				logf("calc: %s again: the display reads %q (verified %v)", expr, res.Display, res.Verified)
			}
		}
	}
	if !res.Verified {
		// The display does not read as the result: a number the reader
		// cannot make out (an unreadable display box, a garbage reading), or
		// a different number. Never report a completed calculation with a
		// value the calculator did not show: say plainly that it could not
		// be read.
		r.event("judge", "calc.series", "", fmt.Sprintf("%s: the display could not be read as %s (it read %q)", expr, formatCalc(want), res.Display))
		return res, fmt.Errorf("the calculator's display could not be read as %s (it read %q)", formatCalc(want), res.Display)
	}
	r.event("met", "calc.series", "", fmt.Sprintf("%s: the display reads %q", expr, res.Display), 80, 1500, 0)
	r.s.Memory().RecordEvent("calc-result", "calc.series", "series of calculations", fmt.Sprintf("%s = %s (read from the calculator's display)", expr, res.Display), 0)
	// The result shown is remembered: "then add 6 to the result" continues
	// from it.
	r.s.Memory().SetFact("last.calc", "calc.series", res.Display, 0.95, "action", 30*time.Minute)
	return res, nil
}

func almostEqual(a, b float64) bool {
	d := a - b
	if d < 0 {
		d = -d
	}
	return d < 1e-6 || d < 1e-9*max(1, max(a, b))
}

// calcDisplay is where the calculator's display is on a frame.
func (r *Runner) calcDisplay(obs *Observation) Rect {
	var cands []Rect
	for _, e := range obs.Evidence("calc.display") {
		if e.Conf >= 0.4 {
			cands = append(cands, e.Rect)
		}
	}
	// The display is where a number reads: a box the parts prober placed
	// wrongly (on a calculator resized tall, the keys under its menu row read
	// as "l__lll__lll") is not the display, while the letter reader's own
	// display-area (the big digits it read) is. The box that reads a number
	// wins; else the first box the parts prober placed.
	reads := func(c Rect) bool {
		t := strings.TrimSpace(readDisplay(obs, c))
		return t != "" && isNumericReading(t)
	}
	for _, c := range cands {
		if reads(c) {
			return c
		}
	}
	// The letter reader's own display-area (the big digits it read) is the
	// display when the parts prober's box reads the menu row or nothing.
	for _, e := range obs.Evidence("desktop.display-area") {
		if e.Conf < 0.4 {
			continue
		}
		if t, _ := e.Details["text"].(string); isNumericReading(strings.TrimSpace(t)) || reads(e.Rect) {
			return e.Rect
		}
	}
	// Never the box that reads as the menu row ("File Edit View ...") while
	// another candidate reads something else.
	for _, c := range cands {
		if t := strings.TrimSpace(readDisplay(obs, c)); t != "" && !menuRowReading(t) {
			return c
		}
	}
	if len(cands) > 0 {
		return cands[0]
	}
	for _, w := range x11WindowsOf(obs) {
		if w.app() && r.windowNamesProgram(w, "desktop.calculator") {
			return Rect{X0: w.X + 10, Y0: w.Y + 70, X1: w.X + w.Width - 10, Y1: w.Y + 70 + max(60, w.Height*45/100)}
		}
	}
	return Rect{}
}

// findCalculator makes sure a calculator window is on screen and focused.
func (r *Runner) findCalculator(ctx context.Context) (x11Window, error) {
	var find func() (x11Window, bool)
	find = func() (x11Window, bool) {
		obs := r.observe(ctx, true)
		if obs == nil {
			return x11Window{}, false
		}
		for _, w := range x11WindowsOf(obs) {
			if w.app() && !w.Minimized && r.windowNamesProgram(w, "desktop.calculator") {
				return w, true
			}
		}
		return x11Window{}, false
	}
	w, ok := find()
	if !ok && r.raw != nil {
		// Open it as the concept space says (its command for this desktop).
		cmd := ""
		for _, c := range r.commandsFor(&Resolution{ConceptID: "app.calculator", ActOn: "app.calculator", ActionID: "act.open", ConceptName: "calculator"}, Plan{Command: true}) {
			if !strings.Contains(c, "{") {
				cmd = c
				break
			}
		}
		if cmd == "" {
			cmd = "galculator"
		}
		r.event("act", "desktop.calculator", "", "no calculator on screen: open it ("+cmd+")")
		if err := r.raw.Run(ctx, cmd); err != nil {
			return w, fmt.Errorf("opening the calculator: %w", err)
		}
		deadline := scaledDeadline(6 * time.Second)
		for time.Now().Before(deadline) {
			if w, ok = find(); ok {
				break
			}
			sleepCtx(ctx, 300*time.Millisecond)
		}
	}
	if !ok {
		return w, fmt.Errorf("no calculator window on screen")
	}
	inst := &Instance{ID: "calculator", ConceptID: "desktop.calculator", ConceptName: "calculator", Rect: w.rect(), Prior: 1, Posterior: 1, Identified: true, EvaluatedAt: time.Now()}
	r.ensureFocused(ctx, inst)
	sleepCtx(ctx, 500*time.Millisecond) // the window takes focus a moment after the click
	return w, nil
}

// calcKeyConcept is the key concept that presses a character of an
// expression (the clear key is "clear", = is "equals").
func calcKeyConcept(k string) string {
	switch k {
	case "+":
		return "desktop.button-op-plus"
	case "-":
		return "desktop.button-op-minus"
	case "*":
		return "desktop.button-op-multiply"
	case "/":
		return "desktop.button-op-divide"
	case ".":
		return "desktop.button-op-decimal"
	case "=":
		return "desktop.button-op-equals"
	case "clear":
		return "desktop.button-op-all-clear"
	}
	if len(k) == 1 && k[0] >= '0' && k[0] <= '9' {
		return "desktop.button-digit-" + k
	}
	return ""
}

type calcKey struct {
	name string
	rect Rect
}

// calcKeyRects reads, from one look at the calculator, where the keys of an
// expression are — clear, each character, = — as the pad's layout named
// them (the keys the pixels identified or the grid placed); ok when every
// one of them is on screen.
func (r *Runner) calcKeyRects(obs *Observation, expr string) ([]calcKey, bool) {
	var keys []calcKey
	for _, n := range append([]string{}, strings.Split(expr, "")...) {
		cid := calcKeyConcept(n)
		if cid == "" {
			return nil, false
		}
		rect := keyRect(obs, cid)
		if rect.Empty() {
			return nil, false
		}
		keys = append(keys, calcKey{name: strings.TrimPrefix(cid, "desktop.button-"), rect: rect})
	}
	if rect := keyRect(obs, calcKeyConcept("=")); !rect.Empty() {
		keys = append(keys, calcKey{name: "equals", rect: rect})
	} else {
		return nil, false
	}
	return keys, true
}

// keyRect is where a key concept's best evidence on a frame lies: a key-sized
// rectangle named with confidence, not one misplaced off its cell.
func keyRect(obs *Observation, cid string) Rect {
	var best *Evidence
	for _, e := range obs.evidenceAll(cid) {
		if e.Conf >= 0.5 && e.Rect.W() >= 24 && e.Rect.H() >= 16 && !e.DetailBool("misplaced") && (best == nil || e.Conf > best.Conf) {
			best = e
		}
	}
	if best == nil {
		return Rect{}
	}
	return best.Rect
}

// typeCalc enters an expression with the keyboard, from a clean display: the
// calculator's window is activated first (a button that was clicked keeps
// the keyboard focus and swallows Return), then Escape, the keys one by one,
// and Return.
func (r *Runner) typeCalc(ctx context.Context, win x11Window, expr string) error {
	act := r.deps.Actuator
	if act == nil {
		return fmt.Errorf("nothing to type with")
	}
	r.event("act", "desktop.calculator", "", fmt.Sprintf("the keys of %s not all on screen: typed on the keyboard", expr))
	logf("calc: type %s by keyboard", expr)
	if win.ID != 0 {
		_ = act.RunSync(ctx, fmt.Sprintf("xdotool windowactivate %d", win.ID))
		// The desktop's focus follows the pointer: the pointer is put over
		// the calculator's window, or the keys are typed into nothing.
		if win.Width > 0 && win.Height > 0 {
			_ = act.RunSync(ctx, fmt.Sprintf("xdotool mousemove %d %d", win.X+win.Width/2, win.Y+win.Height/2))
		}
		sleepCtx(ctx, 150*time.Millisecond)
	}
	_ = act.RunSync(ctx, "xdotool key --clearmodifiers Escape")
	sleepCtx(ctx, 150*time.Millisecond)
	if err := typeCalcExpr(ctx, act, expr); err != nil {
		return err
	}
	sleepCtx(ctx, 150*time.Millisecond)
	if err := act.RunSync(ctx, "xdotool key --clearmodifiers Return"); err != nil {
		return err
	}
	sleepCtx(ctx, 250*time.Millisecond)
	return nil
}

// compareResults answers "which one is bigger" over the results of the
// calculations before: the biggest (or smallest) one, with all of them.
func compareResults(results []calcResult, clause string) string {
	if len(results) == 0 {
		return ""
	}
	smaller := reCalcSmaller.MatchString(clause)
	best := results[0]
	for _, r := range results[1:] {
		if (smaller && r.Value < best.Value) || (!smaller && r.Value > best.Value) {
			best = r
		}
	}
	var parts []string
	for _, r := range results {
		parts = append(parts, fmt.Sprintf("%s = %s", r.Expr, formatCalc(r.Value)))
	}
	word := "biggest"
	if smaller {
		word = "smallest"
	}
	return fmt.Sprintf("Of %s, the %s is %s = %s.", strings.Join(parts, ", "), word, best.Expr, formatCalc(best.Value))
}

func formatCalc(v float64) string {
	if v == float64(int64(v)) {
		return strconv.FormatInt(int64(v), 10)
	}
	return strconv.FormatFloat(v, 'f', -1, 64)
}

// answerCalc ends a task with an answer shown on the desktop.
func answerCalc(ctx context.Context, s *Space, deps *executionengine.Dependencies, text string) {
	// The host actuator speaks: the message box is drawn by it (a runner
	// without one had nothing to say the answer with — the answer never
	// reached the screen).
	rn := calcRunner(s, "", text, deps.Reporter, deps.Session)
	if shown := rn.say(ctx, text); shown != "" {
		rn.event("completed", "", "", text+" ("+shown+")")
	}
}

// ensureCalcDisplay makes sure the calculator's display box is looked for on
// this frame: a frame whose pixels changed too little to re-run every prober
// (one digit changing in a display) still needs the box to read the result.
func (r *Runner) ensureCalcDisplay(ctx context.Context, obs *Observation) {
	if obs == nil || len(obs.Evidence("calc.display")) > 0 || len(obs.Evidence("desktop.display-area")) > 0 {
		return
	}
	// The menu bar above the display is read first: the display box is the
	// part under it (above the number pad).
	_ = r.s.ensureEvidence(ctx, obs, "desktop.label", 0)
	if err := r.s.ensureEvidence(ctx, obs, "calc.display", 0); err != nil {
		logf("calc display evidence: %v", err)
	}
}

// readResult reads the display after = and judges it against what the
// expression means: the calculator's reading is the result when it differs
// (its word over the engine's own arithmetic), and the mismatch is said.
func (r *Runner) readResult(obs *Observation, want float64) (string, float64, bool) {
	box := r.calcDisplay(obs)
	display := strings.TrimSpace(readDisplay(obs, box))
	if !isNumericReading(display) {
		// The box read the window's menu bar row ("File Edit View ...") or
		// nothing: the letter reader's own display-area — the big digits it
		// identified on this frame — is the calculator's value, and a menu-row
		// reading never overrides it.
		if t := numericDisplayAreaText(obs); t != "" {
			display = t
		} else {
			for _, e := range obs.Evidence("calc.display") {
				if t := strings.TrimSpace(readDisplay(obs, e.Rect)); isNumericReading(t) {
					display = t
					break
				}
			}
		}
	}
	v, err := strconv.ParseFloat(display, 64)
	if err != nil {
		return display, want, false
	}
	return display, v, almostEqual(v, want)
}

// numericDisplayAreaText is the number the letter reader itself identified in
// a display area on the frame (desktop.display-area evidence carries the text
// it read), "" when no display area read a number.
func numericDisplayAreaText(obs *Observation) string {
	if obs == nil {
		return ""
	}
	best := ""
	bestConf := 0.0
	for _, e := range obs.Evidence("desktop.display-area") {
		t, _ := e.Details["text"].(string)
		t = strings.TrimSpace(t)
		if t == "" || !isNumericReading(t) || e.Conf < 0.4 {
			continue
		}
		if best == "" || e.Conf > bestConf {
			best, bestConf = t, e.Conf
		}
	}
	return best
}

// typeCalcExpr types an expression key by key with the keyboard's own names
// (typing "+" as a string needs a layout; the keys do not): + is shift+=,
// * is shift+8, / is slash, − is minus, . is period.
func typeCalcExpr(ctx context.Context, a Actuator, expr string) error {
	if keys, ok := xdotoolKeys(expr); ok {
		// Key by key with a breath between them: a calculator takes a key
		// at a time, and a burst loses some.
		for _, k := range strings.Split(keys, " ") {
			if err := a.RunSync(ctx, "xdotool key --clearmodifiers "+k); err != nil {
				return err
			}
			sleepCtx(ctx, 120*time.Millisecond)
		}
		return nil
	}
	for _, c := range expr {
		if err := a.TypeText(ctx, string(c)); err != nil {
			return err
		}
		sleepCtx(ctx, 60*time.Millisecond)
	}
	return nil
}

// xdotoolKeys is an expression as X keysyms for xdotool ("5 shift+equal 5"):
// + is shift+=, * is shift+8, / is slash, − is minus, . is period.
func xdotoolKeys(expr string) (string, bool) {
	var keys []string
	for _, c := range expr {
		switch c {
		case '+':
			keys = append(keys, "shift+equal")
		case '*':
			keys = append(keys, "shift+8")
		case '/':
			keys = append(keys, "slash")
		case '-':
			keys = append(keys, "minus")
		case '.':
			keys = append(keys, "period")
		case ' ':
		default:
			if c < '0' || c > '9' {
				return "", false
			}
			keys = append(keys, string(c))
		}
	}
	if len(keys) == 0 {
		return "", false
	}
	return strings.Join(keys, " "), true
}

// ---- Working the calculator itself -------------------------------------------
//
// The calculator's own requests: clear it ("clear the calculator"), press a
// number on its keys ("press 77832 on the calculator"). Both act on the
// calculator window (opened if none is on screen), on the keys the pixels
// identify or the keyboard where they are not read, and both verify their
// outcome on the calculator's own display: a cleared display reads 0, a
// number pressed reads as pressed.

// calculatorConcept reports whether id names a calculator (its program or
// its desktop twin) — the things whose keys and display work the calculator.
func calculatorConcept(g *Graph, id string) bool {
	if id == "" {
		return false
	}
	switch id {
	case "app.calculator", "desktop.calculator", "calc.display":
		return true
	}
	if g != nil && (g.IsA(id, "desktop.calculator") || g.IsA(id, "app.calculator")) {
		return true
	}
	// A key of the calculator's pad ("<action> the <key> on the calculator"
	// resolves to the key, the calculator being where it is).
	if g != nil && strings.HasPrefix(id, "desktop.button-") && (g.IsA(id, "desktop.press-button") || id == "desktop.button") {
		return true
	}
	return false
}

// calcPressSequence reads a request that presses a number on the
// calculator's keys into the digits to press ("press 77832 on the
// calculator" → "77832"); ok is false for anything else.
func calcPressSequence(clause string) (string, bool) {
	m := calcPressRe.FindStringSubmatch(strings.TrimSpace(clause))
	if m == nil {
		return "", false
	}
	return m[1], true
}

// calculatorStep handles the requests that work the calculator itself:
// clearing it and pressing a number on its keys. handled is false when the
// request is not one of those (opening it, computing an expression, clicking
// its window).
func (r *Runner) calculatorStep(ctx context.Context, res *Resolution, actOn string) (bool, error) {
	if res == nil {
		return false, nil
	}
	// A key that works on the number shown at once ("take the square root",
	// "press percent", "press plus minus on the calculator", "square root of
	// 16"): pressed on the calculator, the display read back.
	if key := calcUnaryKeyConcept(r.s.graph, actOn, res); key != "" && !strings.HasPrefix(res.ActionID, "act.ask") {
		switch res.ActionID {
		case "act.close", "act.minimize", "act.maximize", "act.restore", "act.move", "act.resize", "act.tile", "act.cover":
		default:
			return true, r.pressCalcKey(ctx, res, key)
		}
	}
	if res == nil || (!calculatorConcept(r.s.graph, actOn) && !calculatorConcept(r.s.graph, res.ConceptID)) {
		return false, nil
	}
	switch res.ActionID {
	case "act.clear":
		return true, r.clearCalculator(ctx, res)
	case "act.click", "act.key", "act.type", "act.press":
		if seq, ok := calcPressSequence(r.deps.Request); ok {
			return true, r.pressOnCalculator(ctx, res, seq)
		}
	}
	return false, nil
}

// calcSeqKeyRects is where the keys of a digit sequence are on a frame, in
// the order they are pressed (no "=" key: a number is just pressed). ok when
// every key of the sequence is on screen.
func (r *Runner) calcSeqKeyRects(obs *Observation, seq string) ([]calcKey, bool) {
	if obs == nil || seq == "" {
		return nil, false
	}
	var keys []calcKey
	for _, ch := range seq {
		cid := calcKeyConcept(string(ch))
		if cid == "" {
			return nil, false
		}
		rect := keyRect(obs, cid)
		if rect.Empty() {
			return nil, false
		}
		keys = append(keys, calcKey{name: strings.TrimPrefix(cid, "desktop.button-"), rect: rect})
	}
	return keys, true
}

// clearCalcDisplay clears the calculator's display once: the all-clear key
// where its pixels identify it, else the keyboard's Escape (the key a person
// presses to clear an entry). It returns what did the clearing.
func (r *Runner) clearCalcDisplay(ctx context.Context, win x11Window, obs *Observation) string {
	act := r.deps.Actuator
	if act == nil {
		return ""
	}
	if obs != nil {
		if c := keyRect(obs, "desktop.button-op-all-clear"); !c.Empty() {
			cx, cy := c.Center()
			logf("calc: press all-clear at (%d,%d)", cx, cy)
			_ = act.Click(ctx, cx, cy)
			sleepCtx(ctx, 200*time.Millisecond)
			return "the all-clear key"
		}
	}
	if win.ID != 0 {
		_ = act.RunSync(ctx, fmt.Sprintf("xdotool windowactivate %d", win.ID))
		// The desktop's focus follows the pointer: the pointer is put over
		// the calculator's window, or the key is typed into nothing.
		if win.Width > 0 && win.Height > 0 {
			_ = act.RunSync(ctx, fmt.Sprintf("xdotool mousemove %d %d", win.X+win.Width/2, win.Y+win.Height/2))
		}
		sleepCtx(ctx, 150*time.Millisecond)
	}
	_ = act.RunSync(ctx, "xdotool key --clearmodifiers Escape")
	sleepCtx(ctx, 200*time.Millisecond)
	return "the Escape key"
}

// clearCalculator clears the calculator ("clear the calculator"): the
// calculator is found (opened when none is on screen), its all-clear key
// pressed (the keyboard's Escape where the key is not read), and its display
// read back — it must show 0, or the task does not claim it was cleared.
func (r *Runner) clearCalculator(ctx context.Context, res *Resolution) error {
	win, err := r.findCalculator(ctx)
	if err != nil {
		return r.fail(ctx, err.Error())
	}
	r.subtask(2, "Clear the calculator", true, nil)
	readZero := func() (string, bool) {
		o := r.observe(ctx, true)
		if o == nil {
			return "", false
		}
		r.ensureCalcDisplay(ctx, o)
		d := strings.TrimSpace(readDisplay(o, r.calcDisplay(o)))
		v, perr := strconv.ParseFloat(d, 64)
		return d, perr == nil && almostEqual(v, 0)
	}
	how := ""
	if o := r.observe(ctx, true); o != nil && !keyRect(o, "desktop.button-op-all-clear").Empty() {
		how = r.clearCalcDisplay(ctx, win, o)
	} else {
		how = r.clearCalcDisplay(ctx, win, nil)
	}
	display, zero := readZero()
	logf("calc: clear by %s: the display reads %q (zero %v)", how, display, zero)
	if !zero {
		// Done once the other way — on the all-clear key when the keyboard
		// was used, by the keyboard when the key was pressed.
		r.event("judge", "desktop.calculator", "", fmt.Sprintf("the display still reads %q after clearing by %s: clearing the other way", display, how))
		if strings.Contains(how, "all-clear") {
			how = r.clearCalcDisplay(ctx, win, nil)
		} else if o := r.observe(ctx, true); o != nil {
			how = r.clearCalcDisplay(ctx, win, o)
		}
		display, zero = readZero()
		logf("calc: clear again by %s: the display reads %q (zero %v)", how, display, zero)
	}
	if !zero {
		r.event("judge", "calc.state", "", fmt.Sprintf("clear the calculator: the display reads %q, not 0", display))
		return r.fail(ctx, fmt.Sprintf("the calculator was cleared by %s but its display reads %q, not 0", how, display))
	}
	r.event("met", "calc.state", "", fmt.Sprintf("cleared the calculator (%s): the display shows 0", how), 80, 1500, 0)
	r.s.Memory().RecordEvent("calc-result", "calc.state", "calculator cleared", fmt.Sprintf("cleared the calculator (%s): the display shows 0", how), 0)
	r.s.Memory().SetFact("last.calc", "calc.state", "0", 0.95, "action", 30*time.Minute)
	r.subtask(2, "Calculator cleared: the display shows 0", false, nil)
	return r.finish(executionengine.StatusCompleted, fmt.Sprintf("cleared the calculator (%s): the display shows 0", how))
}

// pressOnCalculator presses a number on the calculator's keys ("press 77832
// on the calculator"): the display is cleared first (the number pressed is
// the number shown), every digit is pressed in order — on its key where the
// keypad is read on screen, else typed — and the display is read back: the
// number it shows must be the number pressed.
func (r *Runner) pressOnCalculator(ctx context.Context, res *Resolution, seq string) error {
	want, err := strconv.ParseFloat(seq, 64)
	if err != nil {
		return r.fail(ctx, fmt.Sprintf("press %s on the calculator: not a number", seq))
	}
	win, err := r.findCalculator(ctx)
	if err != nil {
		return r.fail(ctx, err.Error())
	}
	r.subtask(2, fmt.Sprintf("Press %s on the calculator", seq), true, nil)
	// One look: the clear key and the digit keys are where they are. The
	// display is cleared first, then the digits pressed in order.
	byKeys := false
	if obs := r.observe(ctx, true); obs != nil {
		how := r.clearCalcDisplay(ctx, win, obs)
		r.event("act", "desktop.calculator", "", fmt.Sprintf("cleared the display by %s, then the keys of %s", how, seq))
		obs = r.observe(ctx, true)
		if keys, ok := r.calcSeqKeyRects(obs, seq); ok && r.deps.Actuator != nil {
			byKeys = true
			r.event("act", "desktop.calculator", "", fmt.Sprintf("the keys of %s are on screen: pressed where they are, digit by digit", seq))
			for _, k := range keys {
				cx, cy := k.rect.Center()
				logf("calc: press %s at (%d,%d)", k.name, cx, cy)
				if err := r.deps.Actuator.Click(ctx, cx, cy); err != nil {
					return r.fail(ctx, fmt.Sprintf("pressing the %s key: %v", k.name, err))
				}
				sleepCtx(ctx, 140*time.Millisecond)
			}
		}
	}
	if !byKeys {
		if err := r.typeCalc(ctx, win, seq); err != nil {
			return r.fail(ctx, err.Error())
		}
	}
	read := func() (string, bool) {
		o := r.observe(ctx, true)
		if o == nil {
			return "", false
		}
		r.ensureCalcDisplay(ctx, o)
		d, _, ok := r.readResult(o, want)
		return d, ok
	}
	display, ok := read()
	logf("calc: press %s: the display reads %q (verified %v)", seq, display, ok)
	if !ok {
		// A key was missed (or the display misread): done once the other way
		// — by keyboard when the keys were pressed, on the keys when typed.
		how := "by keyboard"
		if !byKeys {
			how = "on the keys"
		}
		r.event("judge", "desktop.calculator", "", fmt.Sprintf("the display reads %q, not %s: pressing it again %s", display, seq, how))
		if byKeys {
			err = r.typeCalc(ctx, win, seq)
		} else if o := r.observe(ctx, true); o != nil {
			if keys, kok := r.calcSeqKeyRects(o, seq); kok && r.deps.Actuator != nil {
				for _, k := range keys {
					cx, cy := k.rect.Center()
					if err = r.deps.Actuator.Click(ctx, cx, cy); err != nil {
						break
					}
					sleepCtx(ctx, 140*time.Millisecond)
				}
			} else {
				err = fmt.Errorf("the keys are not on screen")
			}
		}
		if err == nil {
			sleepCtx(ctx, 250*time.Millisecond)
			display, ok = read()
			logf("calc: press %s again %s: the display reads %q (verified %v)", seq, how, display, ok)
		}
	}
	if !ok {
		r.event("judge", "desktop.calculator", "", fmt.Sprintf("press %s: the display reads %q, not %s", seq, display, seq))
		return r.fail(ctx, fmt.Sprintf("the calculator's display reads %q after pressing %s, not %s", display, seq, seq))
	}
	r.event("met", "desktop.calculator", "", fmt.Sprintf("pressed %s on the calculator: the display reads %q", seq, display), 80, 1500, 0)
	r.s.Memory().RecordEvent("calc-result", "desktop.calculator", "calculator number", fmt.Sprintf("pressed %s on the calculator: the display reads %s", seq, display), 0)
	r.s.Memory().SetFact("last.calc", "desktop.calculator", display, 0.95, "action", 30*time.Minute)
	r.subtask(2, fmt.Sprintf("Pressed %s: the display reads %s", seq, display), false, nil)
	return r.finish(executionengine.StatusCompleted, fmt.Sprintf("pressed %s on the calculator: the display reads %s", seq, display))
}

// ---- Keys that work on the number shown ------------------------------------------
//
// "take the square root", "press percent", "press plus minus on the
// calculator", "square root of 16": a key that works on the number the
// calculator shows, pressed where its pixels are (else by keyboard), the
// display read back — against what the key means where that is known (the
// root, the other sign, 0 after a clear), else as what the calculator shows
// (a percent key means what its program means by it).

// calcUnaryKeyConcept names the calculator key a request about a function
// works ("fn.square-root" → the √ key), "" when the request is not about one.
// The key itself, a kind of it, or the function it does (a function is done
// by pressing its key: fn.square-root means desktop.button-op-sqrt).
func calcUnaryKeyConcept(g *Graph, id string, res *Resolution) string {
	if g == nil {
		return ""
	}
	direct := map[string]string{
		"desktop.button-op-sqrt": "desktop.button-op-sqrt", "desktop.button-op-percent": "desktop.button-op-percent",
		"desktop.button-op-negate": "desktop.button-op-negate", "desktop.button-op-all-clear": "desktop.button-op-all-clear",
		"desktop.button-op-clear": "desktop.button-op-clear", "desktop.button-op-backspace": "desktop.button-op-backspace",
	}
	viaFunction := map[string]string{
		"fn.square-root": "desktop.button-op-sqrt", "fn.percent": "desktop.button-op-percent", "fn.negate": "desktop.button-op-negate",
		"fn.all-clear": "desktop.button-op-all-clear", "fn.clear-entry": "desktop.button-op-clear", "fn.backspace": "desktop.button-op-backspace",
	}
	for _, cand := range []string{id, res.ActOn, res.ConceptID} {
		if cand == "" {
			continue
		}
		if k, ok := direct[cand]; ok {
			return k
		}
		for key := range direct {
			if cand != key && g.IsA(cand, key) {
				return key
			}
		}
		if k, ok := viaFunction[cand]; ok {
			return k
		}
		// A function the graph says is done by pressing one of these keys.
		for _, e := range g.Out(cand, RelMeans) {
			if k, ok := direct[e.To]; ok {
				return k
			}
		}
	}
	return ""
}

// calcKeyEffect is what pressing a key does to the number shown: the value
// expected, or (ok false) nothing fixed — the calculator's own answer is
// reported.
func calcKeyEffect(key, display string, v float64) (float64, bool, string) {
	switch key {
	case "desktop.button-op-sqrt":
		if v < 0 {
			return 0, false, "a negative number has no square root"
		}
		return math.Sqrt(v), true, fmt.Sprintf("the square root of %s", display)
	case "desktop.button-op-negate":
		return -v, true, fmt.Sprintf("%s with the other sign", display)
	case "desktop.button-op-all-clear", "desktop.button-op-clear":
		return 0, true, "cleared"
	case "desktop.button-op-backspace":
		d := strings.TrimPrefix(display, "-")
		if strings.Contains(d, ".") {
			d = strings.TrimSuffix(d, "0")
		}
		if len(d) > 1 {
			d = d[:len(d)-1]
		} else {
			d = "0"
		}
		f, err := strconv.ParseFloat(d, 64)
		if err != nil {
			return 0, false, ""
		}
		if strings.HasPrefix(display, "-") && f != 0 {
			f = -f
		}
		return f, true, "the last digit deleted"
	}
	return 0, false, ""
}

// calcKeyOperand reads the number a request about such a key names ("square
// root of 16", "negate 5", "what is the square root of 144?"): "" when the
// number shown is meant.
var calcKeyOperandRe = regexp.MustCompile(`(?i)(?:\bof\s+|\broot\s+|\bsqrt\s+|\bnegate\s+|\bsquare\s+root\s+|^)\s*(-?\d+(?:\.\d+)?)\s*[?.!]*$`)

// calcUnaryKeyRequest reads a request that is only one of the calculator's
// keys, with or without a number ("square root of 16", "sqrt 81", "press
// percent", "negate") into the key's concept; "" for anything else. Such a
// request has no action of its own in the graph ("square root of 16" names a
// function and a number), so it is read here, before resolving.
var calcUnaryKeyRequestRe = regexp.MustCompile(`(?i)^(?:please\s+)?(?:(?:calculate|compute|get|do|take|press|hit|push|what\s+is|what's|what\s+does)\s+)?(?:the\s+)?(square\s+root|sqrt|root|percent|percentage|negate|change\s+sign|plus\s+minus|\+/-|%|√)(?:\s+(?:of|key|button))?(?:\s+(-?\d+(?:\.\d+)?))?(?:\s+(?:the\s+)?(?:number|value|display|result|it|shown|on the calculator|on the calc))?\s*[?.!]*$`)

func calcUnaryKeyRequest(request string) string {
	m := calcUnaryKeyRequestRe.FindStringSubmatch(strings.TrimSpace(request))
	if m == nil {
		return ""
	}
	switch strings.ToLower(strings.ReplaceAll(m[1], " ", " ")) {
	case "square root", "sqrt", "root", "√":
		return "desktop.button-op-sqrt"
	case "percent", "percentage", "%":
		return "desktop.button-op-percent"
	default:
		return "desktop.button-op-negate"
	}
}

func calcKeyOperand(request string) string {
	m := calcKeyOperandRe.FindStringSubmatch(strings.TrimSpace(request))
	if m == nil {
		return ""
	}
	return m[1]
}

// calcKeyByName is the keyboard's way to press a key the pixels did not find
// on a calculator (galculator's own shortcuts; a clear is Escape everywhere).
func calcKeyKeyboard(key, display string) string {
	switch key {
	case "desktop.button-op-sqrt":
		return "r"
	case "desktop.button-op-percent":
		return "shift+5"
	case "desktop.button-op-all-clear", "desktop.button-op-clear":
		return "Escape"
	case "desktop.button-op-backspace":
		return "BackSpace"
	case "desktop.button-op-negate":
		// No key of its own: the number is entered again with the other sign
		// (0 − n is −n).
		if !strings.HasPrefix(display, "-") {
			return "minus"
		}
	}
	return ""
}

// pressCalcKey presses a key that works on the number shown and reads the
// display back.
func (r *Runner) pressCalcKey(ctx context.Context, res *Resolution, key string) error {
	name := shortName(key)
	if c, ok := r.s.graph.Get(key); ok && c.Name != "" {
		name = c.Name
	}
	win, err := r.findCalculator(ctx)
	if err != nil {
		return r.fail(ctx, err.Error())
	}
	r.subtask(2, fmt.Sprintf("Press the %s key", name), true, nil)
	read := func() (string, float64, bool) {
		o := r.observe(ctx, true)
		if o == nil {
			return "", 0, false
		}
		r.ensureCalcDisplay(ctx, o)
		d := strings.TrimSpace(readDisplay(o, r.calcDisplay(o)))
		v, perr := strconv.ParseFloat(d, 64)
		return d, v, perr == nil
	}
	// The number the request names ("square root of 16") is entered first.
	if op := calcKeyOperand(r.deps.Request); op != "" && !calculatorDisplayOnly(key) {
		if err := r.typeCalc(ctx, win, op); err != nil {
			return r.fail(ctx, err.Error())
		}
		r.event("act", "desktop.calculator", "", fmt.Sprintf("entered %s on the keyboard for the %s key", op, name))
	}
	display, v, ok := read()
	if !ok {
		return r.fail(ctx, fmt.Sprintf("the calculator's display reads %q, not a number: the %s key has nothing to work on", display, name))
	}
	before := display
	press := func(byKeys bool) {
		o := r.observe(ctx, true)
		if byKeys && o != nil {
			if c := keyRect(o, key); !c.Empty() && r.deps.Actuator != nil {
				cx, cy := c.Center()
				r.event("act", key, "", fmt.Sprintf("press the %s key at (%d,%d)", name, cx, cy))
				_ = r.deps.Actuator.Click(ctx, cx, cy)
				sleepCtx(ctx, 220*time.Millisecond)
				return
			}
			r.event("judge", key, "", fmt.Sprintf("the %s key is not made out on screen: pressed by keyboard", name))
		}
		act := r.deps.Actuator
		if act == nil {
			return
		}
		if win.ID != 0 && win.Width > 0 && win.Height > 0 {
			_ = act.RunSync(ctx, fmt.Sprintf("xdotool windowactivate %d", win.ID))
			_ = act.RunSync(ctx, fmt.Sprintf("xdotool mousemove %d %d", win.X+win.Width/2, win.Y+win.Height/2))
			sleepCtx(ctx, 150*time.Millisecond)
		}
		if key == "desktop.button-op-negate" {
			// Entered again with the other sign.
			other := "-" + before
			if strings.HasPrefix(before, "-") {
				other = before[1:]
			}
			_ = r.typeCalc(ctx, win, other)
			return
		}
		if k := calcKeyKeyboard(key, before); k != "" {
			_ = act.RunSync(ctx, "xdotool key --clearmodifiers "+k)
			sleepCtx(ctx, 250*time.Millisecond)
		}
	}
	byKeys := true
	press(byKeys)
	display, v, ok = read()
	want, fixed, what := calcKeyEffect(key, before, numOr(before, 0))
	verified := ok && (!fixed || almostEqual(v, want))
	r.event("judge", key, "", fmt.Sprintf("the %s key: the display reads %q (want %s)", name, display, formatCalc(want)))
	if !ok {
		// The key was not pressed where it was, or its reading is not a
		// number: done once the other way.
		press(false)
		display, v, ok = read()
		verified = ok && (!fixed || almostEqual(v, want))
	}
	if !verified {
		r.event("judge", key, "", fmt.Sprintf("press %s: the display reads %q, not %s", name, display, formatCalc(want)))
		return r.fail(ctx, fmt.Sprintf("pressed the %s key: the display reads %q, not %s", name, display, formatCalc(want)))
	}
	msg := fmt.Sprintf("pressed the %s key on the calculator: the display reads %s", name, display)
	if fixed {
		msg = fmt.Sprintf("pressed the %s key on the calculator: %s — the display reads %s", name, what, display)
	} else if key == "desktop.button-op-percent" && display == before {
		msg += fmt.Sprintf(" (unchanged: the %% key works on a pending operation, and none is pending)")
	}
	r.event("met", key, "", fmt.Sprintf("the %s key: the display reads %q", name, display), 80, 1500, 0)
	r.s.Memory().RecordEvent("calc-result", key, "calculator key", fmt.Sprintf("%s: %s → %s", name, before, display), 0)
	r.s.Memory().SetFact("last.calc", key, display, 0.95, "action", 30*time.Minute)
	r.subtask(2, fmt.Sprintf("Pressed %s: the display reads %s", name, display), false, nil)
	return r.finish(executionengine.StatusCompleted, msg)
}

// calculatorDisplayOnly reports whether a key's operand is the display
// itself even when the request names a number ("press percent" after a
// number is on the display): the clear and backspace keys.
func calculatorDisplayOnly(key string) bool {
	return key == "desktop.button-op-all-clear" || key == "desktop.button-op-clear" || key == "desktop.button-op-backspace"
}

func numOr(s string, def float64) float64 {
	if v, err := strconv.ParseFloat(s, 64); err == nil {
		return v
	}
	return def
}
