package conceptspace

import (
	"context"
	"fmt"
	"regexp"
	"strconv"
	"strings"
	"time"

	executionengine "useless-agent/internal/execution-engine"
)

// Calculations on a calculator, as the concept space knows them: a key does
// its function (calc.go's seed), a calculation is entered key by key,
// evaluated with =, the result read from the display and remembered, the
// display cleared for the next; a series of calculations ends in a
// comparison of the results, answered to the user.

var (
	calcNum    = `(\d+(?:\.\d+)?)`
	calcOpWord = `(?:\+|plus|plus sign|-|minus|−|\*|x|×|times|multiplied by|/|÷|over|divided by)`
	calcExprRe = regexp.MustCompile(`(?i)^` + calcNum + `(?:\s*` + calcOpWord + `\s*` + calcNum + `)+\s*(?:=|\?)?$`)
	calcLeadRe = regexp.MustCompile(`(?i)^(?:please\s+)?(?:calculate|compute|evaluate|eval|work out|what is|what's|what does|do|type|enter|press)\s+`)
	// A comparison of the results of the calculations before it.
	compareRe = regexp.MustCompile(`(?i)\b(?:compare|comparison|which (?:one |number |result )?(?:is )?(?:bigger|larger|greater|smaller|less|biggest|largest|greatest|smallest|higher|lower)|what is (?:bigger|larger|greater|smaller|less|the biggest|the largest)|the (?:biggest|largest|greatest|smallest) (?:one|number|result))\b`)
)

