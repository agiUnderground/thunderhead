//! Port of `backend/internal/execution-engine/concept-space/v1/calc.go`.
//!
//! Calculations on a calculator, as the concept space knows them: a key does
//! its function (`calc.go`'s seed), a calculation is entered key by key,
//! evaluated with =, the result read from the display and remembered, the
//! display cleared for the next; a series of calculations ends in a
//! comparison of the results, answered to the user.

use std::sync::{Arc, LazyLock};
use std::time::Duration;

use chrono::Utc;
use regex::Regex;
use serde_json::Value;

use crate::*;

const CALC_NUM: &str = r"([0-9]+(?:\.[0-9]+)?)";
const CALC_OP_WORD: &str =
    r"(?:\+|plus|plus sign|-|minus|−|\*|x|×|times|multiplied by|/|÷|over|divided by)";

fn calc_expr_re() -> &'static Regex {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(
            r"(?i)^{CALC_NUM}(?:\s*{CALC_OP_WORD}\s*{CALC_NUM})+\s*(?:=|\?)?$"
        ))
        .expect("static regex")
    });
    &RE
}

fn calc_bare_num() -> &'static Regex {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(r"(?i)^-?\s*{CALC_NUM}\s*(?:=|\?)?$")).expect("static regex")
    });
    &RE
}

/// A number signed at the start or after an operation ("-5 + 3", "3 * -2"):
/// the minus is part of the number, not a subtraction.
fn calc_signed_expr_re() -> &'static Regex {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(
            r"(?i)^-?\s*{CALC_NUM}(?:\s*{CALC_OP_WORD}\s*-?\s*{CALC_NUM})+\s*(?:=|\?)?$"
        ))
        .expect("static regex")
    });
    &RE
}

fn calc_lead_re() -> &'static Regex {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:please\s+)?(?:calculate|compute|evaluate|eval|work out|calc|what is|what's|what does|do|type|enter|press)\s+")
            .expect("static regex")
    });
    &RE
}

fn calc_how_much() -> &'static Regex {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^how\s+much\s*(?:(?:is|does|would|will|are|do)\s+)?")
            .expect("static regex")
    });
    &RE
}

/// The leads that mean "work this out" — a bare number after them is entered
/// on the calculator ("calculate 100"); after the leads that name the keys
/// ("press 77832 on the calculator", "type 12 on the calc") a bare number is
/// pressed, not calculated.
fn calc_key_lead_re() -> &'static Regex {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:please\s+)?(?:type|enter|press|tap|hit|key in)\s+")
            .expect("static regex")
    });
    &RE
}

fn calc_percent_of_re() -> &'static Regex {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^([0-9]+(?:\.[0-9]+)?)\s*(?:%|percent|per cent|percentage)\s+of\s+([0-9]+(?:\.[0-9]+)?)$")
            .expect("static regex")
    });
    &RE
}

fn calc_percent_op_re() -> &'static Regex {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^([0-9]+(?:\.[0-9]+)?)\s*(\+|plus|-|minus|−)\s*([0-9]+(?:\.[0-9]+)?)\s*(?:%|percent|per cent|percentage)$")
            .expect("static regex")
    });
    &RE
}

fn calc_percent_bare() -> &'static Regex {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^([0-9]+(?:\.[0-9]+)?)\s*(?:%|percent|per cent|percentage)$")
            .expect("static regex")
    });
    &RE
}

/// Where the keys are pressed ("press 12 + 34 on the calculator", "press
/// 77832 on the calculator"): the calculator is named after the keys, not as
/// the object of the request.
fn calc_on_calc_re() -> &'static Regex {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\s+(?:(?:on|in|into)\s+)?(?:the\s+)?(?:calculator|calc|keypad|number pad)\s*[?.!]?\s*$")
            .expect("static regex")
    });
    &RE
}

/// A number pressed on the calculator's keys ("press 77832 on the
/// calculator", "type 123 on the calc"): a number is one or more digits,
/// pressed in order — each digit its own key.
fn calc_press_re() -> &'static Regex {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:please\s+)?(?:press|type|enter|tap|hit|key in)\s+([0-9]+(?:\.[0-9]+)?)\s*(?:on|in|into)?\s*(?:the\s+)?(?:calculator|calc|keypad|number pad)?\s*[?.!]?\s*$")
            .expect("static regex")
    });
    &RE
}

fn re_calc_spaces() -> &'static Regex {
    static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\s+").expect("static regex"));
    &RE
}

fn re_calc_divided_by() -> &'static Regex {
    static RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\bdivided\s+by\b").expect("static regex"));
    &RE
}

fn re_calc_multiplied_by() -> &'static Regex {
    static RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\bmultiplied\s+by\b").expect("static regex"));
    &RE
}

fn re_calc_smaller() -> &'static Regex {
    static RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)smaller|less|lowest|smallest").expect("static regex"));
    &RE
}

/// Reads a clause that is a calculation ("calculate 5 + 5", "8 * 45", "what
/// is 12 / 3", "calc how much 5 * 5", "how much is 5 times 5") into its
/// symbols ("5+5"); `None` for anything else ("open 3 calculators" has
/// numbers but no operation).
pub fn calc_expr(clause: &str) -> Option<String> {
    let mut t = clause.trim().to_string();
    let mut bare_number = false;
    if calc_key_lead_re().is_match(&t) {
        // "press 100 on the calculator": the keys are pressed, nothing is
        // worked out (a bare number is not a calculation after these leads).
        let stripped = calc_key_lead_re().replace_all(&t, "").trim().to_string();
        if !stripped.is_empty()
            && calc_bare_num().is_match(calc_on_calc_re().replace_all(&stripped, "").trim())
        {
            return None;
        }
    }
    t = calc_lead_re().replace_all(&t, "").trim().to_string();
    if let Some(m) = calc_how_much().find(&t) {
        t = t[m.end()..].trim().to_string();
    }
    // "press 12 + 34 on the calculator": the keys are pressed on the
    // calculator, which is where, not part of the expression. The calculator
    // may also follow without "on" ("calculate 100 calculator": a follow-up
    // completed with the previous subject).
    t = calc_on_calc_re().replace_all(&t, "").trim().to_string();
    if let Some(m) = calc_percent_of_re().captures(&t) {
        t = format!("{}/100*{}", &m[1], &m[2]);
    } else if let Some(m) = calc_percent_op_re().captures(&t) {
        let mut op = m[2].to_string();
        if op.eq_ignore_ascii_case("plus") {
            op = "+".to_string();
        } else if op == "−" || op.eq_ignore_ascii_case("minus") {
            op = "-".to_string();
        }
        t = format!("{}{}{}*{}/100", &m[1], op, &m[1], &m[3]);
    } else if let Some(m) = calc_percent_bare().captures(&t) {
        t = format!("{}/100", &m[1]);
    }
    // A bare number after a lead that means working it out ("calculate 100",
    // "what is 7", "compute 42"): entered on the calculator, = pressed, the
    // number read back — the calculator shows it, as asked.
    if calc_bare_num().is_match(&t) && !calc_key_lead_re().is_match(clause) {
        bare_number = true;
    }
    if !calc_expr_re().is_match(&t) && !bare_number && !calc_signed_expr_re().is_match(&t) {
        return None;
    }
    t = t.trim().trim_end_matches(['=', '?']).to_string();
    t = re_calc_spaces().replace_all(&t, " ").into_owned();
    // Two-word operators are one symbol ("divided by", "multiplied by").
    let mut low = t.to_lowercase();
    low = re_calc_divided_by().replace_all(&low, "/").into_owned();
    low = re_calc_multiplied_by().replace_all(&low, "*").into_owned();
    let words: Vec<&str> = low.split_whitespace().collect();
    let mut out: Vec<String> = Vec::new();
    for w in words {
        match w {
            "plus" => out.push("+".to_string()),
            "minus" | "−" => out.push("-".to_string()),
            "x" | "×" | "times" => out.push("*".to_string()),
            "over" | "÷" => out.push("/".to_string()),
            "+" | "-" | "*" | "/" => out.push(w.to_string()),
            _ => out.push(w.to_string()),
        }
    }
    let expr = out.concat();
    // The value must mean something: "-5 + 3" does, "5 + -" does not.
    calc_value(&expr)?;
    Some(expr)
}

/// Evaluates an expression of numbers and + - * / with the usual precedence.
pub fn calc_value(expr: &str) -> Option<f64> {
    let bytes = expr.as_bytes();
    let mut vals: Vec<f64> = Vec::new();
    let mut ops: Vec<u8> = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        let c = bytes[i];
        if c == b' ' {
            i += 1;
            continue;
        }
        if (c == b'+' || c == b'-' || c == b'*' || c == b'/')
            && i != 0
            && !vals.is_empty()
            && !(!ops.is_empty() && vals.len() == ops.len())
        {
            ops.push(c);
            i += 1;
            continue;
        }
        // A sign that is not an operation ("-5 + 3", "3 * -2", "+7"): it
        // belongs to the number that follows.
        if (c == b'-' || c == b'+') && (vals.is_empty() || ops.len() == vals.len()) {
            let neg = c == b'-';
            let mut j = i + 1;
            while j < bytes.len() && bytes[j] == b' ' {
                j += 1;
            }
            let mut k = j;
            while k < bytes.len() && (bytes[k].is_ascii_digit() || bytes[k] == b'.') {
                k += 1;
            }
            if k == j {
                return None;
            }
            let mut v: f64 = std::str::from_utf8(&bytes[j..k]).ok()?.parse().ok()?;
            if neg {
                v = -v;
            }
            vals.push(v);
            i = k;
            continue;
        }
        let mut j = i;
        while j < bytes.len() && (bytes[j].is_ascii_digit() || bytes[j] == b'.') {
            j += 1;
        }
        if j == i {
            return None;
        }
        let v: f64 = std::str::from_utf8(&bytes[i..j]).ok()?.parse().ok()?;
        vals.push(v);
        i = j;
    }
    if vals.is_empty() || ops.len() + 1 != vals.len() {
        return None;
    }
    // Precedence: * and / before + and -.
    let mut k = 0usize;
    while k < ops.len() {
        if ops[k] == b'*' || ops[k] == b'/' {
            if ops[k] == b'/' && vals[k + 1] == 0.0 {
                return None;
            }
            if ops[k] == b'*' {
                vals[k] *= vals[k + 1];
            } else {
                vals[k] /= vals[k + 1];
            }
            vals.remove(k + 1);
            ops.remove(k);
        } else {
            k += 1;
        }
    }
    for k in 0..ops.len() {
        if ops[k] == b'+' {
            vals[0] += vals[k + 1];
        } else {
            vals[0] -= vals[k + 1];
        }
    }
    Some(vals[0])
}

/// One calculation of a series as it was done.
#[derive(Clone, Debug, Default)]
pub struct CalcResult {
    pub expr: String,
    pub value: f64,
    pub display: String,
    /// The calculator's display read the expected value.
    pub verified: bool,
}

/// A key of the calculator's pad and where it is on a frame.
#[derive(Clone, Debug, Default)]
pub(crate) struct CalcKey {
    pub name: String,
    pub rect: Rect,
}

impl Runner {
    /// Does one calculation on the calculator: the window is found (or
    /// opened), focused, cleared, the expression pressed key by key (the keys
    /// the pixels identified, else typed), = pressed, and the result read
    /// from the display.
    pub fn calculate(&mut self, ctx: &Ctx, expr: &str) -> anyhow::Result<CalcResult> {
        let mut res = CalcResult {
            expr: expr.to_string(),
            ..CalcResult::default()
        };
        let want = calc_value(expr).unwrap_or(0.0);
        res.value = want;
        let win = self.find_calculator(ctx)?;
        // One look, then the whole expression — a person reads the keys once
        // and presses them; looking again before every key cost four seconds
        // a key and, between a click and a typed key, lost keys (a clicked
        // GTK button keeps the keyboard focus and swallows Return: 5 + 5 came
        // out as sqrt(5)). So: every key on screen is pressed where it is, or
        // the whole expression is typed with no click before it — never both.
        let mut by_keys = false;
        if let Some(obs) = self.observe(ctx, true) {
            if let Some(keys) = self.calc_key_rects(&obs, expr) {
                by_keys = true;
                // The display is cleared first: by the all-clear key when it
                // is on screen, else by Escape — before any key is clicked (a
                // clicked button keeps the keyboard focus).
                let all_clear = key_rect(&obs, "desktop.button-op-all-clear");
                if !all_clear.is_empty() {
                    let (cx, cy) = all_clear.center();
                    logf(&format!("calc: press all-clear at ({cx},{cy})"));
                    if self.deps.actuator.is_some() {
                        let _ = self.act_click(ctx, cx, cy);
                    }
                } else if self.deps.actuator.is_some() {
                    if win.id != 0 {
                        let _ = self.act_run_sync(ctx, &format!("xdotool windowactivate {}", win.id));
                        sleep_ctx(ctx, Duration::from_millis(120));
                    }
                    let _ = self.act_run_sync(ctx, "xdotool key --clearmodifiers Escape");
                    logf("calc: clear by keyboard (Escape)");
                }
                sleep_ctx(ctx, Duration::from_millis(180));
                self.event(
                    "act",
                    "calc.series",
                    "",
                    &format!("the keys of {expr} are on screen: pressed where they are"),
                );
                for k in &keys {
                    let (cx, cy) = k.rect.center();
                    logf(&format!("calc: press {} at ({cx},{cy})", k.name));
                    let clicked = if self.deps.actuator.is_some() {
                        self.act_click(ctx, cx, cy)
                    } else {
                        Err(anyhow::anyhow!("nothing to click with"))
                    };
                    if let Err(e) = clicked {
                        anyhow::bail!("pressing the {} key: {e}", k.name);
                    }
                    sleep_ctx(ctx, Duration::from_millis(160));
                }
            }
        }
        if !by_keys {
            self.type_calc(ctx, &win, expr)?;
        }
        let Some(obs) = self.observe(ctx, true) else {
            anyhow::bail!("no frame after =");
        };
        self.ensure_calc_display(ctx, &obs);
        let (display, value, verified) = self.read_result(&obs, res.value);
        res.display = display;
        res.value = value;
        res.verified = verified;
        logf(&format!(
            "calc: {expr}: the display reads {:?} (want {}, verified {verified})",
            res.display,
            format_calc(res.value)
        ));
        if !res.verified {
            // The calculator shows something else than the expression means:
            // a key press landed on the wrong key (or the display was
            // misread). Done again the other way — by keyboard when the keys
            // were pressed, by the keys when typed — and read once more.
            let how = if !by_keys {
                "on the keys"
            } else {
                "by keyboard"
            };
            self.event(
                "judge",
                "calc.series",
                "",
                &format!(
                    "the display reads {:?}, not {}: a key was missed; doing it again {how}",
                    res.display,
                    format_calc(res.value)
                ),
            );
            let mut again: anyhow::Result<()> = Ok(());
            if by_keys {
                again = self.type_calc(ctx, &win, expr);
            } else if let Some(o) = self.observe(ctx, true) {
                match self.calc_key_rects(&o, expr) {
                    None => again = Err(anyhow::anyhow!("the keys are not on screen")),
                    Some(keys) => {
                        for k in &keys {
                            let (cx, cy) = k.rect.center();
                            let clicked = if self.deps.actuator.is_some() {
                                self.act_click(ctx, cx, cy)
                            } else {
                                Err(anyhow::anyhow!("nothing to click with"))
                            };
                            if let Err(e) = clicked {
                                again = Err(e);
                                break;
                            }
                            sleep_ctx(ctx, Duration::from_millis(160));
                        }
                    }
                }
            }
            if again.is_ok() {
                sleep_ctx(ctx, Duration::from_millis(300));
                if let Some(o) = self.observe(ctx, true) {
                    self.ensure_calc_display(ctx, &o);
                    let (d, v, ok) = self.read_result(&o, want);
                    res.display = d;
                    res.value = v;
                    res.verified = ok;
                    logf(&format!(
                        "calc: {expr} again: the display reads {:?} (verified {})",
                        res.display, res.verified
                    ));
                }
            }
        }
        if !res.verified {
            // The display does not read as the result: a number the reader
            // cannot make out (an unreadable display box, a garbage reading),
            // or a different number. Never report a completed calculation
            // with a value the calculator did not show: say plainly that it
            // could not be read.
            self.event(
                "judge",
                "calc.series",
                "",
                &format!(
                    "{expr}: the display could not be read as {} (it read {:?})",
                    format_calc(want),
                    res.display
                ),
            );
            anyhow::bail!(
                "the calculator's display could not be read as {} (it read {:?})",
                format_calc(want),
                res.display
            );
        }
        self.event_nums(
            "met",
            "calc.series",
            "",
            &format!("{expr}: the display reads {:?}", res.display),
            &[80, 1500, 0],
        );
        self.s.memory().record_event(
            "calc-result",
            "calc.series",
            "series of calculations",
            &format!(
                "{expr} = {} (read from the calculator's display)",
                res.display
            ),
            0,
        );
        // The result shown is remembered: "then add 6 to the result"
        // continues from it.
        self.s.memory().set_fact(
            "last.calc",
            "calc.series",
            Value::String(res.display.clone()),
            0.95,
            "action",
            Duration::from_secs(30 * 60),
        );
        Ok(res)
    }

