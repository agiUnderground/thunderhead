package conceptspace

// seedCalculatorFunctions: what a calculator's keys do, and what a series of
// calculations is — so the engine knows that "5 + 5" is entered, evaluated
// with =, its result remembered, the display cleared, the next calculation
// entered and evaluated, and the two results compared.
func seedCalculatorFunctions(g *Graph) {
	add := func(id, name, desc string, aliases ...string) {
		g.AddConcept(&Concept{ID: id, Name: name, Description: desc, Kind: KindAbstract, Aliases: aliases})
	}
	// A desktop thing (a key) with the usual options.
	addThing := func(id, name, desc, kind string, opts ...conceptOpt) {
		c := &Concept{ID: id, Name: name, Description: desc, Kind: kind}
		for _, o := range opts {
			o(c)
		}
		g.AddConcept(c)
	}
	e := g.AddEdge
	// ---- Functions of the keys ------------------------------------------------
	add("fn.equals", "evaluate", "compute the entered expression and show its result", "equals", "evaluate", "compute the result", "get the result", "press equals", "=")
	add("fn.all-clear", "all clear", "reset the calculator: the display shows 0, nothing is pending", "all clear", "AC", "clear everything", "reset the calculator", "reset")
	add("fn.clear-entry", "clear entry", "clear the number being entered (the pending operation stays)", "clear entry", "C", "clear the number", "clear")
	add("fn.backspace", "backspace", "delete the last digit entered", "backspace", "delete the last digit", "delete one symbol", "⌫", "<-", "back")
	add("fn.negate", "change sign", "negate the number being entered", "change sign", "negate", "+/-", "plus minus", "minus plus")
	add("fn.decimal-point", "decimal point", "start the fractional part of the number being entered", "decimal point", "point", "dot", ".")
	add("fn.remember-result", "remember the result", "keep the result shown for later use (the engine's memory, or the calculator's own memory key)", "remember the result", "keep the result", "store the result", "memory")
	add("fn.compare", "compare numbers", "say which of two or more numbers is bigger, smaller, or whether they are equal", "compare", "compare numbers", "which is bigger", "which is smaller", "which is larger", "which is greater", "which is less", "comparison", "compare the results")
	add("rel.bigger-than", "bigger than", "a number is larger than another", "bigger than", "larger than", "greater than", "more than")
	add("rel.smaller-than", "smaller than", "a number is less than another", "smaller than", "less than", "smaller")
	add("rel.equal-to", "equal to", "two numbers are the same", "equal to", "the same as", "equal", "identical")
	for _, id := range []string{"rel.bigger-than", "rel.smaller-than", "rel.equal-to"} {
		if c, ok := g.Get(id); ok {
			c.Kind = KindRelation
		}
	}
	e("fn.compare", "rel.bigger-than", RelHasPart, 0.8, nil)
	e("fn.compare", "rel.smaller-than", RelHasPart, 0.8, nil)
	e("fn.compare", "rel.equal-to", RelHasPart, 0.8, nil)
	// The keys and what pressing them does.
	keys := []struct{ btn, fn, note string }{
		{"desktop.button-op-plus", "fn.add", "pressing + registers an addition of the next number"},
		{"desktop.button-op-minus", "fn.subtract", "pressing − registers a subtraction"},
		{"desktop.button-op-multiply", "fn.multiply", "pressing × registers a multiplication"},
		{"desktop.button-op-divide", "fn.divide", "pressing ÷ registers a division"},
		{"desktop.button-op-equals", "fn.equals", "pressing = evaluates the expression and shows the result"},
		{"desktop.button-op-clear", "fn.clear-entry", "C clears the number being entered"},
		{"desktop.button-op-all-clear", "fn.all-clear", "AC resets everything"},
		{"desktop.button-op-backspace", "fn.backspace", "⌫ deletes the last digit"},
		{"desktop.button-op-negate", "fn.negate", "+/- changes the sign of the number being entered"},
		{"desktop.button-op-decimal", "fn.decimal-point", ". starts the fraction"},
		{"desktop.button-op-sqrt", "fn.square-root", "pressing √ takes the square root of the number shown"},
		{"desktop.button-op-percent", "fn.percent", "pressing % turns the number shown into its share of a hundred"},
	}
	// The keys not seeded yet: backspace, all clear, negate, decimal point.
	addThing("desktop.button-op-all-clear", "all clear button", "a calculator key that resets everything (AC)", KindDesktop, aliases("AC", "all clear", "reset"), salient(), probes("pixel.letters"))
	e("desktop.button-op-all-clear", "desktop.press-button", RelIsA, 0.95, nil)
	e("desktop.button-op-all-clear", "act.click", RelAffords, 0.95, nil)
	e("desktop.button-op-all-clear", "desktop.label", RelShows, 0.8, map[string]any{"text": "AC"})
	addThing("desktop.button-op-backspace", "backspace button", "a calculator key that deletes the last digit entered (⌫, <-)", KindDesktop, aliases("backspace", "⌫", "<-", "delete", "delete last digit"), salient(), probes("pixel.letters"))
	e("desktop.button-op-backspace", "desktop.press-button", RelIsA, 0.95, nil)
	e("desktop.button-op-backspace", "act.click", RelAffords, 0.95, nil)
	e("desktop.button-op-backspace", "desktop.label", RelShows, 0.8, map[string]any{"text": "⌫"})
	addThing("desktop.button-op-negate", "sign button", "a calculator key that changes the sign of the number being entered (+/-)", KindDesktop, aliases("+/-", "plus minus", "negate", "change sign", "-/+"), salient(), probes("pixel.letters"))
	e("desktop.button-op-negate", "desktop.press-button", RelIsA, 0.95, nil)
	e("desktop.button-op-negate", "act.click", RelAffords, 0.95, nil)
	e("desktop.button-op-negate", "desktop.label", RelShows, 0.8, map[string]any{"text": "+/-"})
	addThing("desktop.button-op-decimal", "decimal point button", "a calculator key that starts the fractional part of the number being entered (.)", KindDesktop, aliases(".", "dot", "point", "decimal point"), salient(), probes("pixel.letters"))
	e("desktop.button-op-decimal", "desktop.press-button", RelIsA, 0.95, nil)
	e("desktop.button-op-decimal", "act.click", RelAffords, 0.95, nil)
	e("desktop.button-op-decimal", "desktop.label", RelShows, 0.8, map[string]any{"text": "."})
	// The keys that work on the number shown at once: the square root (√,
	// "sqrt"), the percent (%) and — above — the sign (+/-). A calculator in
	// its basic mode has them beside its digits (galculator: a column right
	// of the operation column).
	addThing("desktop.button-op-sqrt", "square root button", "a calculator key that takes the square root of the number shown (√, sqrt)", KindDesktop, aliases("sqrt", "√", "square root key", "root key"), salient(), probes("pixel.letters"))
	e("desktop.button-op-sqrt", "desktop.press-button", RelIsA, 0.95, nil)
	e("desktop.button-op-sqrt", "act.click", RelAffords, 0.95, nil)
	e("desktop.button-op-sqrt", "desktop.label", RelShows, 0.8, map[string]any{"text": "sqrt"})
	addThing("desktop.button-op-percent", "percent button", "a calculator key that turns the number shown into its share of a hundred (%)", KindDesktop, aliases("%", "percent key", "percentage key", "percent button"), salient(), probes("pixel.letters"))
	e("desktop.button-op-percent", "desktop.press-button", RelIsA, 0.95, nil)
	e("desktop.button-op-percent", "act.click", RelAffords, 0.95, nil)
	e("desktop.button-op-percent", "desktop.label", RelShows, 0.8, map[string]any{"text": "%"})
	for _, k := range keys {
		if _, ok := g.Get(k.btn); ok {
			g.AddEdge(k.btn, k.fn, RelCauses, 0.95, map[string]any{"note": k.note})
			g.AddEdge(k.fn, k.btn, RelMeans, 0.8, map[string]any{"note": "the function is done by pressing the key"})
			// Every key's effect shows on the display: changed, or (operations)
			// the number held until the next digit.
			if _, ok := g.Get("calc.display"); ok {
				g.AddEdge(k.btn, "calc.display", RelExpect, 0.75, map[string]any{"after": []string{"act.click", "act.key"}, "spatial": "content-changed", "want": "", "mayHold": true, "minMs": 80, "maxMs": 900, "note": "the display after the key: changed or still the number it held"})
			}
		}
	}
	// Evaluating shows the result on the display; the result is what is remembered.
	if _, ok := g.Get("calc.display"); ok {
		e("fn.equals", "calc.display", RelCauses, 0.9, map[string]any{"note": "the result shows on the display"})
	}
	e("fn.remember-result", "calc.display", RelRequires, 0.8, map[string]any{"note": "what is remembered is read from the display"})
	e("fn.all-clear", "calc.state", RelCauses, 0.9, map[string]any{"note": "the calculator's state is reset"})

	// ---- A series of calculations ---------------------------------------------
	add("calc.step.enter", "enter a calculation", "type a calculation into the calculator: its numbers and its operation, key by key", "enter the calculation", "type the calculation", "enter", "calculation step")
	add("calc.step.evaluate", "evaluate", "press = so the result shows", "evaluate the step", "press equals")
	add("calc.step.remember", "remember the result", "read the result from the display and keep it for the next step", "remember the result")
	add("calc.step.clear", "clear for the next", "clear the display (C or AC) so the next calculation starts from nothing", "clear the display", "clear for the next calculation")
	add("calc.step.compare", "compare the results", "compare the remembered results: which is bigger, smaller, or equal", "compare the results")
	add("calc.series", "series of calculations", "several calculations one after another: each entered, evaluated with =, its result remembered, the display cleared for the next; at the end the results are compared or reported", "series of calculations", "several calculations", "step by step calculation", "calculations then compare", "then compare")
	for _, p := range []struct {
		step, fn string
		order    int
	}{
		{"calc.step.enter", "fn.run-command", 1}, // a calculation is entered with the calculator's keys (the function of entering)
		{"calc.step.evaluate", "fn.equals", 2},
		{"calc.step.remember", "fn.remember-result", 3},
		{"calc.step.clear", "fn.all-clear", 4},
		{"calc.step.compare", "fn.compare", 5},
	} {
		if _, ok := g.Get(p.fn); ok {
			g.AddEdge(p.step, p.fn, RelMeans, 0.9, map[string]any{"note": "the step is that function"})
		}
		g.AddEdge("calc.series", p.step, RelHasPart, 0.9, map[string]any{"order": p.order, "repeat": p.step == "calc.step.enter" || p.step == "calc.step.evaluate" || p.step == "calc.step.remember" || p.step == "calc.step.clear", "note": "the steps repeat per calculation; compare ends the series"})
	}
	g.AddEdge("calc.series", "fn.compare", RelAffords, 0.8, map[string]any{"optional": true, "note": "a series may end in a comparison of its results"})
	g.AddEdge("desktop.calculator", "calc.series", RelAffords, 0.8, nil)
	g.AddEdge("calc.series", "calc.series.results", RelCauses, 0.9, map[string]any{"note": "a series produces its results"})
	add("calc.series.results", "the results of a series", "the results of the calculations of a series, in order, remembered", "results of the series", "the results", "remembered results")
	g.AddEdge("calc.series.results", "calc.display", RelShows, 0.7, nil)

	// ---- Clearing the calculator and pressing a number on its keys -------------
	// The calculator itself is cleared (its all-clear key resets the display to
	// 0), and a number is pressed on its keys one digit at a time, the display
	// reading the number back.
	for _, prog := range []string{"desktop.calculator", "app.calculator"} {
		if _, ok := g.Get(prog); !ok {
			continue
		}
		g.AddEdge(prog, "act.clear", RelAffords, 0.9, map[string]any{"note": "clearing the calculator presses its all-clear key: the display shows 0"})
	}
	if _, ok := g.Get("act.clear"); ok {
		g.AddEdge("act.clear", "fn.all-clear", RelMeans, 0.85, map[string]any{"scope": "desktop.calculator", "note": "clearing the calculator is its all-clear key"})
	}
	add("calc.number", "a number pressed on the calculator", "a number of one or more digits pressed on the calculator's keys in order; the display shows the number", "number on the calculator", "number pressed on the calculator")
	g.AddEdge("calc.number", "desktop.button-digit-0", RelHasPart, 0.8, map[string]any{"optional": true, "repeat": true, "note": "each digit of the number is its own key press, in order"})
	g.AddEdge("calc.number", "calc.display", RelShows, 0.85, map[string]any{"note": "the display shows the number pressed"})
	g.AddEdge("desktop.calculator", "calc.number", RelAffords, 0.9, nil)
}
