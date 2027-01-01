//! Port of `backend/internal/execution-engine/concept-space/v1/seed_calc.go`.

use crate::*;
use serde_json::{Value, json};

/// seedCalculatorFunctions: what a calculator's keys do, and what a series of
/// calculations is — so the engine knows that "5 + 5" is entered, evaluated
/// with =, its result remembered, the display cleared, the next calculation
/// entered and evaluated, and the two results compared.
pub fn seed_calculator_functions(g: &Graph) {
    let add = |id: &str, name: &str, desc: &str, alias: &[&str]| {
        add_concept(g, id, name, desc, KIND_ABSTRACT, &[aliases(alias)]);
    };
    // A desktop thing (a key) with the usual options.
    let add_thing = |id: &str, name: &str, desc: &str, kind: &str, opts: &[ConceptOpt]| {
        add_concept(g, id, name, desc, kind, opts);
    };
    let e = |from: &str, to: &str, relation: &str, p: f64, meta: Option<Value>| {
        add_edge(g, from, to, relation, p, meta);
    };
    // ---- Functions of the keys ------------------------------------------------
    add("fn.equals", "evaluate", "compute the entered expression and show its result", &["equals", "evaluate", "compute the result", "get the result", "press equals", "="]);
    add("fn.all-clear", "all clear", "reset the calculator: the display shows 0, nothing is pending", &["all clear", "AC", "clear everything", "reset the calculator", "reset"]);
    add("fn.clear-entry", "clear entry", "clear the number being entered (the pending operation stays)", &["clear entry", "C", "clear the number", "clear"]);
    add("fn.backspace", "backspace", "delete the last digit entered", &["backspace", "delete the last digit", "delete one symbol", "⌫", "<-", "back"]);
    add("fn.negate", "change sign", "negate the number being entered", &["change sign", "negate", "+/-", "plus minus", "minus plus"]);
    add("fn.decimal-point", "decimal point", "start the fractional part of the number being entered", &["decimal point", "point", "dot", "."]);
    add("fn.remember-result", "remember the result", "keep the result shown for later use (the engine's memory, or the calculator's own memory key)", &["remember the result", "keep the result", "store the result", "memory"]);
    add("fn.compare", "compare numbers", "say which of two or more numbers is bigger, smaller, or whether they are equal", &["compare", "compare numbers", "which is bigger", "which is smaller", "which is larger", "which is greater", "which is less", "comparison", "compare the results"]);
    add("rel.bigger-than", "bigger than", "a number is larger than another", &["bigger than", "larger than", "greater than", "more than"]);
    add("rel.smaller-than", "smaller than", "a number is less than another", &["smaller than", "less than", "smaller"]);
    add("rel.equal-to", "equal to", "two numbers are the same", &["equal to", "the same as", "equal", "identical"]);
    for id in ["rel.bigger-than", "rel.smaller-than", "rel.equal-to"] {
        with_concept(g, id, |c| c.kind = KIND_RELATION.into());
    }
    e("fn.compare", "rel.bigger-than", REL_HAS_PART, 0.8, None);
    e("fn.compare", "rel.smaller-than", REL_HAS_PART, 0.8, None);
    e("fn.compare", "rel.equal-to", REL_HAS_PART, 0.8, None);

    // The keys and what pressing them does.
    let keys = [
        ("desktop.button-op-plus", "fn.add", "pressing + registers an addition of the next number"),
        ("desktop.button-op-minus", "fn.subtract", "pressing − registers a subtraction"),
        ("desktop.button-op-multiply", "fn.multiply", "pressing × registers a multiplication"),
        ("desktop.button-op-divide", "fn.divide", "pressing ÷ registers a division"),
        ("desktop.button-op-equals", "fn.equals", "pressing = evaluates the expression and shows the result"),
        ("desktop.button-op-clear", "fn.clear-entry", "C clears the number being entered"),
        ("desktop.button-op-all-clear", "fn.all-clear", "AC resets everything"),
        ("desktop.button-op-backspace", "fn.backspace", "⌫ deletes the last digit"),
        ("desktop.button-op-negate", "fn.negate", "+/- changes the sign of the number being entered"),
        ("desktop.button-op-decimal", "fn.decimal-point", ". starts the fraction"),
        ("desktop.button-op-sqrt", "fn.square-root", "pressing √ takes the square root of the number shown"),
        ("desktop.button-op-percent", "fn.percent", "pressing % turns the number shown into its share of a hundred"),
    ];
    // The keys not seeded yet: backspace, all clear, negate, decimal point.
    add_thing("desktop.button-op-all-clear", "all clear button", "a calculator key that resets everything (AC)", KIND_DESKTOP, &[aliases(["AC", "all clear", "reset"]), salient(), probes(["pixel.letters"])]);
    e("desktop.button-op-all-clear", "desktop.press-button", REL_IS_A, 0.95, None);
    e("desktop.button-op-all-clear", "act.click", REL_AFFORDS, 0.95, None);
    e("desktop.button-op-all-clear", "desktop.label", REL_SHOWS, 0.8, Some(json!({"text": "AC"})));
    add_thing("desktop.button-op-backspace", "backspace button", "a calculator key that deletes the last digit entered (⌫, <-)", KIND_DESKTOP, &[aliases(["backspace", "⌫", "<-", "delete", "delete last digit"]), salient(), probes(["pixel.letters"])]);
    e("desktop.button-op-backspace", "desktop.press-button", REL_IS_A, 0.95, None);
    e("desktop.button-op-backspace", "act.click", REL_AFFORDS, 0.95, None);
    e("desktop.button-op-backspace", "desktop.label", REL_SHOWS, 0.8, Some(json!({"text": "⌫"})));
    add_thing("desktop.button-op-negate", "sign button", "a calculator key that changes the sign of the number being entered (+/-)", KIND_DESKTOP, &[aliases(["+/-", "plus minus", "negate", "change sign", "-/+"]), salient(), probes(["pixel.letters"])]);
    e("desktop.button-op-negate", "desktop.press-button", REL_IS_A, 0.95, None);
    e("desktop.button-op-negate", "act.click", REL_AFFORDS, 0.95, None);
    e("desktop.button-op-negate", "desktop.label", REL_SHOWS, 0.8, Some(json!({"text": "+/-"})));
    add_thing("desktop.button-op-decimal", "decimal point button", "a calculator key that starts the fractional part of the number being entered (.)", KIND_DESKTOP, &[aliases([".", "dot", "point", "decimal point"]), salient(), probes(["pixel.letters"])]);
    e("desktop.button-op-decimal", "desktop.press-button", REL_IS_A, 0.95, None);
    e("desktop.button-op-decimal", "act.click", REL_AFFORDS, 0.95, None);
    e("desktop.button-op-decimal", "desktop.label", REL_SHOWS, 0.8, Some(json!({"text": "."})));
    // The keys that work on the number shown at once: the square root (√,
    // "sqrt"), the percent (%) and — above — the sign (+/-). A calculator in
    // its basic mode has them beside its digits (galculator: a column right
    // of the operation column).
    add_thing("desktop.button-op-sqrt", "square root button", "a calculator key that takes the square root of the number shown (√, sqrt)", KIND_DESKTOP, &[aliases(["sqrt", "√", "square root key", "root key"]), salient(), probes(["pixel.letters"])]);
    e("desktop.button-op-sqrt", "desktop.press-button", REL_IS_A, 0.95, None);
    e("desktop.button-op-sqrt", "act.click", REL_AFFORDS, 0.95, None);
    e("desktop.button-op-sqrt", "desktop.label", REL_SHOWS, 0.8, Some(json!({"text": "sqrt"})));
    add_thing("desktop.button-op-percent", "percent button", "a calculator key that turns the number shown into its share of a hundred (%)", KIND_DESKTOP, &[aliases(["%", "percent key", "percentage key", "percent button"]), salient(), probes(["pixel.letters"])]);
    e("desktop.button-op-percent", "desktop.press-button", REL_IS_A, 0.95, None);
    e("desktop.button-op-percent", "act.click", REL_AFFORDS, 0.95, None);
    e("desktop.button-op-percent", "desktop.label", REL_SHOWS, 0.8, Some(json!({"text": "%"})));

    for &(key_btn, key_fn, note) in &keys {
        if has(g, key_btn) {
            e(
                key_btn,
                key_fn,
                REL_CAUSES,
                0.95,
                Some(json!({"note": note})),
            );
            e(
                key_fn,
                key_btn,
                REL_MEANS,
                0.8,
                Some(json!({"note": "the function is done by pressing the key"})),
            );
            // Every key's effect shows on the display: changed, or (operations)
            // the number held until the next digit.
            if has(g, "calc.display") {
                e(
                    key_btn,
                    "calc.display",
                    REL_EXPECT,
                    0.75,
                    Some(json!({"after": ["act.click", "act.key"], "spatial": "content-changed", "want": "", "mayHold": true, "minMs": 80, "maxMs": 900, "note": "the display after the key: changed or still the number it held"})),
                );
            }
        }
    }
    // Evaluating shows the result on the display; the result is what is remembered.
    if has(g, "calc.display") {
        e(
            "fn.equals",
            "calc.display",
            REL_CAUSES,
            0.9,
            Some(json!({"note": "the result shows on the display"})),
        );
    }
    e("fn.remember-result", "calc.display", REL_REQUIRES, 0.8, Some(json!({"note": "what is remembered is read from the display"})));
    e("fn.all-clear", "calc.state", REL_CAUSES, 0.9, Some(json!({"note": "the calculator's state is reset"})));

    // ---- A series of calculations ---------------------------------------------
    add("calc.step.enter", "enter a calculation", "type a calculation into the calculator: its numbers and its operation, key by key", &["enter the calculation", "type the calculation", "enter", "calculation step"]);
    add("calc.step.evaluate", "evaluate", "press = so the result shows", &["evaluate the step", "press equals"]);
    add("calc.step.remember", "remember the result", "read the result from the display and keep it for the next step", &["remember the result"]);
    add("calc.step.clear", "clear for the next", "clear the display (C or AC) so the next calculation starts from nothing", &["clear the display", "clear for the next calculation"]);
    add("calc.step.compare", "compare the results", "compare the remembered results: which is bigger, smaller, or equal", &["compare the results"]);
    add("calc.series", "series of calculations", "several calculations one after another: each entered, evaluated with =, its result remembered, the display cleared for the next; at the end the results are compared or reported", &["series of calculations", "several calculations", "step by step calculation", "calculations then compare", "then compare"]);
    let steps = [
        ("calc.step.enter", "fn.run-command", 1),
        ("calc.step.evaluate", "fn.equals", 2),
        ("calc.step.remember", "fn.remember-result", 3),
        ("calc.step.clear", "fn.all-clear", 4),
        ("calc.step.compare", "fn.compare", 5),
    ];
    for &(step, step_fn, order) in &steps {
        if has(g, step_fn) {
            e(
                step,
                step_fn,
                REL_MEANS,
                0.9,
                Some(json!({"note": "the step is that function"})),
            );
        }
        let repeat = step == "calc.step.enter"
            || step == "calc.step.evaluate"
            || step == "calc.step.remember"
            || step == "calc.step.clear";
        e(
            "calc.series",
            step,
            REL_HAS_PART,
            0.9,
            Some(json!({"order": order, "repeat": repeat, "note": "the steps repeat per calculation; compare ends the series"})),
        );
    }
    add_edge(g, "calc.series", "fn.compare", REL_AFFORDS, 0.8, Some(json!({"optional": true, "note": "a series may end in a comparison of its results"})));
    add_edge(g, "desktop.calculator", "calc.series", REL_AFFORDS, 0.8, None);
    add_edge(g, "calc.series", "calc.series.results", REL_CAUSES, 0.9, Some(json!({"note": "a series produces its results"})));
    add("calc.series.results", "the results of a series", "the results of the calculations of a series, in order, remembered", &["results of the series", "the results", "remembered results"]);
    add_edge(g, "calc.series.results", "calc.display", REL_SHOWS, 0.7, None);
    // The calculator itself is cleared (its all-clear key resets the display to
    // 0), and a number is pressed on its keys one digit at a time, the display
    // reading the number back.
    for prog in ["desktop.calculator", "app.calculator"] {
        if !has(g, prog) {
            continue;
        }
        e(
            prog,
            "act.clear",
            REL_AFFORDS,
            0.9,
            Some(json!({"note": "clearing the calculator presses its all-clear key: the display shows 0"})),
        );
    }
    if has(g, "act.clear") {
        e(
            "act.clear",
            "fn.all-clear",
            REL_MEANS,
            0.85,
            Some(json!({"scope": "desktop.calculator", "note": "clearing the calculator is its all-clear key"})),
        );
    }
    add("calc.number", "a number pressed on the calculator", "a number of one or more digits pressed on the calculator's keys in order; the display shows the number", &["number on the calculator", "number pressed on the calculator"]);
    add_edge(g, "calc.number", "desktop.button-digit-0", REL_HAS_PART, 0.8, Some(json!({"optional": true, "repeat": true, "note": "each digit of the number is its own key press, in order"})));
    add_edge(g, "calc.number", "calc.display", REL_SHOWS, 0.85, Some(json!({"note": "the display shows the number pressed"})));
    add_edge(g, "desktop.calculator", "calc.number", REL_AFFORDS, 0.9, None);
}