    /// Where the calculator's display is on a frame.
    pub fn calc_display(&self, obs: &Arc<Observation>) -> Rect {
        let mut cands: Vec<Rect> = Vec::new();
        for e in obs.evidence("calc.display") {
            if e.conf >= 0.4 {
                cands.push(e.rect);
            }
        }
        // The display is where a number reads: a box the parts prober placed
        // wrongly (on a calculator resized tall, the keys under its menu row
        // read as "l__lll__lll") is not the display, while the letter
        // reader's own display-area (the big digits it read) is. The box that
        // reads a number wins; else the first box the parts prober placed.
        let reads = |c: Rect| -> bool {
            let t = read_display(obs, c).trim().to_string();
            !t.is_empty() && is_numeric_reading(&t)
        };
        for c in &cands {
            if reads(*c) {
                return *c;
            }
        }
        // The letter reader's own display-area (the big digits it read) is
        // the display when the parts prober's box reads the menu row or
        // nothing.
        for e in obs.evidence("desktop.display-area") {
            if e.conf < 0.4 {
                continue;
            }
            let t = e.detail_string("text");
            if is_numeric_reading(t.trim()) || reads(e.rect) {
                return e.rect;
            }
        }
        // Never the box that reads as the menu row ("File Edit View ...")
        // while another candidate reads something else.
        for c in &cands {
            let t = read_display(obs, *c).trim().to_string();
            if !t.is_empty() && !menu_row_reading(&t) {
                return *c;
            }
        }
        if let Some(c) = cands.first() {
            return *c;
        }
        for w in x11_windows_of(obs) {
            if w.app() && self.window_names_program(&w, "desktop.calculator") {
                return Rect::new(
                    w.x + 10,
                    w.y + 70,
                    w.x + w.width - 10,
                    w.y + 70 + 60.max(w.height * 45 / 100),
                );
            }
        }
        Rect::default()
    }

    /// Makes sure a calculator window is on screen and focused.
    pub fn find_calculator(&mut self, ctx: &Ctx) -> anyhow::Result<X11Window> {
        let find = |r: &mut Runner, ctx: &Ctx| -> Option<X11Window> {
            let obs = r.observe(ctx, true)?;
            for w in x11_windows_of(&obs) {
                if w.app() && !w.minimized && r.window_names_program(&w, "desktop.calculator") {
                    return Some(w);
                }
            }
            None
        };
        let mut w = find(self, ctx);
        if w.is_none() {
            if self.deps.actuator.is_some() {
                // Open it as the concept space says (its command for this
                // desktop).
                let mut cmd = String::new();
                let target = Resolution {
                    concept_id: "app.calculator".to_string(),
                    act_on: "app.calculator".to_string(),
                    action_id: "act.open".to_string(),
                    concept_name: "calculator".to_string(),
                    ..Resolution::default()
                };
                let plan = Plan {
                    command: true,
                    ..Plan::default()
                };
                for c in self.commands_for(&target, &plan) {
                    if !c.contains('{') {
                        cmd = c;
                        break;
                    }
                }
                if cmd.is_empty() {
                    cmd = "galculator".to_string();
                }
                self.event(
                    "act",
                    "desktop.calculator",
                    "",
                    &format!("no calculator on screen: open it ({cmd})"),
                );
                if let Err(e) = self.act_run(ctx, &cmd) {
                    anyhow::bail!("opening the calculator: {e}");
                }
                let deadline = scaled_deadline(Duration::from_secs(6));
                while Utc::now() < deadline {
                    w = find(self, ctx);
                    if w.is_some() {
                        break;
                    }
                    sleep_ctx(ctx, Duration::from_millis(300));
                }
            }
        }
        let Some(w) = w else {
            anyhow::bail!("no calculator window on screen");
        };
        let inst = Instance {
            id: "calculator".to_string(),
            concept_id: "desktop.calculator".to_string(),
            concept_name: "calculator".to_string(),
            rect: w.rect(),
            prior: 1.0,
            posterior: 1.0,
            identified: true,
            evaluated_at: Utc::now(),
            ..Instance::default()
        };
        let inst = Arc::new(inst);
        self.ensure_focused(ctx, &inst);
        sleep_ctx(ctx, Duration::from_millis(500)); // the window takes focus a moment after the click
        Ok(w)
    }

    /// Reads, from one look at the calculator, where the keys of an
    /// expression are — clear, each character, = — as the pad's layout named
    /// them (the keys the pixels identified or the grid placed); `None` when
    /// every one of them is not on screen.
    fn calc_key_rects(&mut self, obs: &Arc<Observation>, expr: &str) -> Option<Vec<CalcKey>> {
        let mut keys: Vec<CalcKey> = Vec::new();
        for n in expr.chars() {
            let cid = calc_key_concept(&n.to_string());
            if cid.is_empty() {
                return None;
            }
            let rect = key_rect(obs, &cid);
            if rect.is_empty() {
                return None;
            }
            keys.push(CalcKey {
                name: cid.trim_start_matches("desktop.button-").to_string(),
                rect,
            });
        }
        let rect = key_rect(obs, &calc_key_concept("="));
        if !rect.is_empty() {
            keys.push(CalcKey {
                name: "equals".to_string(),
                rect,
            });
        } else {
            return None;
        }
        Some(keys)
    }

    /// Enters an expression with the keyboard, from a clean display: the
    /// calculator's window is activated first (a button that was clicked
    /// keeps the keyboard focus and swallows Return), then Escape, the keys
    /// one by one, and Return.
    fn type_calc(&mut self, ctx: &Ctx, win: &X11Window, expr: &str) -> anyhow::Result<()> {
        if self.deps.actuator.is_none() {
            anyhow::bail!("nothing to type with");
        }
        self.event(
            "act",
            "desktop.calculator",
            "",
            &format!("the keys of {expr} not all on screen: typed on the keyboard"),
        );
        logf(&format!("calc: type {expr} by keyboard"));
        if win.id != 0 {
            let _ = self.act_run_sync(ctx, &format!("xdotool windowactivate {}", win.id));
            // The desktop's focus follows the pointer: the pointer is put
            // over the calculator's window, or the keys are typed into
            // nothing.
            if win.width > 0 && win.height > 0 {
                let _ = self.act_run_sync(
                    ctx,
                    &format!(
                        "xdotool mousemove {} {}",
                        win.x + win.width / 2,
                        win.y + win.height / 2
                    ),
                );
            }
            sleep_ctx(ctx, Duration::from_millis(150));
        }
        let _ = self.act_run_sync(ctx, "xdotool key --clearmodifiers Escape");
        sleep_ctx(ctx, Duration::from_millis(150));
        type_calc_expr(self, ctx, expr)?;
        sleep_ctx(ctx, Duration::from_millis(150));
        if let Err(e) = self.act_run_sync(ctx, "xdotool key --clearmodifiers Return") {
            return Err(e);
        }
        sleep_ctx(ctx, Duration::from_millis(250));
        Ok(())
    }

    /// Makes sure the calculator's display box is looked for on this frame: a
    /// frame whose pixels changed too little to re-run every prober (one
    /// digit changing in a display) still needs the box to read the result.
    pub fn ensure_calc_display(&mut self, ctx: &Ctx, obs: &Arc<Observation>) {
        if !obs.evidence("calc.display").is_empty()
            || !obs.evidence("desktop.display-area").is_empty()
        {
            return;
        }
        // The menu bar above the display is read first: the display box is
        // the part under it (above the number pad).
        let _ = self.s.ensure_evidence(ctx, obs, "desktop.label", 0);
        if let Err(e) = self.s.ensure_evidence(ctx, obs, "calc.display", 0) {
            logf(&format!("calc display evidence: {e}"));
        }
    }

    /// Reads the display after = and judges it against what the expression
    /// means: the calculator's reading is the result when it differs (its
    /// word over the engine's own arithmetic), and the mismatch is said.
    pub fn read_result(&mut self, obs: &Arc<Observation>, want: f64) -> (String, f64, bool) {
        let box_ = self.calc_display(obs);
        let mut display = read_display(obs, box_).trim().to_string();
        if !is_numeric_reading(&display) {
            // The box read the window's menu bar row ("File Edit View ...")
            // or nothing: the letter reader's own display-area — the big
            // digits it identified on this frame — is the calculator's value,
            // and a menu-row reading never overrides it.
            let t = numeric_display_area_text(obs);
            if !t.is_empty() {
                display = t;
            } else {
                for e in obs.evidence("calc.display") {
                    let t = read_display(obs, e.rect).trim().to_string();
                    if is_numeric_reading(&t) {
                        display = t;
                        break;
                    }
                }
            }
        }
        match display.parse::<f64>() {
            Ok(v) => {
                let ok = almost_equal(v, want);
                (display, v, ok)
            }
            Err(_) => (display, want, false),
        }
    }

    /// Handles the requests that work the calculator itself: clearing it and
    /// pressing a number on its keys. `handled` is false when the request is
    /// not one of those (opening it, computing an expression, clicking its
    /// window).
    pub fn calculator_step(
        &mut self,
        ctx: &Ctx,
        res: &Resolution,
        act_on: &str,
    ) -> (bool, anyhow::Result<()>) {
        // A key that works on the number shown at once ("take the square
        // root", "press percent", "press plus minus on the calculator",
        // "square root of 16"): pressed on the calculator, the display read
        // back.
        let key = calc_unary_key_concept(self.s.graph(), act_on, res);
        if !key.is_empty() && !res.action_id.starts_with("act.ask") {
            match res.action_id.as_str() {
                "act.close" | "act.minimize" | "act.maximize" | "act.restore" | "act.move"
                | "act.resize" | "act.tile" | "act.cover" => {}
                _ => return (true, self.press_calc_key(ctx, res, &key)),
            }
        }
        if !calculator_concept(self.s.graph(), act_on)
            && !calculator_concept(self.s.graph(), &res.concept_id)
        {
            return (false, Ok(()));
        }
        match res.action_id.as_str() {
            "act.clear" => (true, self.clear_calculator(ctx, res)),
            "act.click" | "act.key" | "act.type" | "act.press" => {
                if let Some(seq) = calc_press_sequence(&self.deps.request) {
                    return (true, self.press_on_calculator(ctx, res, &seq));
                }
                (false, Ok(()))
            }
            _ => (false, Ok(())),
        }
    }

    /// Where the keys of a digit sequence are on a frame, in the order they
    /// are pressed (no "=" key: a number is just pressed). `Some` when every
    /// key of the sequence is on screen.
    fn calc_seq_key_rects(&self, obs: Option<&Observation>, seq: &str) -> Option<Vec<CalcKey>> {
        let obs = obs?;
        if seq.is_empty() {
            return None;
        }
        let mut keys: Vec<CalcKey> = Vec::new();
        for ch in seq.chars() {
            let cid = calc_key_concept(&ch.to_string());
            if cid.is_empty() {
                return None;
            }
            let rect = key_rect(obs, &cid);
            if rect.is_empty() {
                return None;
            }
            keys.push(CalcKey {
                name: cid.trim_start_matches("desktop.button-").to_string(),
                rect,
            });
        }
        Some(keys)
    }

    /// Clears the calculator's display once: the all-clear key where its
    /// pixels identify it, else the keyboard's Escape (the key a person
    /// presses to clear an entry). It returns what did the clearing.
    fn clear_calc_display(
        &mut self,
        ctx: &Ctx,
        win: &X11Window,
        obs: Option<&Observation>,
    ) -> String {
        if self.deps.actuator.is_none() {
            return String::new();
        }
        if let Some(obs) = obs {
            let c = key_rect(obs, "desktop.button-op-all-clear");
            if !c.is_empty() {
                let (cx, cy) = c.center();
                logf(&format!("calc: press all-clear at ({cx},{cy})"));
                let _ = self.act_click(ctx, cx, cy);
                sleep_ctx(ctx, Duration::from_millis(200));
                return "the all-clear key".to_string();
            }
        }
        if win.id != 0 {
            let _ = self.act_run_sync(ctx, &format!("xdotool windowactivate {}", win.id));
            // The desktop's focus follows the pointer: the pointer is put
            // over the calculator's window, or the key is typed into nothing.
            if win.width > 0 && win.height > 0 {
                let _ = self.act_run_sync(
                    ctx,
                    &format!(
                        "xdotool mousemove {} {}",
                        win.x + win.width / 2,
                        win.y + win.height / 2
                    ),
                );
            }
            sleep_ctx(ctx, Duration::from_millis(150));
        }
        let _ = self.act_run_sync(ctx, "xdotool key --clearmodifiers Escape");
        sleep_ctx(ctx, Duration::from_millis(200));
        "the Escape key".to_string()
    }

    /// Clears the calculator ("clear the calculator"): the calculator is
    /// found (opened when none is on screen), its all-clear key pressed (the
    /// keyboard's Escape where the key is not read), and its display read
    /// back — it must show 0, or the task does not claim it was cleared.
    fn clear_calculator(&mut self, ctx: &Ctx, _res: &Resolution) -> anyhow::Result<()> {
        let win = match self.find_calculator(ctx) {
            Ok(w) => w,
            Err(e) => {
                let msg = e.to_string();
                return Err(self.fail(ctx, &msg));
            }
        };
        self.subtask(2, "Clear the calculator", true, None);
        let read_zero = |r: &mut Runner, ctx: &Ctx| -> (String, bool) {
            let Some(o) = r.observe(ctx, true) else {
                return (String::new(), false);
            };
            r.ensure_calc_display(ctx, &o);
            let d = read_display(&o, r.calc_display(&o)).trim().to_string();
            let ok = d
                .parse::<f64>()
                .map(|v| almost_equal(v, 0.0))
                .unwrap_or(false);
            (d, ok)
        };
        let mut how = if let Some(o) = self.observe(ctx, true) {
            if !key_rect(&o, "desktop.button-op-all-clear").is_empty() {
                self.clear_calc_display(ctx, &win, Some(&o))
            } else {
                self.clear_calc_display(ctx, &win, None)
            }
        } else {
            self.clear_calc_display(ctx, &win, None)
        };
        let (mut display, mut zero) = read_zero(self, ctx);
        logf(&format!(
            "calc: clear by {how}: the display reads {display:?} (zero {zero})"
        ));
        if !zero {
            // Done once the other way — on the all-clear key when the keyboard
            // was used, by the keyboard when the key was pressed.
            self.event(
                "judge",
                "desktop.calculator",
                "",
                &format!(
                    "the display still reads {display:?} after clearing by {how}: clearing the other way"
                ),
            );
            if how.contains("all-clear") {
                how = self.clear_calc_display(ctx, &win, None);
            } else if let Some(o) = self.observe(ctx, true) {
                how = self.clear_calc_display(ctx, &win, Some(&o));
            }
            let r = read_zero(self, ctx);
            display = r.0;
            zero = r.1;
            logf(&format!(
                "calc: clear again by {how}: the display reads {display:?} (zero {zero})"
            ));
        }
        if !zero {
            self.event(
                "judge",
                "calc.state",
                "",
                &format!("clear the calculator: the display reads {display:?}, not 0"),
            );
            let msg = format!(
                "the calculator was cleared by {how} but its display reads {display:?}, not 0"
            );
            return Err(self.fail(ctx, &msg));
        }
        let note = format!("cleared the calculator ({how}): the display shows 0");
        self.event_nums("met", "calc.state", "", &note, &[80, 1500, 0]);
        self.s
            .memory()
            .record_event("calc-result", "calc.state", "calculator cleared", &note, 0);
        self.s.memory().set_fact(
            "last.calc",
            "calc.state",
            Value::String("0".to_string()),
            0.95,
            "action",
            Duration::from_secs(30 * 60),
        );
        self.subtask(2, "Calculator cleared: the display shows 0", false, None);
        self.finish(STATUS_COMPLETED, &note)
    }