// calcExpr reads a clause that is a calculation ("calculate 5 + 5", "8 * 45",
// "what is 12 / 3") into its symbols ("5+5"); ok is false for anything else
// ("open 3 calculators" has numbers but no operation).
func calcExpr(clause string) (string, bool) {
	t := strings.TrimSpace(clause)
	t = calcLeadRe.ReplaceAllString(t, "")
	if !calcExprRe.MatchString(t) {
		return "", false
	}
	t = strings.TrimRight(strings.TrimSpace(t), "=?")
	t = regexp.MustCompile(`(?i)\s+`).ReplaceAllString(t, " ")
	words := strings.Split(t, " ")
	var out []string
	for _, w := range words {
		switch strings.ToLower(w) {
		case "plus":
			out = append(out, "+")
		case "minus", "−":
			out = append(out, "-")
		case "x", "×", "times", "multiplied by":
			out = append(out, "*")
		case "over", "divided by", "÷":
			out = append(out, "/")
		case "+", "-", "*", "/":
			out = append(out, w)
		default:
			out = append(out, w)
		}
	}
	return strings.Join(out, ""), true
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
	res.Value, _ = calcValue(expr)
	if _, err := r.findCalculator(ctx); err != nil {
		return res, err
	}
	// Clear, then the keys (the keys the pixels identified; else typed).
	if err := r.pressCalcKey(ctx, "clear"); err != nil {
		return res, err
	}
	for _, c := range expr {
		k := string(c)
		switch c {
		case '+':
			k = "plus"
		case '-':
			k = "minus"
		case '*':
			k = "multiply"
		case '/':
			k = "divide"
		case '.':
			k = "decimal"
		}
		if err := r.pressCalcKey(ctx, k); err != nil {
			return res, fmt.Errorf("pressing %q: %w", string(c), err)
		}
	}
	if err := r.pressCalcKey(ctx, "equals"); err != nil {
		return res, err
	}
	obs := r.observe(ctx, true)
	if obs == nil {
		return res, fmt.Errorf("no frame after =")
	}
	res.Display, res.Value, res.Verified = r.readResult(obs, res.Value)
	if !res.Verified && r.raw != nil {
		// The calculator shows something else than the expression means: a
		// key press landed on the wrong key. Done again by keyboard — the
		// window has focus — and read once more.
		r.event("judge", "calc.series", "", fmt.Sprintf("the display reads %q, not %s: a key was missed; entering %s by keyboard", res.Display, formatCalc(res.Value), expr))
		_ = r.raw.RunSync(ctx, "xdotool key --clearmodifiers Escape")
		sleepCtx(ctx, 150*time.Millisecond)
		if err := typeCalcExpr(ctx, r.raw, expr); err == nil {
			sleepCtx(ctx, 200*time.Millisecond)
			_ = r.raw.RunSync(ctx, "xdotool key --clearmodifiers Return")
			sleepCtx(ctx, 300*time.Millisecond)
			if obs = r.observe(ctx, true); obs != nil {
				want := res.Value
				res.Display, res.Value, res.Verified = r.readResult(obs, want)
			}
		}
	}
	r.event("met", "calc.series", "", fmt.Sprintf("%s: the display reads %q", expr, res.Display), 80, 1500, 0)
	r.s.Memory().RecordEvent("calc-result", "calc.series", "series of calculations", fmt.Sprintf("%s = %s (read from the calculator's display)", expr, res.Display), 0)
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
	for _, e := range obs.Evidence("calc.display") {
		if e.Conf >= 0.4 {
			return e.Rect
		}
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
		deadline := time.Now().Add(6 * time.Second)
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

// pressCalcKey presses one calculator key: the key the pixels identified
// (its concept's instance), else the character on the keyboard (the window
// has focus). The display is looked at after the key.
func (r *Runner) pressCalcKey(ctx context.Context, key string) error {
	concept := map[string]string{
		"plus": "desktop.button-op-plus", "minus": "desktop.button-op-minus", "multiply": "desktop.button-op-multiply",
		"divide": "desktop.button-op-divide", "equals": "desktop.button-op-equals", "clear": "desktop.button-op-all-clear",
		"decimal": "desktop.button-op-decimal", "backspace": "desktop.button-op-backspace", "negate": "desktop.button-op-negate",
	}[key]
	if len(key) == 1 && key[0] >= '0' && key[0] <= '9' {
		concept = "desktop.button-digit-" + key
	}
	typed := map[string]string{"plus": "+", "minus": "-", "multiply": "*", "divide": "/", "equals": "Return", "clear": "Escape", "decimal": ".", "backspace": "BackSpace", "negate": ""}[key]
	if len(key) == 1 && key[0] >= '0' && key[0] <= '9' {
		typed = key
	}
	if concept != "" && r.deps.Actuator != nil {
		if inst := r.recognize(ctx, concept); inst != nil {
			cx, cy := inst.Rect.Center()
			r.event("act", concept, "", fmt.Sprintf("press the %s key at (%d,%d)", strings.TrimPrefix(concept, "desktop.button-"), cx, cy))
			if err := r.deps.Actuator.Click(ctx, cx, cy); err != nil {
				return err
			}
			sleepCtx(ctx, 180*time.Millisecond)
			return nil
		}
	}
	if typed == "" {
		return fmt.Errorf("no %s key found on screen and nothing to type for it", key)
	}
	r.event("act", "desktop.calculator", "", fmt.Sprintf("the %s key not found on screen: type %q", key, typed))
	if keys, ok := xdotoolKeys(typed); ok {
		if err := r.deps.Actuator.RunSync(ctx, "xdotool key --clearmodifiers "+keys); err != nil {
			return err
		}
		sleepCtx(ctx, 150*time.Millisecond)
		return nil
	}
	return r.deps.Actuator.TypeText(ctx, typed)
}

// compareResults answers "which one is bigger" over the results of the
// calculations before: the biggest (or smallest) one, with all of them.
func compareResults(results []calcResult, clause string) string {
	if len(results) == 0 {
		return ""
	}
	smaller := regexp.MustCompile(`(?i)smaller|less|lowest|smallest`).MatchString(clause)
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
	rn := NewRunner(RunnerDeps{Space: s, Request: text, Reporter: deps.Reporter, Capture: HostCapture, Cursor: HostCursor, Windows: HostWindows, NoSentinel: true})
	if shown := rn.say(ctx, text); shown != "" {
		rn.event("completed", "", "", text+" ("+shown+")")
	}
}

// readResult reads the display after = and judges it against what the
// expression means: the calculator's reading is the result when it differs
// (its word over the engine's own arithmetic), and the mismatch is said.
func (r *Runner) readResult(obs *Observation, want float64) (string, float64, bool) {
	display := readDisplay(obs, r.calcDisplay(obs))
	v, err := strconv.ParseFloat(display, 64)
	if err != nil {
		return display, want, false
	}
	return display, v, almostEqual(v, want)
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