    /// Presses a number on the calculator's keys ("press 77832 on the
    /// calculator"): the display is cleared first (the number pressed is the
    /// number shown), every digit is pressed in order — on its key where the
    /// keypad is read on screen, else typed — and the display is read back:
    /// the number it shows must be the number pressed.
    fn press_on_calculator(
        &mut self,
        ctx: &Ctx,
        _res: &Resolution,
        seq: &str,
    ) -> anyhow::Result<()> {
        let Ok(want) = seq.parse::<f64>() else {
            let msg = format!("press {seq} on the calculator: not a number");
            return Err(self.fail(ctx, &msg));
        };
        let win = match self.find_calculator(ctx) {
            Ok(w) => w,
            Err(e) => {
                let msg = e.to_string();
                return Err(self.fail(ctx, &msg));
            }
        };
        self.subtask(2, &format!("Press {seq} on the calculator"), true, None);
        // One look: the clear key and the digit keys are where they are. The
        // display is cleared first, then the digits pressed in order.
        let mut by_keys = false;
        if let Some(obs) = self.observe(ctx, true) {
            let how = self.clear_calc_display(ctx, &win, Some(&obs));
            self.event(
                "act",
                "desktop.calculator",
                "",
                &format!("cleared the display by {how}, then the keys of {seq}"),
            );
            let obs = self.observe(ctx, true);
            if let Some(keys) = self.calc_seq_key_rects(obs.as_deref(), seq) {
                if self.deps.actuator.is_some() {
                    by_keys = true;
                    self.event(
                        "act",
                        "desktop.calculator",
                        "",
                        &format!(
                            "the keys of {seq} are on screen: pressed where they are, digit by digit"
                        ),
                    );
                    for k in &keys {
                        let (cx, cy) = k.rect.center();
                        logf(&format!("calc: press {} at ({cx},{cy})", k.name));
                        let clicked = if self.deps.actuator.is_some() {
                            self.act_click(ctx, cx, cy)
                        } else {
                            Err(anyhow::anyhow!("nothing to click with"))
                        };
                        if let Err(e) = clicked {
                            let msg = format!("pressing the {} key: {e}", k.name);
                            return Err(self.fail(ctx, &msg));
                        }
                        sleep_ctx(ctx, Duration::from_millis(140));
                    }
                }
            }
        }
        if !by_keys {
            if let Err(e) = self.type_calc(ctx, &win, seq) {
                let msg = e.to_string();
                return Err(self.fail(ctx, &msg));
            }
        }
        let read = |r: &mut Runner, ctx: &Ctx| -> (String, bool) {
            let Some(o) = r.observe(ctx, true) else {
                return (String::new(), false);
            };
            r.ensure_calc_display(ctx, &o);
            let (d, _, ok) = r.read_result(&o, want);
            (d, ok)
        };
        let (mut display, mut ok) = read(self, ctx);
        logf(&format!(
            "calc: press {seq}: the display reads {display:?} (verified {ok})"
        ));
        if !ok {
            // A key was missed (or the display misread): done once the other
            // way — by keyboard when the keys were pressed, on the keys when
            // typed.
            let how = if !by_keys {
                "on the keys"
            } else {
                "by keyboard"
            };
            self.event(
                "judge",
                "desktop.calculator",
                "",
                &format!("the display reads {display:?}, not {seq}: pressing it again {how}"),
            );
            let mut again: anyhow::Result<()> = Ok(());
            if by_keys {
                again = self.type_calc(ctx, &win, seq);
            } else if let Some(o) = self.observe(ctx, true) {
                match self.calc_seq_key_rects(Some(&o), seq) {
                    Some(keys) if self.deps.actuator.is_some() => {
                        for k in &keys {
                            let (cx, cy) = k.rect.center();
                            let clicked = if self.deps.actuator.is_some() {
                                self.act_click(ctx, cx, cy)
                            } else {
                                Err(anyhow::anyhow!("nothing to click with"))
                            };
                            if let Err(e) = clicked {
                                again = Err(e);
                                break;
                            }
                            sleep_ctx(ctx, Duration::from_millis(140));
                        }
                    }
                    _ => again = Err(anyhow::anyhow!("the keys are not on screen")),
                }
            }
            if again.is_ok() {
                sleep_ctx(ctx, Duration::from_millis(250));
                let r = read(self, ctx);
                display = r.0;
                ok = r.1;
                logf(&format!(
                    "calc: press {seq} again {how}: the display reads {display:?} (verified {ok})"
                ));
            }
        }
        if !ok {
            self.event(
                "judge",
                "desktop.calculator",
                "",
                &format!("press {seq}: the display reads {display:?}, not {seq}"),
            );
            let msg = format!(
                "the calculator's display reads {display:?} after pressing {seq}, not {seq}"
            );
            return Err(self.fail(ctx, &msg));
        }
        self.event_nums(
            "met",
            "desktop.calculator",
            "",
            &format!("pressed {seq} on the calculator: the display reads {display:?}"),
            &[80, 1500, 0],
        );
        self.s.memory().record_event(
            "calc-result",
            "desktop.calculator",
            "calculator number",
            &format!("pressed {seq} on the calculator: the display reads {display}"),
            0,
        );
        self.s.memory().set_fact(
            "last.calc",
            "desktop.calculator",
            Value::String(display.clone()),
            0.95,
            "action",
            Duration::from_secs(30 * 60),
        );
        self.subtask(
            2,
            &format!("Pressed {seq}: the display reads {display}"),
            false,
            None,
        );
        let msg = format!("pressed {seq} on the calculator: the display reads {display}");
        self.finish(STATUS_COMPLETED, &msg)
    }

    /// Presses a key that works on the number shown and reads the display
    /// back.
    pub fn press_calc_key(
        &mut self,
        ctx: &Ctx,
        _res: &Resolution,
        key: &str,
    ) -> anyhow::Result<()> {
        let mut name = short_name(key);
        if let Some(c) = self.s.graph().get(key) {
            if !c.name.is_empty() {
                name = c.name.clone();
            }
        }
        let win = match self.find_calculator(ctx) {
            Ok(w) => w,
            Err(e) => {
                let msg = e.to_string();
                return Err(self.fail(ctx, &msg));
            }
        };
        self.subtask(2, &format!("Press the {name} key"), true, None);
        let read = |r: &mut Runner, ctx: &Ctx| -> (String, f64, bool) {
            let Some(o) = r.observe(ctx, true) else {
                return (String::new(), 0.0, false);
            };
            r.ensure_calc_display(ctx, &o);
            let d = read_display(&o, r.calc_display(&o)).trim().to_string();
            match d.parse::<f64>() {
                Ok(v) => (d, v, true),
                Err(_) => (d, 0.0, false),
            }
        };
        // The number the request names ("square root of 16") is entered
        // first.
        let op = calc_key_operand(&self.deps.request);
        if !op.is_empty() && !calculator_display_only(key) {
            if let Err(e) = self.type_calc(ctx, &win, &op) {
                let msg = e.to_string();
                return Err(self.fail(ctx, &msg));
            }
            self.event(
                "act",
                "desktop.calculator",
                "",
                &format!("entered {op} on the keyboard for the {name} key"),
            );
        }
        let (display, _v, ok) = read(self, ctx);
        if !ok {
            let msg = format!(
                "the calculator's display reads {display:?}, not a number: the {name} key has nothing to work on"
            );
            return Err(self.fail(ctx, &msg));
        }
        let before = display;
        let press = |r: &mut Runner, ctx: &Ctx, by_keys: bool| {
            let o = r.observe(ctx, true);
            if by_keys {
                if let Some(o) = &o {
                    let c = key_rect(o, key);
                    if !c.is_empty() {
                        if r.deps.actuator.is_some() {
                            let (cx, cy) = c.center();
                            r.event(
                                "act",
                                key,
                                "",
                                &format!("press the {name} key at ({cx},{cy})"),
                            );
                            let _ = r.act_click(ctx, cx, cy);
                            sleep_ctx(ctx, Duration::from_millis(220));
                            return;
                        }
                    }
                }
                r.event(
                    "judge",
                    key,
                    "",
                    &format!("the {name} key is not made out on screen: pressed by keyboard"),
                );
            }
            if r.deps.actuator.is_none() {
                return;
            }
            if win.id != 0 && win.width > 0 && win.height > 0 {
                let _ = r.act_run_sync(ctx, &format!("xdotool windowactivate {}", win.id));
                let _ = r.act_run_sync(
                    ctx,
                    &format!(
                        "xdotool mousemove {} {}",
                        win.x + win.width / 2,
                        win.y + win.height / 2
                    ),
                );
                sleep_ctx(ctx, Duration::from_millis(150));
            }
            if key == "desktop.button-op-negate" {
                // Entered again with the other sign.
                let other = if let Some(rest) = before.strip_prefix('-') {
                    rest.to_string()
                } else {
                    format!("-{before}")
                };
                let _ = r.type_calc(ctx, &win, &other);
                return;
            }
            let k = calc_key_keyboard(key, &before);
            if !k.is_empty() {
                let _ = r.act_run_sync(ctx, &format!("xdotool key --clearmodifiers {k}"));
                sleep_ctx(ctx, Duration::from_millis(250));
            }
        };
        let by_keys = true;
        press(self, ctx, by_keys);
        let (mut display, mut v, mut ok) = read(self, ctx);
        let (want, fixed, what) = calc_key_effect(key, &before, num_or(&before, 0.0));
        let mut verified = ok && (!fixed || almost_equal(v, want));
        self.event(
            "judge",
            key,
            "",
            &format!(
                "the {name} key: the display reads {display:?} (want {})",
                format_calc(want)
            ),
        );
        if !ok {
            // The key was not pressed where it was, or its reading is not a
            // number: done once the other way.
            press(self, ctx, false);
            let r = read(self, ctx);
            display = r.0;
            v = r.1;
            ok = r.2;
            verified = ok && (!fixed || almost_equal(v, want));
        }
        if !verified {
            self.event(
                "judge",
                key,
                "",
                &format!(
                    "press the {name} key: the display reads {display:?}, not {}",
                    format_calc(want)
                ),
            );
            let msg = format!(
                "pressed the {name} key: the display reads {display:?}, not {}",
                format_calc(want)
            );
            return Err(self.fail(ctx, &msg));
        }
        let mut msg =
            format!("pressed the {name} key on the calculator: the display reads {display}");
        if fixed {
            msg = format!(
                "pressed the {name} key on the calculator: {what} — the display reads {display}"
            );
        } else if key == "desktop.button-op-percent" && display == before {
            msg += " (unchanged: the % key works on a pending operation, and none is pending)";
        }
        self.event_nums(
            "met",
            key,
            "",
            &format!("the {name} key: the display reads {display:?}"),
            &[80, 1500, 0],
        );
        self.s.memory().record_event(
            "calc-result",
            key,
            "calculator key",
            &format!("{name}: {before} → {display}"),
            0,
        );
        self.s.memory().set_fact(
            "last.calc",
            key,
            Value::String(display.clone()),
            0.95,
            "action",
            Duration::from_secs(30 * 60),
        );
        self.subtask(
            2,
            &format!("Pressed {name}: the display reads {display}"),
            false,
            None,
        );
        self.finish(STATUS_COMPLETED, &msg)
    }
}

/// The key concept that presses a character of an expression (the clear key
/// is "clear", = is "equals").
pub(crate) fn calc_key_concept(k: &str) -> String {
    match k {
        "+" => return "desktop.button-op-plus".to_string(),
        "-" => return "desktop.button-op-minus".to_string(),
        "*" => return "desktop.button-op-multiply".to_string(),
        "/" => return "desktop.button-op-divide".to_string(),
        "." => return "desktop.button-op-decimal".to_string(),
        "=" => return "desktop.button-op-equals".to_string(),
        "clear" => return "desktop.button-op-all-clear".to_string(),
        _ => {}
    }
    if k.len() == 1 && k.as_bytes()[0].is_ascii_digit() {
        return format!("desktop.button-digit-{k}");
    }
    String::new()
}

/// Where a key concept's best evidence on a frame lies: a key-sized
/// rectangle named with confidence, not one misplaced off its cell.
pub(crate) fn key_rect(obs: &Observation, cid: &str) -> Rect {
    let mut best: Option<std::sync::Arc<Evidence>> = None;
    for e in obs.evidence_all(cid) {
        if e.conf >= 0.5
            && e.rect.w() >= 24
            && e.rect.h() >= 16
            && !e.detail_bool("misplaced")
            && (best.is_none() || e.conf > best.as_ref().map(|b| b.conf).unwrap_or(0.0))
        {
            best = Some(e);
        }
    }
    match best {
        Some(b) => b.rect,
        None => Rect::default(),
    }
}

/// Answers "which one is bigger" over the results of the calculations before:
/// the biggest (or smallest) one, with all of them.
pub fn compare_results(results: &[CalcResult], clause: &str) -> String {
    if results.is_empty() {
        return String::new();
    }
    let smaller = re_calc_smaller().is_match(clause);
    let mut best: &CalcResult = &results[0];
    for r in &results[1..] {
        if (smaller && r.value < best.value) || (!smaller && r.value > best.value) {
            best = r;
        }
    }
    let parts: Vec<String> = results
        .iter()
        .map(|r| format!("{} = {}", r.expr, format_calc(r.value)))
        .collect();
    let word = if smaller { "smallest" } else { "biggest" };
    format!(
        "Of {}, the {word} is {} = {}.",
        parts.join(", "),
        best.expr,
        format_calc(best.value)
    )
}

/// Formats a calculation value the way the display shows it: whole numbers
/// without a decimal point, fractions in shortest decimal form.
pub fn format_calc(v: f64) -> String {
    if v >= i64::MIN as f64 && v < i64::MAX as f64 && v == (v as i64) as f64 {
        return format!("{}", v as i64);
    }
    format!("{v}")
}

/// Ends a task with an answer shown on the desktop.
pub fn answer_calc(ctx: &Ctx, s: &Arc<Space>, deps: &Dependencies, text: &str) {
    // The host actuator speaks: the message box is drawn by it (a runner
    // without one had nothing to say the answer with — the answer never
    // reached the screen).
    let mut rn = calc_runner(s, "", text, deps.reporter.clone(), deps.session.clone());
    let shown = rn.say(ctx, text);
    // This path ends without finish(): show the deferred answer box here.
    rn.flush_pending_say(ctx);
    if !shown.is_empty() {
        rn.event("completed", "", "", &format!("{text} ({shown})"));
    }
}

/// The number the letter reader itself identified in a display area on the
/// frame (`desktop.display-area` evidence carries the text it read), "" when
/// no display area read a number.
pub fn numeric_display_area_text(obs: &Observation) -> String {
    let mut best = String::new();
    let mut best_conf = 0.0f64;
    for e in obs.evidence("desktop.display-area") {
        let t = e.detail_string("text").trim().to_string();
        if t.is_empty() || !is_numeric_reading(&t) || e.conf < 0.4 {
            continue;
        }
        if best.is_empty() || e.conf > best_conf {
            best = t;
            best_conf = e.conf;
        }
    }
    best
}

/// Types an expression key by key with the keyboard's own names (typing "+"
/// as a string needs a layout; the keys do not): + is shift+=, * is shift+8,
/// / is slash, − is minus, . is period.
fn type_calc_expr(r: &mut Runner, ctx: &Ctx, expr: &str) -> anyhow::Result<()> {
    if let Some(keys) = xdotool_keys(expr) {
        // Key by key with a breath between them: a calculator takes a key at
        // a time, and a burst loses some.
        for k in keys.split(' ') {
            r.act_run_sync(ctx, &format!("xdotool key --clearmodifiers {k}"))?;
            sleep_ctx(ctx, Duration::from_millis(120));
        }
        return Ok(());
    }
    for c in expr.chars() {
        r.act_type_text(ctx, &c.to_string())?;
        sleep_ctx(ctx, Duration::from_millis(60));
    }
    Ok(())
}

/// An expression as X keysyms for xdotool ("5 shift+equal 5"): + is
/// shift+=, * is shift+8, / is slash, − is minus, . is period.
pub fn xdotool_keys(expr: &str) -> Option<String> {
    let mut keys: Vec<String> = Vec::new();
    for c in expr.chars() {
        match c {
            '+' => keys.push("shift+equal".to_string()),
            '*' => keys.push("shift+8".to_string()),
            '/' => keys.push("slash".to_string()),
            '-' => keys.push("minus".to_string()),
            '.' => keys.push("period".to_string()),
            ' ' => {}
            _ => {
                if !c.is_ascii_digit() {
                    return None;
                }
                keys.push(c.to_string());
            }
        }
    }
    if keys.is_empty() {
        return None;
    }
    Some(keys.join(" "))
}

/// Reports whether `id` names a calculator (its program or its desktop twin)
/// — the things whose keys and display work the calculator.
pub(crate) fn calculator_concept(g: &Graph, id: &str) -> bool {
    if id.is_empty() {
        return false;
    }
    match id {
        "app.calculator" | "desktop.calculator" | "calc.display" => return true,
        _ => {}
    }
    if g.is_a(id, "desktop.calculator") || g.is_a(id, "app.calculator") {
        return true;
    }
    // A key of the calculator's pad ("<action> the <key> on the calculator"
    // resolves to the key, the calculator being where it is).
    if id.starts_with("desktop.button-")
        && (g.is_a(id, "desktop.press-button") || id == "desktop.button")
    {
        return true;
    }
    false
}

/// Reads a request that presses a number on the calculator's keys into the
/// digits to press ("press 77832 on the calculator" → "77832"); `None` for
/// anything else.
pub fn calc_press_sequence(clause: &str) -> Option<String> {
    let m = calc_press_re().captures(clause.trim())?;
    Some(m[1].to_string())
}

/// Names the calculator key a request about a function works ("fn.square-root"
/// → the √ key), "" when the request is not about one. The key itself, a
/// kind of it, or the function it does (a function is done by pressing its
/// key: fn.square-root means desktop.button-op-sqrt).
pub(crate) fn calc_unary_key_concept(g: &Graph, id: &str, res: &Resolution) -> String {
    let direct: [(&str, &str); 6] = [
        ("desktop.button-op-sqrt", "desktop.button-op-sqrt"),
        ("desktop.button-op-percent", "desktop.button-op-percent"),
        ("desktop.button-op-negate", "desktop.button-op-negate"),
        ("desktop.button-op-all-clear", "desktop.button-op-all-clear"),
        ("desktop.button-op-clear", "desktop.button-op-clear"),
        ("desktop.button-op-backspace", "desktop.button-op-backspace"),
    ];
    let via_function: [(&str, &str); 6] = [
        ("fn.square-root", "desktop.button-op-sqrt"),
        ("fn.percent", "desktop.button-op-percent"),
        ("fn.negate", "desktop.button-op-negate"),
        ("fn.all-clear", "desktop.button-op-all-clear"),
        ("fn.clear-entry", "desktop.button-op-clear"),
        ("fn.backspace", "desktop.button-op-backspace"),
    ];
    for cand in [id, res.act_on.as_str(), res.concept_id.as_str()] {
        if cand.is_empty() {
            continue;
        }
        for (key, k) in direct {
            if cand == key {
                return k.to_string();
            }
        }
        for (key, k) in direct {
            if cand != key && g.is_a(cand, key) {
                return k.to_string();
            }
        }
        for (f, k) in via_function {
            if cand == f {
                return k.to_string();
            }
        }
        // A function the graph says is done by pressing one of these keys.
        for e in g.out(cand, REL_MEANS) {
            for (key, k) in direct {
                if e.to == key {
                    return k.to_string();
                }
            }
        }
    }
    String::new()
}

/// What pressing a key does to the number shown: the value expected, or (ok
/// false) nothing fixed — the calculator's own answer is reported.
pub fn calc_key_effect(key: &str, display: &str, v: f64) -> (f64, bool, String) {
    match key {
        "desktop.button-op-sqrt" => {
            if v < 0.0 {
                return (
                    0.0,
                    false,
                    "a negative number has no square root".to_string(),
                );
            }
            (v.sqrt(), true, format!("the square root of {display}"))
        }
        "desktop.button-op-negate" => (-v, true, format!("{display} with the other sign")),
        "desktop.button-op-all-clear" | "desktop.button-op-clear" => {
            (0.0, true, "cleared".to_string())
        }
        "desktop.button-op-backspace" => {
            let mut d = display.trim_start_matches('-').to_string();
            if d.contains('.') {
                d = d.trim_end_matches('0').to_string();
            }
            if d.chars().count() > 1 {
                d.pop();
            } else {
                d = "0".to_string();
            }
            let Ok(mut f) = d.parse::<f64>() else {
                return (0.0, false, String::new());
            };
            if display.starts_with('-') && f != 0.0 {
                f = -f;
            }
            (f, true, "the last digit deleted".to_string())
        }
        _ => (0.0, false, String::new()),
    }
}

fn calc_key_operand_re() -> &'static Regex {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:\bof\s+|\broot\s+|\bsqrt\s+|\bnegate\s+|\bsquare\s+root\s+|^)\s*(-?[0-9]+(?:\.[0-9]+)?)\s*[?.!]*$")
            .expect("static regex")
    });
    &RE
}

fn calc_unary_key_request_re() -> &'static Regex {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:please\s+)?(?:(?:calculate|compute|get|do|take|press|hit|push|what\s+is|what's|what\s+does)\s+)?(?:the\s+)?(square\s+root|sqrt|root|percent|percentage|negate|change\s+sign|plus\s+minus|\+/-|%|√)(?:\s+(?:of|key|button))?(?:\s+(-?[0-9]+(?:\.[0-9]+)?))?(?:\s+(?:the\s+)?(?:number|value|display|result|it|shown|on the calculator|on the calc))?\s*[?.!]*$")
            .expect("static regex")
    });
    &RE
}

/// Reads a request that is only one of the calculator's keys, with or
/// without a number ("square root of 16", "sqrt 81", "press percent",
/// "negate") into the key's concept; "" for anything else.
pub fn calc_unary_key_request(request: &str) -> String {
    let Some(m) = calc_unary_key_request_re().captures(request.trim()) else {
        return String::new();
    };
    match m[1].to_lowercase().as_str() {
        "square root" | "sqrt" | "root" | "√" => "desktop.button-op-sqrt".to_string(),
        "percent" | "percentage" | "%" => "desktop.button-op-percent".to_string(),
        _ => "desktop.button-op-negate".to_string(),
    }
}

/// The number a request about a calculator key names ("square root of 16",
/// "negate 5", "what is the square root of 144?"): "" when the number shown
/// is meant.
pub fn calc_key_operand(request: &str) -> String {
    match calc_key_operand_re().captures(request.trim()) {
        Some(m) => m[1].to_string(),
        None => String::new(),
    }
}

/// The keyboard's way to press a key the pixels did not find on a calculator
/// (galculator's own shortcuts; a clear is Escape everywhere).
pub(crate) fn calc_key_keyboard(key: &str, display: &str) -> String {
    match key {
        "desktop.button-op-sqrt" => "r".to_string(),
        "desktop.button-op-percent" => "shift+5".to_string(),
        "desktop.button-op-all-clear" | "desktop.button-op-clear" => "Escape".to_string(),
        "desktop.button-op-backspace" => "BackSpace".to_string(),
        "desktop.button-op-negate" => {
            // No key of its own: the number is entered again with the other
            // sign (0 − n is −n).
            if !display.starts_with('-') {
                return "minus".to_string();
            }
            String::new()
        }
        _ => String::new(),
    }
}

/// Reports whether a key's operand is the display itself even when the
/// request names a number ("press percent" after a number is on the display):
/// the clear and backspace keys.
pub(crate) fn calculator_display_only(key: &str) -> bool {
    key == "desktop.button-op-all-clear"
        || key == "desktop.button-op-clear"
        || key == "desktop.button-op-backspace"
}

pub(crate) fn num_or(s: &str, def: f64) -> f64 {
    s.parse::<f64>().unwrap_or(def)
}

/// Reports whether two numbers are equal within rounding noise.
pub fn almost_equal(a: f64, b: f64) -> bool {
    let d = (a - b).abs();
    d < 1e-6 || d < 1e-9 * a.max(b).max(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calc_expr_variants() {
        let yes: &[(&str, &str)] = &[
            ("calculate 5 + 5", "5+5"),
            ("calc how much 5 * 5", "5*5"),
            ("calc how much is 5 * 5", "5*5"),
            ("how much is 5 * 5", "5*5"),
            ("how much 5 * 5", "5*5"),
            ("calculate how much is 5 * 5", "5*5"),
            ("how much is 5 times 5", "5*5"),
            ("how much is 12 / 3", "12/3"),
            ("what is 12 / 3", "12/3"),
            ("press 4 + 4", "4+4"),
            ("how much is 5 * 5?", "5*5"),
        ];
        for (input, want) in yes {
            assert_eq!(
                calc_expr(input).as_deref(),
                Some(*want),
                "calc_expr({input:?})"
            );
        }
        for input in [
            "open calc",
            "open calculator",
            "open 3 calculators",
            "how much does the calculator cost",
            "calculate the area of 5 x 5",
            "change background to random color",
            "how much is it",
        ] {
            assert_eq!(
                calc_expr(input),
                None,
                "calc_expr({input:?}) should not be a calculation"
            );
        }
    }

    #[test]
    fn calc_expr_percent_and_unary_minus() {
        let yes: &[(&str, f64)] = &[
            ("how much is 10 percent of 50", 5.0),
            ("calculate 25 percent", 0.25),
            ("200 plus 15 percent", 230.0),
            ("200 - 15%", 170.0),
            ("calculate -5 + 3", -2.0),
            ("what is -5 + 3", -2.0),
            ("calculate 3 * -2", -6.0),
            ("compute 5 - -3", 8.0),
            ("calculate 2 + 2", 4.0),
            ("press 12 plus 34 on the calculator", 46.0),
            ("how much is 12 / 3", 4.0),
        ];
        for (input, want) in yes {
            let Some(expr) = calc_expr(input) else {
                panic!("calc_expr({input:?}) = false; want a calculation");
            };
            let got = calc_value(&expr);
            assert!(
                got.map(|v| almost_equal(v, *want)).unwrap_or(false),
                "calc_expr({input:?}) = {expr:?} → {got:?}; want {want}"
            );
        }
        for input in [
            "press 77832 on the calculator",
            "type 100 on the calc",
            "enter 42 on the calculator",
            "open 3 calculators",
            "how much does the calculator cost",
            "calculate 5 +",
            "press escape",
            "open the calculator",
            "calculate the area of 5 x 5",
        ] {
            assert_eq!(
                calc_expr(input),
                None,
                "calc_expr({input:?}) should not be a calculation"
            );
        }
        // A number pressed after a key lead is still pressed, not calculated.
        assert_eq!(
            calc_press_sequence("type 100 on the calc").as_deref(),
            Some("100")
        );
    }

    #[test]
    fn calc_value_unary_minus() {
        for (expr, want) in [
            ("-5+3", -2.0),
            ("3*-2", -6.0),
            ("5--3", 8.0),
            ("-2.5*4", -10.0),
            ("+7-2", 5.0),
            ("-0.5", -0.5),
            ("10/4", 2.5),
            ("2+3*4", 14.0),
        ] {
            let got = calc_value(expr);
            assert!(
                got.map(|v| almost_equal(v, want)).unwrap_or(false),
                "calc_value({expr:?}) = {got:?}; want {want}"
            );
        }
        for expr in ["-", "5+", "3--", "*2", "", "5/0", "abc"] {
            assert_eq!(calc_value(expr), None, "calc_value({expr:?}) should fail");
        }
    }

    #[test]
    fn calc_press_sequence_reads_a_number_pressed_on_the_calculator() {
        for (input, want) in [
            ("press 77832 on the calculator", "77832"),
            ("press 5 on the calculator", "5"),
            ("type 123 on the calc", "123"),
            ("enter 42.5 on the calculator", "42.5"),
            ("press 77832", "77832"),
        ] {
            assert_eq!(
                calc_press_sequence(input).as_deref(),
                Some(want),
                "calc_press_sequence({input:?})"
            );
        }
        for input in [
            "press 12 plus 34 on the calculator",
            "press 4 + 4",
            "clear the calculator",
            "press escape",
        ] {
            assert_eq!(
                calc_press_sequence(input),
                None,
                "calc_press_sequence({input:?})"
            );
        }
        // An expression pressed on the calculator is a calculation, the
        // calculator being where the keys are pressed, not part of it.
        assert_eq!(
            calc_expr("press 12 plus 34 on the calculator").as_deref(),
            Some("12+34")
        );
        assert_eq!(
            calc_expr("press 4 + 4 on the calculator").as_deref(),
            Some("4+4")
        );
    }

    #[test]
    fn unary_key_requests_name_their_key() {
        for (text, want_key, want_operand) in [
            ("take the square root", "desktop.button-op-sqrt", ""),
            ("square root of 16", "desktop.button-op-sqrt", "16"),
            (
                "what is the square root of 144",
                "desktop.button-op-sqrt",
                "144",
            ),
            (
                "calculate the square root of 2",
                "desktop.button-op-sqrt",
                "2",
            ),
            ("press percent", "desktop.button-op-percent", ""),
            (
                "press plus minus on the calculator",
                "desktop.button-op-negate",
                "",
            ),
            ("negate the number", "desktop.button-op-negate", ""),
            ("compute sqrt of 81", "desktop.button-op-sqrt", "81"),
            (
                "take the square root of the result",
                "desktop.button-op-sqrt",
                "",
            ),
        ] {
            assert_eq!(
                calc_unary_key_request(text),
                want_key,
                "calc_unary_key_request({text:?})"
            );
            assert_eq!(
                calc_key_operand(text),
                want_operand,
                "calc_key_operand({text:?})"
            );
        }
        for text in [
            "open the calculator",
            "calculate 5 + 5",
            "what is the square root of this",
        ] {
            assert_eq!(
                calc_unary_key_request(text),
                "",
                "calc_unary_key_request({text:?})"
            );
        }
    }

    #[test]
    fn key_effects_and_keyboard_names() {
        let (v, ok, _) = calc_key_effect("desktop.button-op-sqrt", "16", 16.0);
        assert!(ok && v == 4.0);
        let (v, ok, _) = calc_key_effect("desktop.button-op-negate", "7", 7.0);
        assert!(ok && v == -7.0);
        let (_, ok, why) = calc_key_effect("desktop.button-op-sqrt", "-4", -4.0);
        assert!(
            !ok && !why.is_empty(),
            "the square root of a negative number must be refused"
        );
        let (_, ok, _) = calc_key_effect("desktop.button-op-percent", "200", 200.0);
        assert!(!ok, "the percent key's meaning is the calculator's own");
        let (v, ok, _) = calc_key_effect("desktop.button-op-backspace", "123", 123.0);
        assert!(ok && v == 12.0);
        let (v, ok, _) = calc_key_effect("desktop.button-op-backspace", "-5", -5.0);
        assert!(ok && v == 0.0, "backspace(-5) = {v}");
        let (v, ok, _) = calc_key_effect("desktop.button-op-all-clear", "123", 123.0);
        assert!(ok && v == 0.0);
        assert_eq!(calc_key_keyboard("desktop.button-op-sqrt", "16"), "r");
        assert_eq!(
            calc_key_keyboard("desktop.button-op-percent", "16"),
            "shift+5"
        );
        assert_eq!(
            calc_key_keyboard("desktop.button-op-all-clear", "16"),
            "Escape"
        );
        assert_eq!(
            calc_key_keyboard("desktop.button-op-backspace", "16"),
            "BackSpace"
        );
        assert_eq!(calc_key_keyboard("desktop.button-op-negate", "16"), "minus");
        assert_eq!(calc_key_keyboard("desktop.button-op-negate", "-16"), "");
    }

    #[test]
    fn format_calc_shows_whole_numbers_plainly() {
        assert_eq!(format_calc(0.0), "0");
        assert_eq!(format_calc(4.0), "4");
        assert_eq!(format_calc(-2.0), "-2");
        assert_eq!(format_calc(0.25), "0.25");
        assert_eq!(format_calc(13.0), "13");
        assert_eq!(format_calc(-0.5), "-0.5");
    }

    #[test]
    fn compare_results_answers_the_biggest_or_smallest() {
        let results = vec![
            CalcResult {
                expr: "5+5".into(),
                value: 10.0,
                display: "10".into(),
                verified: true,
            },
            CalcResult {
                expr: "3*3".into(),
                value: 9.0,
                display: "9".into(),
                verified: true,
            },
        ];
        assert_eq!(
            compare_results(&results, "which one is bigger"),
            "Of 5+5 = 10, 3*3 = 9, the biggest is 5+5 = 10."
        );
        assert_eq!(
            compare_results(&results, "which is smaller"),
            "Of 5+5 = 10, 3*3 = 9, the smallest is 3*3 = 9."
        );
        assert_eq!(compare_results(&[], "compare"), "");
    }

    #[test]
    fn xdotool_keys_names_each_character() {
        assert_eq!(xdotool_keys("5+5"), Some("5 shift+equal 5".to_string()));
        assert_eq!(xdotool_keys("12/3"), Some("1 2 slash 3".to_string()));
        assert_eq!(
            xdotool_keys("-2*3.5"),
            Some("minus 2 shift+8 3 period 5".to_string())
        );
        assert_eq!(xdotool_keys("a+b"), None);
        assert_eq!(xdotool_keys(" "), None);
        assert_eq!(xdotool_keys(""), None);
    }

    #[test]
    fn calculator_concept_matches_the_calculator_ids_only() {
        let g = Graph::default();
        assert!(calculator_concept(&g, "app.calculator"));
        assert!(calculator_concept(&g, "desktop.calculator"));
        assert!(calculator_concept(&g, "calc.display"));
        // A key of the pad is the calculator only when the graph says it is a
        // button; a bare "desktop.button-…" id is not one.
        assert!(!calculator_concept(&g, "desktop.button-digit-7"));
        assert!(!calculator_concept(&g, "desktop.terminal"));
        assert!(!calculator_concept(&g, ""));
        g.add_edge(
            "desktop.button-digit-7",
            "desktop.press-button",
            REL_IS_A,
            0.95,
            Default::default(),
        );
        assert!(calculator_concept(&g, "desktop.button-digit-7"));
        // A kind of the calculator is the calculator too.
        g.add_edge(
            "app.galcalculator",
            "app.calculator",
            REL_IS_A,
            0.95,
            Default::default(),
        );
        assert!(calculator_concept(&g, "app.galcalculator"));
    }

    #[test]
    fn calc_key_concepts_name_the_pad_keys() {
        assert_eq!(calc_key_concept("+"), "desktop.button-op-plus");
        assert_eq!(calc_key_concept("-"), "desktop.button-op-minus");
        assert_eq!(calc_key_concept("*"), "desktop.button-op-multiply");
        assert_eq!(calc_key_concept("/"), "desktop.button-op-divide");
        assert_eq!(calc_key_concept("."), "desktop.button-op-decimal");
        assert_eq!(calc_key_concept("="), "desktop.button-op-equals");
        assert_eq!(calc_key_concept("clear"), "desktop.button-op-all-clear");
        assert_eq!(calc_key_concept("7"), "desktop.button-digit-7");
        assert_eq!(calc_key_concept("x"), "");
        assert_eq!(calc_key_concept("12"), "");
    }

    #[test]
    fn display_only_keys_ignore_a_named_operand() {
        assert!(calculator_display_only("desktop.button-op-all-clear"));
        assert!(calculator_display_only("desktop.button-op-clear"));
        assert!(calculator_display_only("desktop.button-op-backspace"));
        assert!(!calculator_display_only("desktop.button-op-sqrt"));
        assert_eq!(num_or("12.5", 0.0), 12.5);
        assert_eq!(num_or("x", 7.0), 7.0);
    }
}

/// The understanding_test.go cases of the calculator expression reader.
#[cfg(test)]
mod calc_expr_tests {
    use super::*;

    /// Two-word operators ("divided by", "multiplied by", "times").
    ///
    /// Go: `TestCalcExprTwoWordOperators` (understanding_test.go).
    #[test]
    fn calc_expr_two_word_operators() {
        for (text, want) in [
            ("compute 144 divided by 12", "144/12"),
            ("calculate 6 multiplied by 7", "6*7"),
            ("what is 20 divided by 4", "20/4"),
            ("compute 23 times 7", "23*7"),
        ] {
            match calc_expr(text) {
                Some(got) => assert_eq!(got, want, "calcExpr({text:?})"),
                None => panic!("calcExpr({text:?}) = None, want {want:?}"),
            }
        }
    }
}

/// The calculator's own end-to-end tests (Go: calc_work_test.go and
/// calculator_fixes_test.go).
#[cfg(test)]
mod calc_work_tests {
    use super::*;
    use crate::test_support::*;

    use std::sync::Arc;
    use std::sync::Mutex;
    use std::time::Duration;

    // ---- the synthetic calculator desktop (Go: close_scoped_test.go's
    // fakeDesktop + calculator_fixes_test.go's calcActuator) ----------------

    #[derive(Clone, Debug)]
    struct CalcWin {
        id: u32,
        title: String,
        class: String,
        instance: String,
        rect: Rect,
        minimized: bool,
    }

    impl CalcWin {
        fn new(id: u32, title: &str, class: &str, instance: &str, rect: Rect) -> CalcWin {
            CalcWin {
                id,
                title: title.into(),
                class: class.into(),
                instance: instance.into(),
                rect,
                minimized: false,
            }
        }
        fn xcalc(id: u32, rect: Rect) -> CalcWin {
            CalcWin::new(id, "Calculator", "XCalc", "xcalc", rect)
        }
    }

    #[derive(Default)]
    struct CalcDesktop {
        wins: Vec<CalcWin>,
    }

    impl CalcDesktop {
        fn new(wins: Vec<CalcWin>) -> Arc<Mutex<CalcDesktop>> {
            Arc::new(Mutex::new(CalcDesktop { wins }))
        }
        fn screen(&self) -> Arc<Frame> {
            let mut sc = new_synth_screen(1920, 1080).with_panel();
            for w in &self.wins {
                if !w.minimized {
                    sc = sc.with_window(w.rect);
                }
            }
            Arc::new(sc.img)
        }
        fn windows_json(&self) -> String {
            let wins: Vec<serde_json::Value> = self
                .wins
                .iter()
                .map(|w| {
                    serde_json::json!({
                        "id": w.id,
                        "title": w.title,
                        "class": w.class,
                        "instance": w.instance,
                        "visible": !w.minimized,
                        "state": if w.minimized { vec!["_NET_WM_STATE_HIDDEN"] } else { Vec::<&str>::new() },
                        "position": {"x": w.rect.x0, "y": w.rect.y0},
                        "size": {"width": w.rect.w(), "height": w.rect.h()},
                        "windowType": "NORMAL",
                    })
                })
                .collect();
            serde_json::json!({"windows": wins}).to_string()
        }
        fn remove(&mut self, id: u32) -> bool {
            if let Some(i) = self.wins.iter().position(|w| w.id == id) {
                self.wins.remove(i);
                true
            } else {
                false
            }
        }
        fn has(&self, id: u32) -> bool {
            self.wins.iter().any(|w| w.id == id)
        }
        fn calc_wins(&self) -> usize {
            self.wins
                .iter()
                .filter(|w| w.class == "XCalc" || w.title.to_lowercase().contains("calculator"))
                .count()
        }
        /// The rectangle the synthetic screen draws a window's close button
        /// in (the rightmost of the three header buttons).
        fn close_button_rect(r: Rect) -> Rect {
            Rect::new(r.x1 - 32, r.y0 + 2, r.x1 - 4, r.y0 + 26)
        }
        /// Applies a click: on a visible window's close button that window
        /// closes, anywhere else nothing happens.
        fn on_click(&mut self, x: i32, y: i32) {
            let mut hit = None;
            for w in &self.wins {
                if w.minimized {
                    continue;
                }
                if CalcDesktop::close_button_rect(w.rect)
                    .pad(2)
                    .contains_point(x, y)
                {
                    hit = Some(w.id);
                    break;
                }
            }
            if let Some(id) = hit {
                self.remove(id);
            }
        }
        /// Applies a window-manager close command by window id.
        fn on_command(&mut self, cmd: &str) {
            const WMCTRL: &str = "wmctrl -i -c 0x";
            if let Some(i) = cmd.find(WMCTRL) {
                let rest = &cmd[i + WMCTRL.len()..];
                let hex: String = rest.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
                if let Ok(id) = u32::from_str_radix(&hex, 16) {
                    self.remove(id);
                }
            }
            const XDOTOOL: &str = "xdotool windowclose ";
            if let Some(i) = cmd.find(XDOTOOL) {
                let rest = &cmd[i + XDOTOOL.len()..];
                let num: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
                if let Ok(id) = num.parse::<u32>() {
                    self.remove(id);
                }
            }
        }
    }

    type OnRun = Arc<dyn Fn(&str) + Send + Sync>;

    /// `calcActuator` drives the fake desktop for the calculator tests: a
    /// launch command may add a window (onRun), a click may close one (the
    /// desktop), and every action is recorded for the assertions.
    struct CalcActuator {
        desk: Arc<Mutex<CalcDesktop>>,
        clicks: Mutex<Vec<(i32, i32)>>,
        commands: Mutex<Vec<String>>,
        keys: Mutex<Vec<String>>,
        on_run: Mutex<Option<OnRun>>,
    }

    impl CalcActuator {
        fn new(desk: Arc<Mutex<CalcDesktop>>) -> Arc<CalcActuator> {
            Arc::new(CalcActuator {
                desk,
                clicks: Mutex::new(Vec::new()),
                commands: Mutex::new(Vec::new()),
                keys: Mutex::new(Vec::new()),
                on_run: Mutex::new(None),
            })
        }
        fn clicks(&self) -> Vec<(i32, i32)> {
            self.clicks.lock().unwrap().clone()
        }
        fn commands(&self) -> Vec<String> {
            self.commands.lock().unwrap().clone()
        }
        fn keys(&self) -> Vec<String> {
            self.keys.lock().unwrap().clone()
        }
        fn set_on_run(&self, f: impl Fn(&str) + Send + Sync + 'static) {
            *self.on_run.lock().unwrap() = Some(Arc::new(f));
        }
    }

    impl Actuator for CalcActuator {
        fn click(&self, _ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
            self.clicks.lock().unwrap().push((x, y));
            self.desk.lock().unwrap().on_click(x, y);
            Ok(())
        }
        fn double_click(&self, ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
            self.click(ctx, x, y)
        }
        fn right_click(&self, ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
            self.click(ctx, x, y)
        }
        fn move_to(&self, _ctx: &Ctx, _x: i32, _y: i32) -> anyhow::Result<()> {
            Ok(())
        }
        fn type_text(&self, _ctx: &Ctx, _text: &str) -> anyhow::Result<()> {
            Ok(())
        }
        fn tap_key(&self, _ctx: &Ctx, key: &str, mods: Option<&[String]>) -> anyhow::Result<()> {
            let mut parts: Vec<String> = Vec::new();
            if let Some(m) = mods {
                parts.extend(m.iter().cloned());
            }
            parts.push(key.to_string());
            self.keys.lock().unwrap().push(parts.join("+"));
            Ok(())
        }
        fn scroll(&self, _ctx: &Ctx, _x: i32, _y: i32, _amount: i32) -> anyhow::Result<()> {
            Ok(())
        }
        fn drag_to(
            &self,
            _ctx: &Ctx,
            _x0: i32,
            _y0: i32,
            _x1: i32,
            _y1: i32,
        ) -> anyhow::Result<()> {
            Ok(())
        }
        fn run(&self, _ctx: &Ctx, command: &str) -> anyhow::Result<()> {
            self.commands.lock().unwrap().push(command.to_string());
            self.desk.lock().unwrap().on_command(command);
            let f = self.on_run.lock().unwrap().clone();
            if let Some(f) = f {
                f(command);
            }
            Ok(())
        }
        fn run_sync(&self, ctx: &Ctx, command: &str) -> anyhow::Result<()> {
            self.run(ctx, command)
        }
    }

    /// `calcLaunchActuator` adds one calculator window each time a program
    /// that opens a calculator is started.
    fn calc_launch_actuator(desk: Arc<Mutex<CalcDesktop>>) -> Arc<CalcActuator> {
        let act = CalcActuator::new(desk.clone());
        let next = Arc::new(Mutex::new(0u32));
        let d = desk.clone();
        act.set_on_run(move |cmd: &str| {
            if !cmd.contains("calc") {
                return;
            }
            let mut n = next.lock().unwrap();
            *n += 1;
            let id = 100 + *n;
            d.lock()
                .unwrap()
                .wins
                .push(CalcWin::xcalc(id, Rect::new(700, 300, 900, 600)));
        });
        act
    }

    /// `geomActuator` applies the window manager's geometry command
    /// (wmctrl -e) to the fake desktop: placing a window really moves it
    /// there.
    struct GeomActuator {
        inner: Arc<CalcActuator>,
    }

    impl Actuator for GeomActuator {
        fn click(&self, ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
            self.inner.click(ctx, x, y)
        }
        fn double_click(&self, ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
            self.inner.double_click(ctx, x, y)
        }
        fn right_click(&self, ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
            self.inner.right_click(ctx, x, y)
        }
        fn move_to(&self, ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
            self.inner.move_to(ctx, x, y)
        }
        fn type_text(&self, ctx: &Ctx, text: &str) -> anyhow::Result<()> {
            self.inner.type_text(ctx, text)
        }
        fn tap_key(&self, ctx: &Ctx, key: &str, mods: Option<&[String]>) -> anyhow::Result<()> {
            self.inner.tap_key(ctx, key, mods)
        }
        fn scroll(&self, ctx: &Ctx, x: i32, y: i32, amount: i32) -> anyhow::Result<()> {
            self.inner.scroll(ctx, x, y, amount)
        }
        fn drag_to(&self, ctx: &Ctx, x: i32, y: i32, to_x: i32, to_y: i32) -> anyhow::Result<()> {
            self.inner.drag_to(ctx, x, y, to_x, to_y)
        }
        fn run(&self, ctx: &Ctx, command: &str) -> anyhow::Result<()> {
            self.inner.run(ctx, command);
            // wmctrl -i -r 0x<id> -e 0,<x>,<y>,<w>,<h>
            if let Some(i) = command.find("wmctrl -i -r 0x") {
                let rest = &command[i + "wmctrl -i -r 0x".len()..];
                let hex: String = rest.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
                if let Some(j) = command.find(" -e 0,") {
                    let nums: Vec<i32> = command[j + " -e 0,".len()..]
                        .split(',')
                        .filter_map(|s| {
                            s.split_whitespace()
                                .next()
                                .and_then(|n| n.parse::<i32>().ok())
                        })
                        .collect();
                    if nums.len() >= 4
                        && let Ok(id) = u32::from_str_radix(&hex, 16)
                    {
                        let (x, y, w, h) = (nums[0], nums[1], nums[2], nums[3]);
                        if let Some(win) = self
                            .inner
                            .desk
                            .lock()
                            .unwrap()
                            .wins
                            .iter_mut()
                            .find(|w| w.id == id)
                        {
                            win.rect = Rect::new(x, y, x + w, y + h);
                        }
                    }
                }
            }
            Ok(())
        }
        fn run_sync(&self, ctx: &Ctx, command: &str) -> anyhow::Result<()> {
            self.run(ctx, command)
        }
    }

    fn calc_desk_runner(
        s: &Arc<Space>,
        desk: Arc<Mutex<CalcDesktop>>,
        act: Arc<dyn Actuator>,
        request: &str,
        windows: Option<Arc<dyn Fn() -> String + Send + Sync>>,
    ) -> (Arc<FakeReporter>, Runner) {
        let rep = FakeReporter::new();
        let d = desk.clone();
        let d2 = desk.clone();
        let win_fn: Arc<dyn Fn() -> String + Send + Sync> =
            windows.unwrap_or_else(move || Arc::new(move || d2.lock().unwrap().windows_json()));
        let r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "calc-test".into(),
            request: request.to_string(),
            reporter: Some(rep.clone()),
            actuator: Some(act),
            no_sentinel: true,
            capture: Some(Arc::new(move |_ctx: &Ctx| Ok(d.lock().unwrap().screen()))),
            windows: Some(Arc::new(move |_ctx: &Ctx| Ok(win_fn()))),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(2),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(120),
            ..Default::default()
        });
        (rep, r)
    }

    fn run_calc_request(
        s: &Arc<Space>,
        desk: Arc<Mutex<CalcDesktop>>,
        act: Arc<CalcActuator>,
        request: &str,
    ) -> (Arc<FakeReporter>, Runner) {
        let (rep, mut r) = calc_desk_runner(s, desk, act, request, None);
        let _ = r.run(&Ctx::background());
        (rep, r)
    }

    // ---- the machine's clock and the calc display reader -------------------

    /// `drawCalcScreen` draws a calculator window with a display reading
    /// `display` and a dark keypad under it, so the display's light box is
    /// found where it is and the digits read back as drawn.
    fn draw_calc_screen(display: &str) -> (Arc<Frame>, Rect, Rect) {
        let win = Rect::new(700, 300, 1100, 800);
        let mut img = new_synth_screen(1920, 1080)
            .with_panel()
            .with_window(win)
            .img;
        let dark = [0x30, 0x30, 0x30, 0xff];
        let white = [0xff, 0xff, 0xff, 0xff];
        // Dark margin inside the window, a white display box, a dark keypad.
        fill(
            &mut img,
            Rect::new(win.x0 + 2, win.y0 + 34, win.x1 - 2, win.y1 - 2),
            dark,
        );
        let disp = Rect::new(win.x0 + 20, win.y0 + 50, win.x1 - 20, win.y0 + 150);
        fill(&mut img, disp, white);
        // The keys: light blocks so the display's light box ends at its border.
        for row in 0..4 {
            for col in 0..4 {
                let x0 = win.x0 + 20 + col * 95;
                let y0 = win.y0 + 170 + row * 80;
                fill(
                    &mut img,
                    Rect::new(x0, y0, x0 + 80, y0 + 65),
                    [0x90, 0x90, 0x90, 0xff],
                );
            }
        }
        draw_calc_digits(&mut img, disp, display);
        (Arc::new(img), win, disp)
    }

    /// `drawCalcDigits` writes a number right-aligned in a display box.
    fn draw_calc_digits(img: &mut Frame, disp: Rect, text: &str) {
        if text.is_empty() {
            return;
        }
        let size = 30.0f32;
        let width = text.chars().count() as i32 * 18;
        let mut x = disp.x1 - 16 - width;
        if x < disp.x0 + 8 {
            x = disp.x0 + 8;
        }
        let baseline = disp.y0 + (disp.h() + 20) / 2;
        draw_text_at(img, text, size, x, baseline, [0, 0, 0, 255]);
    }

    fn calc_session_wins(win: Rect) -> String {
        format!(
            r#"{{"windows":[{{"id":42,"title":"Calculator","class":"XCalc","instance":"xcalc","type":"normal","state":[],"x":{},"y":{},"width":{},"height":{}}}]}}"#,
            win.x0,
            win.y0,
            win.w(),
            win.h()
        )
    }

    /// A fake Session that reads and acts on a synthetic desktop, and records
    /// the input a calculation sends.
    struct CalcTestSession {
        img: Arc<dyn Fn() -> Arc<Frame> + Send + Sync>,
        wins: Arc<dyn Fn() -> String + Send + Sync>,
        act: Option<Arc<dyn Actuator>>,
    }

    impl Session for CalcTestSession {
        fn capture_screenshot(&self, _ctx: &Ctx) -> anyhow::Result<Arc<Frame>> {
            Ok((self.img)())
        }
        fn windows_json(&self, _ctx: &Ctx) -> anyhow::Result<String> {
            Ok((self.wins)())
        }
        fn cursor_position(&self) -> (i32, i32) {
            (0, 0)
        }
        fn task_actuator(&self) -> Option<Arc<dyn Actuator>> {
            self.act.clone()
        }
        fn is_host(&self) -> bool {
            false
        }
    }

    /// `runCalcSessionTask` runs one request on a synthetic calculator desktop
    /// whose display reads `display`, returning the reporter's end state, what
    /// was sent to the calculator, and the engine's error (a task that fails
    /// honestly returns one).
    fn run_calc_session_task(
        display: &str,
        message: &str,
    ) -> (Arc<FakeReporter>, Arc<CalcActuator>, anyhow::Result<()>) {
        let (img, win, _) = draw_calc_screen(display);
        let act = CalcActuator::new(CalcDesktop::new(Vec::new()));
        let wins = calc_session_wins(win);
        let sess = CalcTestSession {
            img: Arc::new(move || img.clone()),
            wins: Arc::new(move || wins.clone()),
            act: Some(act.clone()),
        };
        let s = new_test_space();
        set_default(Some(s.clone()));
        let rep = FakeReporter::new();
        let mut task = Task {
            id: "calc-work".into(),
            message: message.into(),
            ..Default::default()
        };
        let deps = Dependencies {
            reporter: Some(rep.clone()),
            session: Some(Arc::new(sess)),
            ..Default::default()
        };
        let err = Engine::new().run(&Ctx::background(), &mut task, &deps);
        set_default(None);
        s.stop_crash_watch();
        (rep, act, err)
    }

    // ---- the tests ---------------------------------------------------------

    /// "clear the calculator" is the calculator's own clear action on the
    /// calculator (its display is where the clear is seen)
    /// (Go: TestClearCalculatorResolvesToClear).
    #[test]
    fn clear_calculator_resolves_to_clear() {
        let s = new_test_space();
        let g = s.graph();
        let res = resolve_local(g, "clear the calculator").expect("clear the calculator resolves");
        assert_eq!(res.action_id, "act.clear");
        assert!(
            calculator_concept(g, &res.act_on) || calculator_concept(g, &res.concept_id),
            "clear the calculator resolved to {:?}/{:?}, not the calculator",
            res.act_on,
            res.concept_id
        );
        assert!(calculator_concept(g, "app.calculator"));
        assert!(calculator_concept(g, "desktop.calculator"));
        assert!(!calculator_concept(g, "desktop.terminal"));
    }

    /// A calculator window (a big light surface with rows of large text on its
    /// keypad) is not a lock screen: a big text or a field inside an
    /// application window is the window's own, not a lock screen's clock or
    /// password field — while the same big text over the bare desktop still is
    /// one (Go: TestCalculatorWindowIsNotALockScreen).
    #[test]
    fn calculator_window_is_not_a_lock_screen() {
        let s = new_test_space();
        let img = new_synth_screen(1920, 1080).img; // a bare uniform desktop
        let label = Rect::new(886, 649, 1172, 680);
        let big = Evidence {
            concept_id: "desktop.label".into(),
            prober_id: "pixel.text".into(),
            conf: 0.8,
            rect: label,
            details: std::collections::HashMap::from([(
                "text".to_string(),
                serde_json::json!("789/sqrt"),
            )]),
            ..Default::default()
        };
        // Inside a window: the window's own text, not a lock screen.
        let obs = s.new_observation(
            Some(Arc::new(img.clone())),
            r#"{"windows":[]}"#,
            Point::default(),
            true,
            Duration::ZERO,
        );
        obs.add(Evidence {
            concept_id: C_WINDOW.into(),
            prober_id: "pixel.window".into(),
            conf: 0.95,
            rect: Rect::new(849, 425, 1200, 836),
            ..Default::default()
        });
        obs.add(big.clone());
        let scope = Scope {
            space: Some(s.clone()),
            concept_id: "de.lock-screen".into(),
            ..Default::default()
        };
        let evs = probe(&LockScreenProber, &obs, scope.clone());
        assert!(
            evs.is_empty(),
            "a calculator window was taken for a lock screen: {evs:?}"
        );
        // The same big text on the bare desktop (no window): a lock screen.
        let obs2 = s.new_observation(
            Some(Arc::new(img)),
            r#"{"windows":[]}"#,
            Point::default(),
            true,
            Duration::ZERO,
        );
        obs2.add(big);
        let evs = probe(&LockScreenProber, &obs2, scope);
        assert!(
            !evs.is_empty(),
            "a big centred text over the desktop was not taken for a lock screen"
        );
    }

    /// "clear the calculator" presses the clear key (or the keyboard's Escape)
    /// on the calculator and verifies its display reads 0
    /// (Go: TestClearCalculatorShowsZero).
    #[test]
    fn clear_calculator_shows_zero() {
        let (rep, act, err) = run_calc_session_task("0", "clear the calculator");
        if let Err(e) = err {
            panic!("clear the calculator: {e}");
        }
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {:?} ({:?})",
            rep.status(),
            rep.detail()
        );
        assert!(
            rep.detail().contains('0'),
            "detail = {:?}, want the cleared display (0)",
            rep.detail()
        );
        assert!(
            !act.clicks().is_empty() || !act.commands().is_empty(),
            "nothing was sent to the calculator: clicks={:?} commands={:?}",
            act.clicks(),
            act.commands()
        );
    }

    /// "press 77832 on the calculator" presses every digit in order — each its
    /// own key press — and the display reading 77832 confirms it
    /// (Go: TestPressNumberOnCalculatorPressesEveryDigitInOrder).
    #[test]
    fn press_number_on_calculator_presses_every_digit_in_order() {
        let (rep, act, err) = run_calc_session_task("77832", "press 77832 on the calculator");
        if let Err(e) = err {
            panic!("press 77832: {e}");
        }
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {:?} ({:?})",
            rep.status(),
            rep.detail()
        );
        assert!(
            rep.detail().contains("77832"),
            "detail = {:?}, want it to report the display reads 77832",
            rep.detail()
        );
        // The digit keys were sent one at a time, in the order pressed.
        let mut digits = String::new();
        for c in act.commands() {
            let f: Vec<&str> = c.split_whitespace().collect();
            if f.len() == 4
                && f[0] == "xdotool"
                && f[1] == "key"
                && f[2] == "--clearmodifiers"
                && f[3].len() == 1
                && f[3].chars().all(|d| d.is_ascii_digit())
            {
                digits.push_str(f[3]);
            }
        }
        assert_eq!(
            digits,
            "77832",
            "digit keys pressed (commands: {:?})",
            act.commands()
        );
    }

    /// A display that does not show the number pressed is not reported as
    /// pressed (Go: TestPressNumberOnCalculatorFailsWhenDisplayDiffers).
    #[test]
    fn press_number_on_calculator_fails_when_display_differs() {
        let (rep, _act, err) = run_calc_session_task("12345", "press 77832 on the calculator");
        assert!(
            err.is_err() && rep.status() != STATUS_COMPLETED,
            "status = {:?} ({:?}), want broken: the display reads 12345, not 77832",
            rep.status(),
            rep.detail()
        );
        assert!(
            rep.detail().contains("12345"),
            "detail = {:?}, want it to say what the display read",
            rep.detail()
        );
    }

    /// Two calculator windows tiled side by side: the left one takes the left
    /// half, the right one the right half, adjacent — neither is maximized (the
    /// human-observer stage never maximizes a calculator)
    /// (Go: TestTileTwoCalculatorsSideBySide).
    #[test]
    fn tile_two_calculators_side_by_side() {
        let desk = CalcDesktop::new(vec![
            CalcWin::new(
                1,
                "galculator",
                "Galculator",
                "galculator",
                Rect::new(789, 365, 1130, 742),
            ),
            CalcWin::new(
                2,
                "galculator",
                "Galculator",
                "galculator",
                Rect::new(849, 425, 1190, 802),
            ),
        ]);
        let inner = calc_launch_actuator(desk.clone());
        let act: Arc<dyn Actuator> = Arc::new(GeomActuator { inner });
        let s = new_test_space();
        let (rep, mut r) = calc_desk_runner(
            &s,
            desk.clone(),
            act,
            "place the two calculator windows side by side",
            None,
        );
        if let Err(e) = r.run(&Ctx::background()) {
            panic!("tile: {e}");
        }
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {:?} ({:?})",
            rep.status(),
            rep.detail()
        );
        assert!(
            rep.detail().contains("left half") && rep.detail().contains("right half"),
            "detail = {:?}, want both halves reported",
            rep.detail()
        );
        let d = desk.lock().unwrap();
        let mut left = None;
        let mut right = None;
        for w in &d.wins {
            if w.rect.x0 == 0 && w.rect.w() == 960 {
                left = Some(w.clone());
            }
            if w.rect.x0 == 960 && w.rect.w() == 960 {
                right = Some(w.clone());
            }
        }
        let (Some(left), Some(right)) = (left, right) else {
            panic!(
                "windows not tiled left/right: {:?}",
                d.wins.iter().map(|w| w.rect).collect::<Vec<_>>()
            );
        };
        assert!(
            right.rect.x0 == left.rect.x1 && left.rect.y0 == 27 && right.rect.y1 == 1080,
            "windows not adjacent halves: left {:?} right {:?}",
            left.rect,
            right.rect
        );
        drop(d);
        // The human-observer stage was not triggered: nothing was maximized.
        for ev in &r.episode().timeline {
            assert!(
                !ev.note.contains("maximiz"),
                "a calculator was maximized: {ev:?}"
            );
        }
    }

    /// "move calculators side by side" with two already-open, maximized
    /// calculators: both are unmaximized and tiled to un-maximized halves (the
    /// human-observer stage never maximizes a calculator) (Go:
    /// `TestMoveCalculatorsSideBySideUnmaximizes`).
    #[test]
    fn move_calculators_side_by_side_unmaximizes() {
        let desk = CalcDesktop::new(vec![
            CalcWin::new(
                1,
                "galculator",
                "Galculator",
                "galculator",
                Rect::new(0, 27, 1920, 1080),
            ),
            CalcWin::new(
                2,
                "galculator",
                "Galculator",
                "galculator",
                Rect::new(0, 27, 1920, 1080),
            ),
        ]);
        let inner = calc_launch_actuator(desk.clone());
        let act: Arc<dyn Actuator> = Arc::new(GeomActuator { inner });
        let s = new_test_space();
        let (rep, mut r) =
            calc_desk_runner(&s, desk.clone(), act, "move calculators side by side", None);
        if let Err(e) = r.run(&Ctx::background()) {
            panic!("move calculators side by side: {e}");
        }
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {:?} ({:?}), want completed",
            rep.status(),
            rep.detail()
        );
        assert!(
            rep.detail().contains("left half") && rep.detail().contains("right half"),
            "detail = {:?}, want both halves reported",
            rep.detail()
        );
        let d = desk.lock().unwrap();
        let mut left = None;
        let mut right = None;
        for w in &d.wins {
            if w.rect.x0 == 0 && w.rect.w() == 960 {
                left = Some(w.clone());
            }
            if w.rect.x0 == 960 && w.rect.w() == 960 {
                right = Some(w.clone());
            }
        }
        assert!(
            left.is_some() && right.is_some(),
            "windows not tiled left/right: {:?}",
            d.wins.iter().map(|w| w.rect).collect::<Vec<_>>()
        );
        drop(d);
        for ev in &r.episode().timeline {
            let n = ev.note.to_lowercase();
            assert!(
                !(n.contains("human-observer") && n.contains("maximiz")),
                "a calculator was maximized: {ev:?}"
            );
        }
    }

    /// With the two calculators tiled side by side, "close the right
    /// calculator" closes the one in the right half and leaves the left one
    /// (Go: TestCloseRightCalculatorClosesTheRightOne).
    #[test]
    fn close_right_calculator_closes_the_right_one() {
        let desk = CalcDesktop::new(vec![
            CalcWin::new(
                1,
                "galculator",
                "Galculator",
                "galculator",
                Rect::new(0, 27, 960, 1080),
            ),
            CalcWin::new(
                2,
                "galculator",
                "Galculator",
                "galculator",
                Rect::new(960, 27, 1920, 1080),
            ),
        ]);
        let act = CalcActuator::new(desk.clone());
        let s = new_test_space();
        let (rep, _r) = run_calc_request(&s, desk.clone(), act, "close the right calculator");
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {:?} ({:?})",
            rep.status(),
            rep.detail()
        );
        let d = desk.lock().unwrap();
        assert!(
            d.has(1) && !d.has(2),
            "windows left: {:?}, want only the left one (id 1)",
            d.wins
        );
    }

    /// A calculator window is recognized by the window manager's word
    /// (app.calculator), not only its twin desktop.calculator
    /// (Go: TestProgramNamedByPrefersTheSpecificTwin).
    #[test]
    fn program_named_by_prefers_the_specific_twin() {
        let s = new_test_space();
        let w = X11Window {
            title: "Calculator".into(),
            class: "XCalc".into(),
            instance: "xcalc".into(),
            ..Default::default()
        };
        assert_eq!(program_named_by(s.graph(), &w), "app.calculator");
        // The window is a window of app.calculator by the window manager's own
        // list, without any pixel recognition of its parts.
        let img = new_synth_screen(1920, 1080)
            .with_panel()
            .with_window(Rect::new(700, 300, 900, 600))
            .img;
        let wins = r#"{"windows":[{"id":42,"title":"Calculator","class":"XCalc","instance":"xcalc","type":"normal","state":[],"x":700,"y":300,"width":200,"height":300}]}"#;
        let obs = s.new_observation(
            Some(Arc::new(img)),
            wins,
            Point::default(),
            false,
            Duration::ZERO,
        );
        let insts = s
            .new_evaluator(&obs)
            .evaluate_direct(&Ctx::background(), "app.calculator", 12);
        assert!(
            insts.first().is_some_and(|i| i.identified),
            "EvaluateDirect(app.calculator) on an XCalc window = {insts:?}, want identified"
        );
    }

    /// "open calculator" with a calculator window already on screen opens
    /// nothing: it is already so (Go: TestOpenCalculatorWhenAlreadyOpenOpensNothing).
    #[test]
    fn open_calculator_when_already_open_opens_nothing() {
        let desk = CalcDesktop::new(vec![CalcWin::xcalc(1, Rect::new(700, 300, 900, 600))]);
        let act = calc_launch_actuator(desk.clone());
        let s = new_test_space();
        let (rep, _r) = run_calc_request(&s, desk.clone(), act.clone(), "open calculator");
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {:?} ({:?})",
            rep.status(),
            rep.detail()
        );
        assert!(
            rep.detail().to_lowercase().contains("already so"),
            "detail = {:?}, want 'already so'",
            rep.detail()
        );
        assert!(
            act.commands().is_empty(),
            "started the calculator again although it was open: commands = {:?}",
            act.commands()
        );
        assert_eq!(
            desk.lock().unwrap().calc_wins(),
            1,
            "calculator windows, want the one that was there"
        );
    }

    /// A calculator that appears only after the verification window has passed
    /// is not launched a second time: the window is the goal reached
    /// (Go: TestOpenCalculatorDoesNotRelaunchWhenTheWindowIsLate).
    #[test]
    fn open_calculator_does_not_relaunch_when_the_window_is_late() {
        let desk = CalcDesktop::new(Vec::new());
        let act = calc_launch_actuator(desk.clone());
        let s = new_test_space();
        // One verification window short enough to miss the window once.
        for e in s.graph().out("app.calculator", REL_EXPECT) {
            if e.to == C_WINDOW {
                s.graph().update_edge(&e.id, |e| {
                    e.meta.insert("minMs".to_string(), serde_json::json!(5));
                    e.meta.insert("maxMs".to_string(), serde_json::json!(30));
                });
            }
        }
        // The window manager lists the launched window only on the third look
        // after the launch (the verification poll sees the launch too early;
        // the look that follows the missed verification finds it).
        let launches = Arc::new(Mutex::new(0usize));
        let l2 = launches.clone();
        let d = desk.clone();
        act.set_on_run(move |cmd: &str| {
            if !cmd.contains("calc") {
                return;
            }
            let mut n = l2.lock().unwrap();
            *n += 1;
            let id = 100 + *n as u32;
            d.lock()
                .unwrap()
                .wins
                .push(CalcWin::xcalc(id, Rect::new(700, 300, 900, 600)));
        });
        let looks = Arc::new(Mutex::new(0usize));
        let l3 = looks.clone();
        let l4 = launches.clone();
        let d2 = desk.clone();
        let win_fn: Arc<dyn Fn() -> String + Send + Sync> = Arc::new(move || {
            let mut n = l3.lock().unwrap();
            *n += 1;
            if *l4.lock().unwrap() == 0 || *n < 3 {
                return r#"{"windows":[]}"#.to_string();
            }
            d2.lock().unwrap().windows_json()
        });
        let (rep, mut r) = calc_desk_runner(
            &s,
            desk.clone(),
            act.clone(),
            "open calculator",
            Some(win_fn),
        );
        if let Err(e) = r.run(&Ctx::background()) {
            panic!("open calculator: {e}");
        }
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {:?} ({:?})",
            rep.status(),
            rep.detail()
        );
        assert_eq!(
            *launches.lock().unwrap(),
            1,
            "launched more than once (commands {:?})",
            act.commands()
        );
        assert_eq!(desk.lock().unwrap().calc_wins(), 1, "calculator windows");
    }

    /// "open 2 calculators" is two calculators open in all: with one already
    /// open, one more is started — never two more
    /// (Go: TestOpenTwoCalculatorsCountsTheOneAlreadyOpen).
    #[test]
    fn open_two_calculators_counts_the_one_already_open() {
        let desk = CalcDesktop::new(vec![CalcWin::xcalc(1, Rect::new(600, 300, 800, 600))]);
        let act = calc_launch_actuator(desk.clone());
        let s = new_test_space();
        let (rep, _r) = run_calc_request(&s, desk.clone(), act.clone(), "open 2 calculators");
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {:?} ({:?})",
            rep.status(),
            rep.detail()
        );
        assert_eq!(
            act.commands().len(),
            1,
            "want 1 launch (one calculator was already open), commands = {:?}",
            act.commands()
        );
        assert_eq!(desk.lock().unwrap().calc_wins(), 2, "calculator windows");
    }

    /// "open two calculators side by side" with one calculator already on the
    /// desktop: the missing instance is opened and both are tiled — one
    /// window on the left half with its partner never opened is not two
    /// calculators side by side. (Used to leave the single calculator on the
    /// left half and report the job done.) (Go:
    /// `TestOpenTwoCalculatorsSideBySideOpensTheMissingOne`, r5e_fixes_test.go.)
    #[test]
    fn open_two_calculators_side_by_side_opens_the_missing_one() {
        let desk = CalcDesktop::new(vec![CalcWin::xcalc(1, Rect::new(700, 300, 900, 600))]);
        let inner = calc_launch_actuator(desk.clone());
        let act: Arc<dyn Actuator> = Arc::new(GeomActuator {
            inner: inner.clone(),
        });
        let s = new_test_space();
        let (rep, mut r) = calc_desk_runner(
            &s,
            desk.clone(),
            act,
            "open two calculators side by side",
            None,
        );
        if let Err(e) = r.run(&Ctx::background()) {
            panic!("run: {e}");
        }
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {:?} ({:?}), want completed",
            rep.status(),
            rep.detail()
        );
        let n = desk.lock().unwrap().calc_wins();
        assert_eq!(n, 2, "calculator windows = {n}, want 2 (detail {:?})", rep.detail());
        let commands = inner.commands();
        let launches = commands
            .iter()
            .filter(|c| c.contains("xcalc") || c.contains("galculator"))
            .count();
        assert_eq!(
            launches, 1,
            "ran {launches} launch command(s) {commands:?}, want 1 (one calculator was already open)"
        );
        assert!(
            rep.detail().contains("left half") && rep.detail().contains("right half"),
            "detail = {:?}, want both halves reported",
            rep.detail()
        );
        let mut left = None;
        let mut right = None;
        for w in &desk.lock().unwrap().wins {
            if w.rect.x0 == 0 && w.rect.w() == 960 {
                left = Some(w.clone());
            }
            if w.rect.x0 == 960 && w.rect.w() == 960 {
                right = Some(w.clone());
            }
        }
        assert!(
            left.is_some() && right.is_some(),
            "windows not tiled left/right: {:?}",
            desk.lock().unwrap().wins
        );
    }

    /// "close 4 instances of calculator" with five open closes exactly four
    /// and leaves one — even when the instances lie exactly on one another
    /// (Go: TestCloseFourOfFiveCalculatorInstancesLeavesOne).
    #[test]
    fn close_four_of_five_calculator_instances_leaves_one() {
        let stack = Rect::new(789, 365, 1130, 742);
        let desk = CalcDesktop::new(vec![
            CalcWin::xcalc(14, Rect::new(0, 27, 1920, 1053)),
            CalcWin::xcalc(10, stack),
            CalcWin::xcalc(11, stack),
            CalcWin::xcalc(12, stack),
            CalcWin::xcalc(13, stack),
        ]);
        let act = calc_launch_actuator(desk.clone());
        let s = new_test_space();
        let (rep, _r) = run_calc_request(&s, desk.clone(), act, "close 4 instances of calculator");
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {:?} ({:?})",
            rep.status(),
            rep.detail()
        );
        let left = desk.lock().unwrap().calc_wins();
        assert_eq!(
            left,
            1,
            "calculator windows still open, want exactly 1 (detail {:?})",
            rep.detail()
        );
        assert!(
            rep.detail().contains("4 window(s)"),
            "detail = {:?}, want it to report the 4 windows closed",
            rep.detail()
        );
    }

    /// The same with the five instances at different places (no stacking):
    /// four are closed and one is left, never all
    /// (Go: TestCloseFourOfFiveSeparateCalculatorInstancesLeavesOne).
    #[test]
    fn close_four_of_five_separate_calculator_instances_leaves_one() {
        let desk = CalcDesktop::new(vec![
            CalcWin::xcalc(1, Rect::new(80, 80, 380, 460)),
            CalcWin::xcalc(2, Rect::new(480, 80, 780, 460)),
            CalcWin::xcalc(3, Rect::new(880, 80, 1180, 460)),
            CalcWin::xcalc(4, Rect::new(80, 560, 380, 940)),
            CalcWin::xcalc(5, Rect::new(480, 560, 780, 940)),
        ]);
        let act = calc_launch_actuator(desk.clone());
        let s = new_test_space();
        let (rep, mut r) = calc_desk_runner(
            &s,
            desk.clone(),
            act,
            "close 4 instances of calculator",
            None,
        );
        let _ = r.run(&Ctx::background());
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {:?} ({:?})",
            rep.status(),
            rep.detail()
        );
        assert_eq!(
            desk.lock().unwrap().calc_wins(),
            1,
            "calculator windows still open, want 1 (detail {:?})",
            rep.detail()
        );
    }

    /// Opening a calculator does not maximize its window: a calculator is a
    /// small utility a person leaves at the size it opens at
    /// (Go: TestOpenCalculatorIsNotMaximized).
    #[test]
    fn open_calculator_is_not_maximized() {
        let s = new_test_space();
        let before = Arc::new(new_synth_screen(1920, 1080).with_panel().img);
        let after = Arc::new(
            new_synth_screen(1920, 1080)
                .with_panel()
                .with_window(Rect::new(700, 300, 1000, 700))
                .img,
        );
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let src = FrameSource::new(vec![before, after]);
        act.set_advance({
            let src = src.clone();
            move || src.advance()
        });
        let a2 = act.clone();
        let windows: Arc<dyn Fn(&Ctx) -> anyhow::Result<String> + Send + Sync> = Arc::new(
            move |_ctx: &Ctx| {
                if a2.commands().is_empty() {
                    return Ok(r#"{"windows":[]}"#.to_string());
                }
                Ok(r#"{"windows":[{"id":7,"title":"Calculator","class":"XCalc","instance":"xcalc","type":"normal","state":[],"x":700,"y":300,"width":300,"height":400}]}"#.to_string())
            },
        );
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "calc-max".into(),
            request: "open calculator".into(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(windows),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(5),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(10),
            ..Default::default()
        });
        if let Err(e) = r.run(&Ctx::background()) {
            panic!("open calculator: {e}");
        }
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {} ({})",
            rep.status(),
            rep.detail()
        );
        assert!(
            act.clicks().is_empty(),
            "the calculator window was clicked (maximized?): clicks = {:?}",
            act.clicks()
        );
        let found = r
            .episode()
            .timeline
            .iter()
            .any(|ev| ev.kind == "judge" && ev.note.contains("small utility"));
        assert!(
            found,
            "the human-observer stage did not leave the calculator at its opened size: {:?}",
            r.episode().timeline
        );
    }

    /// "open calc and calc how much 5 * 5" splits into its two clauses
    /// (Go: TestCalcClauseSplitsFromOpenCalc).
    #[test]
    fn calc_clause_splits_from_open_calc() {
        for (text, want) in [
            (
                "open calc and calc how much 5 * 5",
                vec!["open calc", "calc how much 5 * 5"],
            ),
            (
                "open calculator and calculate 5 + 5",
                vec!["open calculator", "calculate 5 + 5"],
            ),
            (
                "open calc then how much is 5 times 5",
                vec!["open calc", "how much is 5 times 5"],
            ),
            (
                "open calculator and how much 5 * 5",
                vec!["open calculator", "how much 5 * 5"],
            ),
            (
                "open calculator and calc how much is 5 * 5",
                vec!["open calculator", "calc how much is 5 * 5"],
            ),
        ] {
            assert_eq!(clauses(text), want, "clauses({text:?})");
        }
    }

    /// "open calc and calc how much 5 * 5" is two steps: the calculator is
    /// opened (here already on screen, so nothing is started) and the
    /// calculation is done on that calculator: the display reads 25 and the
    /// task ends completed (Go: TestOpenCalcAndCalcHowMuchFiveTimesFive).
    #[test]
    fn open_calc_and_calc_how_much_five_times_five() {
        let (img, win, _) = draw_calc_screen("25");
        let wins = calc_session_wins(win);
        let act = CalcActuator::new(CalcDesktop::new(Vec::new()));
        let sess = CalcTestSession {
            img: Arc::new(move || img.clone()),
            wins: Arc::new(move || wins.clone()),
            act: Some(act.clone()),
        };
        let s = new_test_space();
        set_default(Some(s.clone()));
        let rep = FakeReporter::new();
        let mut task = Task {
            id: "calc-chain".into(),
            message: "open calc and calc how much 5 * 5".into(),
            ..Default::default()
        };
        let deps = Dependencies {
            reporter: Some(rep.clone()),
            session: Some(Arc::new(sess)),
            ..Default::default()
        };
        let res = Engine::new().run(&Ctx::background(), &mut task, &deps);
        set_default(None);
        s.stop_crash_watch();
        if let Err(e) = res {
            panic!("task failed: {e}");
        }
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {:?} ({:?})",
            rep.status(),
            rep.detail()
        );
        assert!(
            rep.detail().contains("25"),
            "detail = {:?}, want the result 25 on the calculator's display",
            rep.detail()
        );
        assert!(
            !act.clicks().is_empty() || !act.commands().is_empty(),
            "nothing was sent to the calculator: clicks={:?} commands={:?}",
            act.clicks(),
            act.commands()
        );
    }

    /// The galculator window as it is on screen: the menu bar is read as one
    /// label; the display box lies below it and the number on it is read from
    /// there (Go: TestGalculatorDisplayBoxBelowMenuBar).
    #[test]
    fn galculator_display_box_below_menu_bar() {
        let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let path = base.join("testdata/galculator.png");
        let Ok(img) = image::open(&path) else {
            return; // the sample image is not present: skipped, as in Go
        };
        let rgba = img.to_rgba8();
        let (w, h) = rgba.dimensions();
        let frame = Frame::from_rgba(w, h, rgba.into_raw());
        let s = new_test_space();
        let wins = r#"{"windows":[{"id":42,"title":"galculator","class":"Galculator","instance":"galculator","type":"normal","state":[],"x":795,"y":369,"width":333,"height":377}]}"#;
        let obs = s.new_observation(
            Some(Arc::new(frame)),
            wins,
            Point::default(),
            false,
            Duration::ZERO,
        );
        obs.set_read_text(true);
        let ctx = Ctx::background();
        for cid in ["desktop.calculator", "desktop.label", "calc.display"] {
            if let Err(e) = s.ensure_evidence(&ctx, &obs, cid, 0) {
                panic!("ensureEvidence({cid}): {e}");
            }
        }
        let r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            ..Default::default()
        });
        let disp = r.calc_display(&obs);
        let got = read_display(&obs, disp);
        assert_eq!(
            got, "0",
            "the display at {disp:?} reads {got:?}, want 0 (the number on the galculator display)"
        );
        assert!(
            disp.h() <= 120 && disp.w() >= 200,
            "display box {disp:?} is not the display (the upper light box under the menu bar)"
        );
    }

    // ---- xcalc's display (Go: xcalc_display_test.go) -----------------------

    /// `drawXcalcScreen` draws the KDE image's calculator (xcalc): a window
    /// whose white display box has the number at the top right and the mode
    /// labels (DEG, DEC) at the bottom.
    fn draw_xcalc_screen(digits: &str) -> (Arc<Frame>, Rect) {
        let win = Rect::new(700, 300, 926, 722);
        let mut img = new_synth_screen(1920, 1080)
            .with_panel()
            .with_window(win)
            .img;
        // The display: a black frame around a white box at the top of the window.
        let frame = Rect::new(win.x0 + 6, win.y0 + 26, win.x1 - 6, win.y0 + 74);
        fill(&mut img, frame, [0, 0, 0, 255]);
        let box_ = Rect::new(frame.x0 + 5, frame.y0 + 5, frame.x1 - 5, frame.y1 - 5);
        fill(&mut img, box_, [255, 255, 255, 255]);
        // The keypad: light buttons like xcalc's.
        for row in 0..8 {
            for col in 0..5 {
                let x0 = win.x0 + 14 + col * 42;
                let y0 = win.y0 + 90 + row * 36;
                fill(
                    &mut img,
                    Rect::new(x0, y0, x0 + 36, y0 + 30),
                    [0xf0, 0xf0, 0xf0, 255],
                );
            }
        }
        if !digits.is_empty() {
            // Top right, 16 px: the width is taken from the drawn line.
            let w = digits.chars().count() as i32 * 10;
            draw_text_at(
                &mut img,
                digits,
                16.0,
                box_.x1 - 6 - w,
                box_.y0 + 16,
                [0, 0, 0, 255],
            );
        }
        draw_text_at(
            &mut img,
            "DEG",
            11.0,
            box_.x0 + 24,
            box_.y1 - 4,
            [0, 0, 0, 255],
        );
        draw_text_at(
            &mut img,
            "DEC",
            11.0,
            box_.x1 - 70,
            box_.y1 - 4,
            [0, 0, 0, 255],
        );
        (Arc::new(img), box_)
    }

    /// The display of xcalc holds the number on the top line and its mode
    /// labels (DEG DEC) at the bottom of the same box: the number is read,
    /// the labels are not mistaken for it
    /// (Go: TestXcalcDisplayReadsNumberAboveModeLabels).
    #[test]
    fn xcalc_display_reads_number_above_mode_labels() {
        let (img, box_) = draw_xcalc_screen("25");
        let s = new_test_space();
        let obs = s.new_observation(Some(img), "", Point::default(), false, Duration::ZERO);
        // The display box as the calculator-parts prober hands it over: the
        // white box, a little of the frame below it included.
        let evidence_box = Rect::new(box_.x0 + 2, box_.y0 + 6, box_.x1 + 1, box_.y1 + 9);
        for r in [box_, evidence_box] {
            let got = read_digits_in(&obs, r);
            assert_eq!(
                got, "25",
                "ReadDigitsIn({r:?}) = {got:?}, want the number 25 (the mode labels DEG DEC are not the number)"
            );
        }
        // The digits and the labels are two ink lines in one box: both are
        // bands, and only the number's band reads as a number.
        let mut px = Pixels::new(obs.clone(), "test");
        px.set_digits(true);
        px.digits_only = true;
        let bg = line_background(&px, box_);
        let bands = digit_row_bands(&px, box_, bg);
        assert!(
            bands.len() >= 2,
            "bands of the xcalc display = {bands:?}, want the number line and the mode-label line"
        );
    }

    /// A display box with only its mode labels has no number in it: the
    /// reading is not a number (Go: TestXcalcDisplayModeLabelsAloneAreNotANumber).
    #[test]
    fn xcalc_display_mode_labels_alone_are_not_a_number() {
        let (img, box_) = draw_xcalc_screen("");
        let s = new_test_space();
        let obs = s.new_observation(Some(img), "", Point::default(), false, Duration::ZERO);
        let got = read_digits_in(&obs, box_);
        assert!(
            got.is_empty() || !is_numeric_reading(&got),
            "ReadDigitsIn on a display with only mode labels = {got:?}, taken as a number"
        );
    }

    /// A calculation whose display cannot be read as a number fails honestly
    /// instead of completing with the garbage that was read
    /// (Go: TestCalculateFailsHonestlyWhenDisplayIsUnreadable).
    #[test]
    fn calculate_fails_honestly_when_display_is_unreadable() {
        let (img, _) = draw_xcalc_screen("");
        let s = new_test_space();
        let win = Rect::new(700, 300, 926, 722);
        let wins = format!(
            r#"{{"windows":[{{"id":42,"title":"Calculator","class":"XCalc","instance":"xcalc","type":"normal","state":[],"x":{},"y":{},"width":{},"height":{}}}]}}"#,
            win.x0,
            win.y0,
            win.w(),
            win.h()
        );
        let act = CalcActuator::new(CalcDesktop::new(Vec::new()));
        let sess = CalcTestSession {
            img: Arc::new(move || img.clone()),
            wins: Arc::new(move || wins.clone()),
            act: Some(act.clone()),
        };
        let rep = FakeReporter::new();
        let mut r = calc_runner(
            &s,
            "calc-unreadable",
            "calculate 5*5 ",
            Some(rep.clone()),
            Some(Arc::new(sess)),
        );
        match r.calculate(&Ctx::background(), "5*5") {
            Ok(res) => panic!(
                "calculate completed although the display shows no number (read {:?})",
                res.display
            ),
            Err(err) => assert!(
                err.to_string().contains("could not be read"),
                "error = {err}, want it to say the display could not be read"
            ),
        }
    }
}

#[cfg(test)]
mod r3ah_calc_tests {
    use super::*;

    /// Go `TestCalcExprBareNumberPercentAndNegative` (r3ah_fixes_test.go).
    #[test]
    fn calc_expr_bare_number_percent_and_negative() {
        let yes: &[(&str, f64)] = &[
            ("calculate 100", 100.0),
            ("compute 42", 42.0),
            ("what is 7", 7.0),
            ("calc 3.5", 3.5),
            ("calculate 15 percent of 200", 30.0),
            ("what is 15% of 200", 30.0),
            ("how much is 10 percent of 50", 5.0),
            ("calculate 25 percent", 0.25),
            ("200 plus 15 percent", 230.0),
            ("200 - 15%", 170.0),
            ("calculate -5 + 3", -2.0),
            ("what is -5 + 3", -2.0),
            ("calculate 3 * -2", -6.0),
            ("compute 5 - -3", 8.0),
            ("calculate 2 + 2", 4.0),
            ("press 12 plus 34 on the calculator", 46.0),
            ("how much is 12 / 3", 4.0),
        ];
        for (input, want) in yes {
            let Some(expr) = calc_expr(input) else {
                panic!("calcExpr({input:?}) = None; want a calculation");
            };
            match calc_value(&expr) {
                Some(got) if almost_equal(got, *want) => {}
                other => panic!("calcExpr({input:?}) = {expr:?} → {other:?}; want {want}"),
            }
        }
        for input in [
            "press 77832 on the calculator",
            "type 100 on the calc",
            "enter 42 on the calculator",
            "open 3 calculators",
            "how much does the calculator cost",
            "calculate 5 +",
            "press escape",
            "open the calculator",
            "calculate the area of 5 x 5",
        ] {
            if let Some(got) = calc_expr(input) {
                panic!("calcExpr({input:?}) = {got:?}; want None");
            }
        }
        // A number pressed after a key lead is still pressed, not calculated.
        assert_eq!(
            calc_press_sequence("type 100 on the calc").as_deref(),
            Some("100"),
            "calcPressSequence(\"type 100 on the calc\")"
        );
    }

    /// Go `TestCalcValueUnaryMinus` (r3ah_fixes_test.go).
    #[test]
    fn calc_value_unary_minus() {
        let cases: &[(&str, f64)] = &[
            ("-5+3", -2.0),
            ("3*-2", -6.0),
            ("5--3", 8.0),
            ("-2.5*4", -10.0),
            ("+7-2", 5.0),
            ("-0.5", -0.5),
        ];
        for (expr, want) in cases {
            match calc_value(expr) {
                Some(got) if almost_equal(got, *want) => {}
                other => panic!("calcValue({expr:?}) = {other:?}; want {want}"),
            }
        }
        for expr in ["-", "5+", "3--", "*2"] {
            if let Some(got) = calc_value(expr) {
                panic!("calcValue({expr:?}) = {got}; want None");
            }
        }
    }
}

/// Go: `calc_work_test.go` — a number pressed on the calculator is a press
/// sequence; an expression pressed on it is a calculation.
#[cfg(test)]
mod calc_press_sequence_tests {
    use super::*;

    /// Go: `TestCalcPressSequenceAndExpressionOnCalculator`.
    #[test]
    fn calc_press_sequence_and_expression_on_calculator() {
        for (input, want) in [
            ("press 77832 on the calculator", "77832"),
            ("press 5 on the calculator", "5"),
            ("type 123 on the calc", "123"),
            ("enter 42.5 on the calculator", "42.5"),
            ("press 77832", "77832"),
        ] {
            assert_eq!(
                calc_press_sequence(input).as_deref(),
                Some(want),
                "calc_press_sequence({input:?})"
            );
        }
        for input in [
            "press 12 plus 34 on the calculator",
            "press 4 + 4",
            "clear the calculator",
            "press escape",
        ] {
            assert_eq!(
                calc_press_sequence(input),
                None,
                "calc_press_sequence({input:?}) should be None (not a number pressed)"
            );
        }
        // An expression pressed on the calculator is a calculation, the
        // calculator being where the keys are pressed, not part of it.
        for (input, want) in [
            ("press 12 plus 34 on the calculator", "12+34"),
            ("press 4 + 4 on the calculator", "4+4"),
        ] {
            assert_eq!(
                calc_expr(input).as_deref(),
                Some(want),
                "calc_expr({input:?})"
            );
        }
    }
}

/// Go: `r4c_fixes_test.go` — the calculator's display vs its menu bar row,
/// and calculators side by side are tiled, never maximized.
#[cfg(test)]
mod r4c_calc_tests {
    use super::*;
    use crate::test_support::{draw_text_at, fill, new_synth_screen, new_test_space};
    use serde_json::json;
    use std::collections::HashMap;

    /// The galculator window: the menu bar row ("File Edit View Calculator
    /// Help") sits right under the header and the display box with the number
    /// is below it. A display box that reaches up over the menu row must read
    /// the number, never the menu names (Go:
    /// `TestCalcDisplayIgnoresMenuRowOverNumber`).
    #[test]
    fn calc_display_ignores_menu_row_over_number() {
        let win = Rect::new(700, 300, 1100, 700);
        let mut img = new_synth_screen(1920, 1080)
            .with_panel()
            .with_window(win)
            .img;
        // The window's light body, the menu row text, the white display box
        // and the number 96 in it.
        fill(
            &mut img,
            Rect::new(win.x0 + 2, win.y0 + 30, win.x1 - 2, win.y1 - 2),
            [0xf6, 0xf5, 0xf4, 255],
        );
        let menu_row = Rect::new(win.x0 + 8, win.y0 + 34, win.x1 - 8, win.y0 + 56);
        draw_text_at(
            &mut img,
            "File Edit View Calculator Help",
            12.0,
            win.x0 + 13,
            win.y0 + 50,
            [20, 20, 20, 255],
        );
        let disp = Rect::new(win.x0 + 10, win.y0 + 60, win.x1 - 10, win.y0 + 110);
        fill(&mut img, disp, [255, 255, 255, 255]);
        draw_text_at(
            &mut img,
            "96",
            30.0,
            disp.x1 - 70,
            disp.y0 + 38,
            [0, 0, 0, 255],
        );
        // Keys below so the parts prober sees the number pad.
        for row in 0..4 {
            for col in 0..4 {
                let x0 = win.x0 + 12 + col * 95;
                let y0 = win.y0 + 140 + row * 70;
                fill(
                    &mut img,
                    Rect::new(x0, y0, x0 + 84, y0 + 60),
                    [0xe9, 0xe9, 0xe9, 255],
                );
            }
        }
        let s = new_test_space();
        let wins = format!(
            r#"{{"windows":[{{"id":42,"title":"galculator","class":"Galculator","instance":"galculator","type":"normal","state":[],"x":{},"y":{},"width":{},"height":{}}}]}}"#,
            win.x0,
            win.y0,
            win.w(),
            win.h()
        );
        let obs = s.new_observation(
            Some(Arc::new(img)),
            &wins,
            Point::default(),
            false,
            Duration::ZERO,
        );
        obs.set_read_text(true);
        // The parts prober placed the display box on the menu row (the menu
        // was not read as a label); the letter reader's own display area read
        // 96.
        let box_ = Rect::new(menu_row.x0, menu_row.y0, menu_row.x1, menu_row.y1 + 60);
        obs.add(Evidence {
            concept_id: "calc.display".into(),
            prober_id: "test".into(),
            conf: 0.7,
            rect: menu_row,
            details: HashMap::from([
                ("static".to_string(), json!(true)),
                ("shape".to_string(), json!("rectangle")),
            ]),
            ..Default::default()
        });
        obs.add(Evidence {
            concept_id: "desktop.display-area".into(),
            prober_id: "pixel.letters".into(),
            conf: 0.9,
            rect: disp,
            details: HashMap::from([
                ("text".to_string(), json!("96")),
                ("static".to_string(), json!(true)),
            ]),
            ..Default::default()
        });
        // A box spanning the menu row and the display reads the number, not
        // the menu names.
        assert_eq!(
            read_digits_in(&obs, box_),
            "96",
            "ReadDigitsIn over menu row + display"
        );
        // A box over the menu row alone never gives the menu names as a
        // reading.
        let got = read_digits_in(&obs, menu_row);
        assert!(
            !(!got.is_empty() && !is_numeric_reading(&got) && got.to_lowercase().contains("file")),
            "ReadDigitsIn on the menu row = {got:?}, want no menu-row reading"
        );
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            ..Default::default()
        });
        let got = r.calc_display(&obs);
        assert!(
            got.y0 >= disp.y0 - 6,
            "calc_display = {got:?}, still the menu row (display box is {disp:?})"
        );
        let (display, val, ok) = r.read_result(&obs, 96.0);
        assert!(
            ok && display == "96" && val == 96.0,
            "read_result = ({display:?}, {val}, {ok}); want 96"
        );
    }

    /// A display box that is on the menu bar and whose band only reads the
    /// menu words still yields the number the letters read on the display
    /// area: the menu-row reading never overrides it (Go:
    /// `TestMenuRowReadingNeverOverridesNumericDisplayArea`).
    #[test]
    fn menu_row_reading_never_overrides_numeric_display_area() {
        assert!(
            menu_row_reading("FileEditVewCalculatorHelp") || menu_row_reading("FileEditVew"),
            "menu_row_reading did not recognize a menu-row reading"
        );
        assert!(
            !menu_row_reading("96") && !menu_row_reading("-3.5"),
            "menu_row_reading took a number for the menu row"
        );
        let s = new_test_space();
        let obs = s.new_observation(
            Some(Arc::new(new_synth_screen(1920, 1080).with_panel().img)),
            "",
            Point::default(),
            false,
            Duration::ZERO,
        );
        obs.add(Evidence {
            concept_id: "calc.display".into(),
            prober_id: "test".into(),
            conf: 0.8,
            rect: Rect::new(700, 340, 1100, 360),
            ..Default::default()
        });
        obs.add(Evidence {
            concept_id: "desktop.display-area".into(),
            prober_id: "pixel.letters".into(),
            conf: 0.85,
            rect: Rect::new(710, 360, 1090, 410),
            details: HashMap::from([
                ("text".to_string(), json!("96")),
                ("static".to_string(), json!(true)),
            ]),
            ..Default::default()
        });
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            ..Default::default()
        });
        let (display, val, ok) = r.read_result(&obs, 96.0);
        assert!(
            ok && display == "96" && val == 96.0,
            "read_result = ({display:?}, {val}, {ok}); want the display area's 96"
        );
    }
}

/// Go: `r3ah_fixes_test.go` — the calculator's display found on a resized
/// (tall) calculator and on one whose menu row is not read as a label.
#[cfg(test)]
mod r3ah_calc_display_tests {
    use super::*;
    use crate::test_support::{
        draw_key_label, draw_text_baseline, fill, font_file, new_synth_screen, new_test_space,
        page_text_width,
    };

    /// The window list of the one galculator window (as the tests write it).
    fn calc_wins(win: Rect) -> String {
        format!(
            r#"{{"windows":[{{"id":42,"title":"galculator","class":"Galculator","instance":"galculator","type":"normal","state":[],"x":{},"y":{},"width":{},"height":{}}}]}}"#,
            win.x0,
            win.y0,
            win.w(),
            win.h()
        )
    }

    /// A calculator resized tall (half the screen): its menu bar is the row
    /// right under the header, not every label in the window's upper quarter —
    /// the memory row's MS, MR, M+ are keys. The display is found above the
    /// keys, and the number it shows is read.
    ///
    /// Go: `TestTallCalculatorDisplayAboveTheKeys` (r3ah_fixes_test.go).
    #[test]
    fn tall_calculator_display_above_the_keys() {
        let Some(raw) = font_file("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf") else {
            eprintln!("skipping: no DejaVuSans font for the tall calculator test");
            return;
        };
        let win = Rect::new(960, 27, 1920, 1080);
        let mut img = new_synth_screen(1920, 1080)
            .with_panel()
            .with_window(win)
            .img;
        fill(
            &mut img,
            Rect::new(win.x0 + 2, win.y0 + 30, win.x1 - 2, win.y1 - 2),
            [0xf5, 0xf5, 0xf5, 255],
        );
        let disp = Rect::new(win.x0 + 13, win.y0 + 63, win.x1 - 12, win.y0 + 113);
        fill(&mut img, disp, [255, 255, 255, 255]);
        // The menu row under the header.
        draw_text_baseline(
            &mut img,
            &raw,
            12,
            [0, 0, 0, 255],
            "File Edit View Calculator Help",
            win.x0 + 13,
            win.y0 + 49,
        );
        // C / AC / backspace, the memory row, then the digit grid — wide keys.
        let x = |col: i32| win.x0 + 13 + col * 190;
        draw_key_label(&mut img, &raw, x(3) - 40, win.y0 + 126, x(3) + 150, win.y0 + 156, "C");
        draw_key_label(&mut img, &raw, x(3) + 200, win.y0 + 126, x(4) + 60, win.y0 + 156, "AC");
        for (col, text) in ["(", ")", "MS", "MR", "M+"].into_iter().enumerate() {
            let col = col as i32;
            draw_key_label(
                &mut img,
                &raw,
                x(col),
                win.y0 + 196,
                x(col) + 180,
                win.y0 + 276,
                text,
            );
        }
        let rows: [&[&str]; 4] = [
            &["7", "8", "9", "/", "sqrt"],
            &["4", "5", "6", "*", "%"],
            &["1", "2", "3", "-", "="],
            &["0", ".", "+/-", "+"],
        ];
        for (r, row) in rows.iter().enumerate() {
            for (c, text) in row.iter().enumerate() {
                let (r, c) = (r as i32, c as i32);
                let y0 = win.y0 + 300 + r * 180;
                let mut y1 = y0 + 170;
                if *text == "=" {
                    y1 = y0 + 350;
                }
                draw_key_label(&mut img, &raw, x(c), y0, x(c) + 180, y1, text);
            }
        }
        // The display's number, large, at the right.
        let w = page_text_width(&raw, 30, "42");
        draw_text_baseline(
            &mut img,
            &raw,
            30,
            [0, 0, 0, 255],
            "42",
            disp.x1 - 20 - w,
            disp.y0 + 38,
        );
        let s = new_test_space();
        let obs = s.new_observation(
            Some(Arc::new(img)),
            &calc_wins(win),
            Point::default(),
            false,
            Duration::ZERO,
        );
        obs.set_read_text(true);
        let ctx = Ctx::background();
        let _ = s.ensure_prober(&ctx, &obs, "pixel.letters", "desktop.label", "desktop.label");
        let _ = s.ensure_evidence(&ctx, &obs, "calc.display", 0);
        s.pad_keys_from_digits(&obs);
        let r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            request: "what does the calculator show?".into(),
            ..Default::default()
        });
        let box_ = r.calc_display(&obs);
        assert!(!box_.is_empty(), "no display box on the tall calculator");
        assert!(
            box_.y0 <= 200 && box_.y1 <= 260,
            "display box {box_:?} lies below the display (the memory row or the keys were taken for the menu bar)"
        );
        let got = read_display(&obs, box_).trim().to_string();
        assert_eq!(got, "42", "the display reads {got:?}, want 42");
        for e in obs.evidence("ui.menu-bar") {
            assert!(
                e.rect.h() <= 60,
                "the menu bar {:?} is taller than a row: the memory row's keys were taken for menu names",
                e.rect
            );
        }
    }

    /// A display lighter than the window's body is found even when the menu
    /// row above it is not read as a label: the first band of rows lighter
    /// than the body is the display, and the digits on it read.
    ///
    /// Go: `TestDisplayBoxFoundAsLighterBandWithoutMenuLabels`
    /// (r3ah_fixes_test.go).
    #[test]
    fn display_box_found_as_lighter_band_without_menu_labels() {
        let Some(raw) = font_file("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf") else {
            eprintln!("skipping: no DejaVuSans font for the display-band test");
            return;
        };
        let win = Rect::new(960, 27, 1920, 1080);
        let mut img = new_synth_screen(1920, 1080)
            .with_panel()
            .with_window(win)
            .img;
        fill(
            &mut img,
            Rect::new(win.x0 + 2, win.y0 + 30, win.x1 - 2, win.y1 - 2),
            [0xf6, 0xf5, 0xf4, 255],
        );
        let disp = Rect::new(win.x0 + 12, win.y0 + 61, win.x1 - 12, win.y0 + 113);
        fill(
            &mut img,
            Rect::new(disp.x0 - 1, disp.y0 - 1, disp.x1 + 1, disp.y1 + 1),
            [213, 208, 204, 255],
        );
        fill(&mut img, disp, [255, 255, 255, 255]);
        // The menu row in galculator's faint grey: the reader proposes no label.
        draw_text_baseline(
            &mut img,
            &raw,
            12,
            [146, 149, 149, 255],
            "File Edit View Calculator Help",
            win.x0 + 13,
            win.y0 + 49,
        );
        // The display's number, large, at the right.
        let w = page_text_width(&raw, 30, "42");
        draw_text_baseline(
            &mut img,
            &raw,
            30,
            [0, 0, 0, 255],
            "42",
            disp.x1 - 20 - w,
            disp.y0 + 38,
        );
        // The keys below (the pad's first row).
        for (i, text) in ["7", "8", "9", "/", "sqrt"].into_iter().enumerate() {
            let x0 = win.x0 + 60 + i as i32 * 184;
            fill(
                &mut img,
                Rect::new(x0 - 40, win.y0 + 300, x0 + 140, win.y0 + 470),
                [240, 239, 238, 255],
            );
            let tw = page_text_width(&raw, 12, text);
            draw_text_baseline(
                &mut img,
                &raw,
                12,
                [0, 0, 0, 255],
                text,
                x0 + 50 + (140 - 40 - tw) / 2,
                win.y0 + 385,
            );
        }
        let s = new_test_space();
        let obs = s.new_observation(
            Some(Arc::new(img)),
            &calc_wins(win),
            Point::default(),
            false,
            Duration::ZERO,
        );
        obs.set_read_text(true);
        let ctx = Ctx::background();
        let _ = s.ensure_prober(&ctx, &obs, "pixel.letters", "desktop.label", "desktop.label");
        let _ = s.ensure_evidence(&ctx, &obs, "calc.display", 0);
        let r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            request: "what does the calculator show?".into(),
            ..Default::default()
        });
        let box_ = r.calc_display(&obs);
        assert!(!box_.is_empty(), "no display box");
        assert!(
            box_.y0 >= disp.y0 - 4 && box_.y1 <= disp.y1 + 4,
            "display box {box_:?} is not the light band {disp:?} (the menu row was taken for the display)"
        );
        let got = read_display(&obs, box_).trim().to_string();
        assert_eq!(got, "42", "the display reads {got:?}, want 42");
    }
}
