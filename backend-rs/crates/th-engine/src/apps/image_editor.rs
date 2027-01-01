//! Port of `backend/internal/execution-engine/concept-space/v1/image_editor.go`.
//!
//! Image editor: a new canvas, a shape drawn on it. GIMP's everyday jobs,
//! done the way a person does them at its window: a new image is Ctrl+N and
//! then OK in the "Create a New Image" dialog that comes up; a rectangle is
//! the rectangle select tool (R) and a drag out on the canvas. The generic
//! way loop cannot do either — it looks for an instance of the image
//! document before any exists, and its drag moves a window by its header —
//! so these two are done here, from the graph's knowledge (the means edges of
//! act.create on the image document and of act.draw on the shape), and
//! confirmed on the screen.

use std::collections::HashSet;
use std::time::Duration;

use chrono::Utc;

use crate::*;

/// The programs that show an image document (the image editors), the ones
/// with a window of their own first.
impl Runner {
    fn image_editor_programs(&self) -> Vec<String> {
        let mut out = Vec::new();
        let g = self.s.graph();
        for e in g.in_("media.image-document", REL_SHOWS) {
            if g.is_a(&e.from, "program") {
                out.push(e.from.clone());
            }
        }
        out
    }

    /// The largest window of an image editor on screen now, with the editor's
    /// concept: where the new image is made and drawn.
    fn image_editor_window(&self, obs: Option<&Observation>) -> Option<(X11Window, String)> {
        let obs = obs?;
        let mut best: Option<X11Window> = None;
        let mut best_id = String::new();
        for p in self.image_editor_programs() {
            for w in self.visible_program_windows(obs, &p) {
                if w.title.to_lowercase().contains("welcome to") {
                    continue; // the editor's welcome screen is not its window
                }
                let bigger = match &best {
                    Some(b) => w.width * w.height > b.width * b.height,
                    None => true,
                };
                if bigger {
                    best = Some(w);
                    best_id = p.clone();
                }
            }
        }
        match best {
            Some(w) if !best_id.is_empty() => Some((w, best_id)),
            _ => None,
        }
    }

    /// The key that picks a shape's tool in an image editor: the means edge
    /// of act.draw written for the shape (GIMP: R is the rectangle select
    /// tool). Returns `(key, tool)`; empty when the graph knows no tool.
    fn tool_key_for_shape(&self, shape: &str, editor: &str) -> (String, String) {
        let g = self.s.graph();
        for e in g.out("act.draw", REL_MEANS) {
            if e.to != "act.key" || e.meta_string("scope") != shape {
                continue;
            }
            let req = e.meta_string("requires");
            if !req.is_empty() && req != editor && !g.is_a(editor, &req) {
                continue;
            }
            let k = e.meta_string("key");
            if k.is_empty() {
                continue;
            }
            return (k, e.meta_string("tool"));
        }
        (String::new(), String::new())
    }

    /// The key that asks an image editor for a new image (Ctrl+N in GIMP):
    /// the means edge of act.create written for the image document.
    fn new_image_key(&self, editor: &str) -> String {
        let g = self.s.graph();
        for e in g.out("act.create", REL_MEANS) {
            if e.to != "act.key" || e.meta_string("scope") != "media.image-document" {
                continue;
            }
            let req = e.meta_string("requires");
            if !req.is_empty() && req != editor && !g.is_a(editor, &req) {
                continue;
            }
            return e.meta_string("key");
        }
        String::new()
    }

    /// Presses a key combination ("ctrl+n", "r") in the focused window.
    fn tap_key(&mut self, ctx: &Ctx, combo: &str) -> anyhow::Result<()> {
        let combo = combo.trim().to_lowercase();
        let keys: Vec<String> = combo.split('+').map(|k| k.trim().to_string()).collect();
        if keys.is_empty() || keys[0].is_empty() {
            anyhow::bail!("no key to press");
        }
        let mods: Vec<String> = keys[..keys.len() - 1].to_vec();
        let act = self
            .deps
            .actuator
            .clone()
            .ok_or_else(|| anyhow::anyhow!("nothing to press keys with"))?;
        let m = if mods.is_empty() {
            None
        } else {
            Some(mods.as_slice())
        };
        act.tap_key(ctx, &keys[keys.len() - 1], m)
    }

    /// Closes an editor's welcome screen: the dialog is focused (its header)
    /// and Escape is pressed, the way a person dismisses it; it is confirmed
    /// gone from the window manager's list.
    fn close_welcome_dialog(&mut self, ctx: &Ctx, w: &X11Window) -> bool {
        self.event(
            "act",
            "desktop.dialog",
            "x11.windows",
            &format!(
                "the editor's welcome screen ({:?}) is closed first (Escape)",
                w.title
            ),
        );
        self.focus_window(ctx, w);
        self.last_action_at = Utc::now();
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.tap_key(ctx, "esc", None);
        }
        let deadline = scaled_deadline(Duration::from_secs(4));
        while Utc::now() < deadline {
            sleep_ctx(ctx, Duration::from_millis(300));
            let after = self.observe(ctx, false);
            if welcome_dialog(after.as_deref(), "").is_none() {
                return true;
            }
        }
        // Escape did not take: its own Close button (the ✕ of its header).
        if let Some(obs) = self.observe(ctx, false) {
            let within = Rect::new(w.x, w.y, w.x + w.width, w.y + 40);
            if let Some(btn) =
                self.s
                    .find_inside(ctx, Some(&obs), "desktop.window-button.close", within)
            {
                let (cx, cy) = btn.rect.center();
                if let Some(act) = self.deps.actuator.clone() {
                    let _ = act.click(ctx, cx, cy);
                }
                sleep_ctx(ctx, Duration::from_millis(600));
                return welcome_dialog(self.observe(ctx, false).as_deref(), "").is_none();
            }
        }
        false
    }

    /// Does an image editor's own jobs when the editor is on screen: a new
    /// image (act.create on the image document) and a shape drawn on the
    /// canvas (act.draw on a shape). It reports whether it handled the
    /// request.
    pub fn image_editor_step(
        &mut self,
        ctx: &Ctx,
        res: &Resolution,
        act_on: &str,
    ) -> (bool, anyhow::Result<()>) {
        if self.deps.actuator.is_none() || self.deps.windows.is_none() {
            return (false, Ok(()));
        }
        let g = self.s.graph();
        let is_document =
            act_on == "media.image-document" || g.is_a(act_on, "media.image-document");
        let is_canvas = act_on == "media.canvas" || g.is_a(act_on, "media.canvas");
        let mut is_shape = g.is_a(act_on, "geo.dot")
            || g.is_a(act_on, "geo.line")
            || g.is_a(act_on, "geo.rectangle")
            || g.is_a(act_on, "geo.ring")
            || g.is_a(act_on, "geo.triangle");
        let mut shape = act_on.to_string();
        if res.action_id == "act.draw" && !is_shape && (is_canvas || is_document) {
            // "draw a rectangle on the canvas": the request names the canvas,
            // the shape is in its words.
            shape = self.shape_in_request(&self.deps.request.clone());
            if shape.is_empty() {
                return (false, Ok(()));
            }
            is_shape = true;
        }
        if !((res.action_id == "act.create" && (is_document || is_canvas))
            || (res.action_id == "act.draw" && is_shape))
        {
            return (false, Ok(()));
        }
        let mut obs = self.observe(ctx, false);
        let (mut win, mut editor, found) = match self.image_editor_window(obs.as_deref()) {
            Some((w, e)) => (w, e, true),
            None => (X11Window::default(), String::new(), false),
        };
        let mut opened_by_step = false;
        if !found {
            // No image editor is open: one that is installed is opened first,
            // the way a person opens GIMP before making a new image in it.
            let mut opened = false;
            for p in self.image_editor_programs() {
                if !self.any_command_installed(&p) {
                    continue;
                }
                let cmd = launch_package(self, &p);
                if !cmd.is_empty() {
                    let mut name = short_name(&p);
                    if let Some(c) = self.s.graph().get(&p) {
                        if !c.name.is_empty() {
                            name = c.name.clone();
                        }
                    }
                    self.event(
                        "act",
                        &p,
                        "",
                        &format!(
                            "no {name} is open: it is opened first, for the {}",
                            res.action_name
                        ),
                    );
                    let run_ok = match self.deps.actuator.clone() {
                        Some(act) => act.run(ctx, &cmd).is_ok(),
                        None => false,
                    };
                    if !run_ok {
                        continue;
                    }
                    let deadline = scaled_deadline(Duration::from_secs(45));
                    while Utc::now() < deadline && !ctx.is_done() {
                        sleep_ctx(ctx, Duration::from_millis(500));
                        if let Some(cur) = self.observe(ctx, false) {
                            if let Some((_, ep)) = self.image_editor_window(Some(&cur)) {
                                editor = ep;
                                opened = true;
                                break;
                            }
                        }
                    }
                    if opened {
                        opened_by_step = true;
                        break;
                    }
                }
            }
            if !opened {
                return (false, Ok(())); // the generic path reports what is missing
            }
            obs = self.observe(ctx, false);
            if let Some((w, _)) = self.image_editor_window(obs.as_deref()) {
                win = w;
            }
        }
        let mut name = res.concept_name.clone();
        if let Some(c) = self.s.graph().get(&editor) {
            if !c.name.is_empty() {
                name = c.name.clone();
            }
        }
        // The first start's welcome screen lies over the editor's window: a
        // person closes it before going on.
        if let Some(wd) = welcome_dialog(obs.as_deref(), &editor) {
            if !self.close_welcome_dialog(ctx, &wd) {
                let msg = format!(
                    "{name}'s welcome screen could not be closed, so the {} cannot be worked in",
                    res.action_name
                );
                return (true, Err(self.fail(ctx, &msg)));
            }
            let Some(o) = self.observe(ctx, false) else {
                return (true, Err(self.cancel(ctx)));
            };
            obs = Some(o);
            if let Some((w2, _)) = self.image_editor_window(obs.as_deref()) {
                win = w2;
            }
        }
        if opened_by_step {
            // Opened by this step: it gets the human-observer stage any
            // opened program gets (its window fills the screen), as "open
            // gimp" would.
            let target = Resolution {
                concept_id: editor.clone(),
                act_on: editor.clone(),
                concept_name: name.clone(),
                action_id: "act.open".to_string(),
                ..Resolution::default()
            };
            self.maximize_opened_window(ctx, Some(&target));
            let cur = self.observe(ctx, false);
            if let Some(c) = cur
                .as_deref()
                .and_then(|o| window_by_id(&x11_windows_of(o), win.id).cloned())
            {
                win = c;
            }
        }
        if res.action_id == "act.create" {
            return (true, self.new_image_in(ctx, res, win, &editor, &name));
        }
        (
            true,
            self.draw_shape_in(ctx, res, win, &editor, &name, &shape),
        )
    }

    /// Finds the shape a request names ("draw a rectangle on the canvas")
    /// among the shapes an image editor has a tool for: the shape's own names
    /// and those of its subkinds (a square is a rectangle).
    fn shape_in_request(&self, request: &str) -> String {
        let words: Vec<String> = request
            .to_lowercase()
            .split(|c: char| !c.is_ascii_lowercase())
            .filter(|w| !w.is_empty())
            .map(|w| w.to_string())
            .collect();
        let g = self.s.graph();
        for e in g.out("act.draw", REL_MEANS) {
            if e.to != "act.key" {
                continue;
            }
            let shape = e.meta_string("scope");
            if shape.is_empty() {
                continue;
            }
            let mut names: Vec<String> = Vec::new();
            if let Some(c) = g.get(&shape) {
                names.push(c.name.to_lowercase());
                for a in &c.aliases {
                    names.push(a.to_lowercase());
                }
            }
            for sub in g.in_(&shape, REL_IS_A) {
                if let Some(c) = g.get(&sub.from) {
                    names.push(c.name.to_lowercase());
                    for a in &c.aliases {
                        names.push(a.to_lowercase());
                    }
                }
            }
            for n in &names {
                for w in &words {
                    if !n.is_empty() && w == n {
                        return shape;
                    }
                }
            }
        }
        String::new()
    }

    /// Makes a new image in an image editor's window: the editor is focused
    /// (its header, never its canvas), the new-image key is pressed, the
    /// dialog that comes up is accepted with Enter (OK is its default
    /// button), and the new image is confirmed by the editor's window title
    /// naming an untitled image, or by the dialog having gone.
    fn new_image_in(
        &mut self,
        ctx: &Ctx,
        _res: &Resolution,
        mut win: X11Window,
        editor: &str,
        name: &str,
    ) -> anyhow::Result<()> {
        let key = self.new_image_key(editor);
        if key.is_empty() {
            let msg = format!("the concept space knows no key for a new image in the {name}");
            return Err(self.fail(ctx, &msg));
        }
        let mut before: HashSet<u32> = HashSet::new();
        if let Some(obs) = self.observe(ctx, false) {
            for w in x11_windows_of(&obs) {
                before.insert(w.id);
            }
        }
        self.focus_window(ctx, &win);
        self.last_action_at = Utc::now();
        self.event(
            "act",
            editor,
            "",
            &format!("new image in the {name}: {key} (File > New) in its window"),
        );
        self.subtask(
            3,
            &format!("Create a new image in {name} ({key})"),
            true,
            None,
        );
        if let Err(e) = self.tap_key(ctx, &key) {
            let msg = format!("the new-image key could not be sent to the {name}: {e}");
            return Err(self.fail(ctx, &msg));
        }
        // The "Create a New Image" dialog: a new window of the editor (its
        // title names a new image, or it is the editor's transient), looked
        // for for a few seconds. An editor that makes the image at once
        // titles its window after an untitled image instead.
        let mut dialog: Option<X11Window> = None;
        let deadline = scaled_deadline(Duration::from_secs(8));
        while Utc::now() < deadline && !ctx.is_done() {
            sleep_ctx(ctx, Duration::from_millis(300));
            let Some(obs) = self.observe(ctx, false) else {
                continue;
            };
            let ws = x11_windows_of(&obs);
            for w in &ws {
                if !w.app()
                    || w.minimized
                    || before.contains(&w.id)
                    || w.id == win.id
                    || w.width < 150
                    || w.height < 80
                {
                    continue;
                }
                let t = w.title.to_lowercase();
                if t.contains("new image")
                    || t.contains("create")
                    || w.modal
                    || w.transient_for == win.id
                {
                    dialog = Some(w.clone());
                    break;
                }
            }
            if dialog.is_some() || titled_untitled(&ws, win.id) {
                break;
            }
        }
        let Some(dialog) = dialog else {
            let obs = self.observe(ctx, false);
            let ws = obs.as_deref().map(x11_windows_of).unwrap_or_default();
            if !titled_untitled(&ws, win.id) {
                let msg = format!("{name} did not show its new image dialog after {key}");
                return Err(self.fail(ctx, &msg));
            }
            let title = win_title(obs.as_deref(), win.id);
            let msg = format!(
                "{}: a new canvas is open in {name} ({key}): {:?}",
                self.ep_ref().request,
                title
            );
            return self.finish(STATUS_COMPLETED, &msg);
        };
        self.event(
            "met",
            "media.image-document",
            "x11.windows",
            &format!("the new image dialog is up ({:?})", dialog.title),
        );
        self.last_action_at = Utc::now();
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.tap_key(ctx, "enter", None); // OK: the dialog's default button
        }
        // The dialog goes down; the editor's window names the new image.
        let deadline = scaled_deadline(Duration::from_secs(10));
        let mut titled = false;
        while Utc::now() < deadline && !ctx.is_done() {
            sleep_ctx(ctx, Duration::from_millis(300));
            let Some(obs) = self.observe(ctx, false) else {
                continue;
            };
            let ws = x11_windows_of(&obs);
            if window_by_id(&ws, dialog.id).is_some() {
                continue;
            }
            if let Some(cur) = window_by_id(&ws, win.id) {
                win = cur.clone();
            }
            titled = titled_untitled(&ws, win.id);
            if titled {
                break;
            }
        }
        let obs = self.observe(ctx, false);
        let title = win_title(obs.as_deref(), win.id);
        if titled {
            self.event(
                "met",
                "media.image-document",
                "x11.windows",
                &format!("a new image is open in the {name} ({title:?})"),
            );
            let msg = format!(
                "{}: a new canvas is open in {name} ({key}, then OK): {title}",
                self.ep_ref().request
            );
            return self.finish(STATUS_COMPLETED, &msg);
        }
        self.event(
            "missed",
            "media.image-document",
            "x11.windows",
            &format!(
                "the new image dialog is gone but the {name} window is not titled after an untitled image ({title:?})"
            ),
        );
        let msg = format!(
            "{}: the new image was accepted in {name} ({key}, then OK); the canvas is its window's — an untitled image could not be confirmed in the window title ({title:?})",
            self.ep_ref().request
        );
        self.finish(STATUS_COMPLETED, &msg)
    }

    /// Draws a shape on an image editor's canvas: the shape's tool is picked
    /// (its key), then a rectangle of the shape's proportions is dragged out
    /// on the canvas; what the drag left along its edges is read back (a
    /// selection's dashes, a painted line).
    fn draw_shape_in(
        &mut self,
        ctx: &Ctx,
        res: &Resolution,
        mut win: X11Window,
        editor: &str,
        name: &str,
        shape: &str,
    ) -> anyhow::Result<()> {
        let (key, tool) = self.tool_key_for_shape(shape, editor);
        let mut shape_name = short_name(shape);
        if let Some(c) = self.s.graph().get(shape) {
            if !c.name.is_empty() {
                shape_name = c.name.clone();
            }
        }
        if key.is_empty() {
            let msg =
                format!("the concept space knows no tool for drawing a {shape_name} in the {name}");
            return Err(self.fail(ctx, &msg));
        }
        let needs_new = {
            let obs = self.observe(ctx, false);
            let ws = obs.as_deref().map(x11_windows_of).unwrap_or_default();
            !titled_untitled(&ws, win.id) && !canvas_open(obs.as_deref(), &win)
        };
        if needs_new {
            self.event(
                "judge",
                shape,
                "",
                &format!("the {name} shows no image to draw on: a new image is made first"),
            );
            if let Err(e) = self.new_image_in(ctx, res, win.clone(), editor, name) {
                return Err(e);
            }
            let cur = self.observe(ctx, false);
            if let Some(c) = cur
                .as_deref()
                .and_then(|o| window_by_id(&x11_windows_of(o), win.id).cloned())
            {
                win = c;
                self.focus_window(ctx, &win);
            }
        }
        self.focus_window(ctx, &win);
        self.last_action_at = Utc::now();
        let tool_name = if tool.is_empty() {
            format!("tool {key}")
        } else {
            tool.clone()
        };
        self.event(
            "act",
            editor,
            "",
            &format!(
                "draw a {shape_name} in the {name}: {key} picks the {tool_name}, the shape is dragged out on the canvas"
            ),
        );
        self.subtask(
            3,
            &format!("Draw a {shape_name} on the {name} canvas ({key}, then a drag)"),
            true,
            None,
        );
        if let Err(e) = self.tap_key(ctx, &key) {
            let msg = format!("the tool key could not be sent to the {name}: {e}");
            return Err(self.fail(ctx, &msg));
        }
        sleep_ctx(ctx, Duration::from_millis(400));
        let obs = self.observe(ctx, false);
        let (canvas, light) = canvas_rect(obs.as_deref(), &win);
        if !light {
            self.event(
                "explore",
                editor,
                "pixel.regions",
                &format!(
                    "no light canvas found in the {name} window: the rectangle is dragged in its centre"
                ),
            );
        }
        // A rectangle a third of the canvas, in its middle.
        let (gx, gy) = (canvas.x0 + canvas.w() / 3, canvas.y0 + canvas.h() / 3);
        let (tx, ty) = (
            canvas.x0 + 2 * canvas.w() / 3,
            canvas.y0 + 2 * canvas.h() / 3,
        );
        let drag_ok = match self.deps.actuator.clone() {
            Some(act) => act.drag_to(ctx, gx, gy, tx, ty),
            None => Err(anyhow::anyhow!("nothing to drag with")),
        };
        if let Err(e) = drag_ok {
            let msg =
                format!("the {shape_name} could not be dragged out on the {name} canvas: {e}");
            return Err(self.fail(ctx, &msg));
        }
        sleep_ctx(ctx, Duration::from_millis(500));
        self.event(
            "act",
            editor,
            "",
            &format!(
                "dragged the {shape_name} out on the canvas: ({gx},{gy}) → ({tx},{ty}) [canvas {}]",
                fmt_rect(canvas)
            ),
        );
        let drawn = Rect::new(gx, gy, tx, ty);
        if let Some(after) = self.observe(ctx, false) {
            if let Some(share) = edge_marks(Some(&after), drawn) {
                self.event(
                    "met",
                    shape,
                    "pixel.regions",
                    &format!(
                        "the {shape_name}'s outline is on screen along the dragged edges ({:.0}% of the edge differs from the canvas)",
                        share * 100.0
                    ),
                );
                let msg = format!(
                    "{}: a {shape_name} was dragged out on the {name} canvas with the {tool_name} ({key}), {}x{} at ({},{}) — its outline is on screen",
                    self.ep_ref().request,
                    drawn.w(),
                    drawn.h(),
                    drawn.x0,
                    drawn.y0
                );
                return self.finish(STATUS_COMPLETED, &msg);
            }
        }
        let msg = format!(
            "{}: a {shape_name} was dragged out on the {name} canvas with the {tool_name} ({key}), {}x{} at ({},{}); its outline could not be confirmed on screen",
            self.ep_ref().request,
            drawn.w(),
            drawn.h(),
            drawn.x0,
            drawn.y0
        );
        self.finish(STATUS_COMPLETED, &msg)
    }
}

/// A window's title in the window manager's list ("" when it is not listed).
pub fn win_title(obs: Option<&Observation>, id: u32) -> String {
    let Some(obs) = obs else {
        return String::new();
    };
    let ws = x11_windows_of(obs);
    match window_by_id(&ws, id) {
        Some(w) => w.title.trim().to_string(),
        None => String::new(),
    }
}

/// Reports whether the window manager lists the window with a title naming
/// an untitled image ("[Untitled]-1.0 … – GIMP").
pub fn titled_untitled(ws: &[X11Window], id: u32) -> bool {
    match window_by_id(ws, id) {
        Some(w) => w.title.to_lowercase().contains("untitled"),
        None => false,
    }
}

/// The window with the given id in the window manager's list (not minimized).
pub fn window_by_id(ws: &[X11Window], id: u32) -> Option<&X11Window> {
    if id == 0 {
        return None;
    }
    ws.iter().find(|w| w.id == id && !w.minimized)
}

/// Where the image lies inside an editor's window: the light area (a new
/// image is white) around the window's centre, measured out to its edges; the
/// second result says whether such an area was found — else the window's
/// central region is given (the toolbox and the docks sit at its sides, so
/// the middle is the canvas).
pub fn canvas_rect(obs: Option<&Observation>, win: &X11Window) -> (Rect, bool) {
    let wr = win.rect();
    let central = Rect::new(
        wr.x0 + wr.w() / 4,
        wr.y0 + wr.h() / 5,
        wr.x0 + 3 * wr.w() / 4,
        wr.y0 + 4 * wr.h() / 5,
    );
    let Some(obs) = obs else {
        return (central, false);
    };
    if obs.pix.is_empty() {
        return (central, false);
    }
    let (mut cx, mut cy) = wr.center();
    cx = obs.w.saturating_sub(1).min(cx.max(0));
    cy = obs.h.saturating_sub(1).min(cy.max(0));
    let base = obs.pix[(cy * obs.w + cx) as usize];
    if lum(base) < 170 {
        return (central, false); // not a light canvas under the centre: the central region
    }
    let same = |x: i32, y: i32| -> bool {
        if x < wr.x0
            || y < wr.y0
            || x >= wr.x1
            || y >= wr.y1
            || x < 0
            || y < 0
            || x >= obs.w
            || y >= obs.h
            || x == 0
            || y == 0
        {
            return false;
        }
        lum(obs.pix[(y * obs.w + x) as usize]) >= 170
    };
    let mut x0 = cx;
    while x0 > wr.x0 && same(x0 - 1, cy) {
        x0 -= 1;
    }
    let mut x1 = cx;
    while x1 < wr.x1 - 1 && same(x1 + 1, cy) {
        x1 += 1;
    }
    let mut y0 = cy;
    while y0 > wr.y0 && same(cx, y0 - 1) {
        y0 -= 1;
    }
    let mut y1 = cy;
    while y1 < wr.y1 - 1 && same(cx, y1 + 1) {
        y1 += 1;
    }
    // The last light pixel is x1/y1: the rect is half-open.
    let r = Rect::new(x0, y0, x1 + 1, y1 + 1);
    if r.w() < 120 || r.h() < 90 {
        return (central, false);
    }
    (r, true)
}

/// A pixel's brightness.
pub fn lum(c: Rgb) -> i32 {
    (c.r as i32 + c.g as i32 + c.b as i32) / 3
}

/// Reports whether the editor's window shows an image: a light area (the
/// canvas) fills much of the window's centre.
pub fn canvas_open(obs: Option<&Observation>, win: &X11Window) -> bool {
    let Some(obs) = obs else {
        return false;
    };
    let (c, light) = canvas_rect(Some(obs), win);
    light && c.w() >= 120 && c.h() >= 90
}

/// Measures what lies along a rectangle's top and left edges against the
/// canvas inside it: the share of edge pixels that differ from the canvas
/// colour. A selection's dashes show as a share between a tenth and all of
/// it; nothing drawn shows as none.
pub fn edge_marks(obs: Option<&Observation>, r: Rect) -> Option<f64> {
    let obs = obs?;
    if obs.pix.is_empty() || r.w() < 20 || r.h() < 20 {
        return None;
    }
    let (cx, cy) = r.center();
    // The canvas colour: a point a little inside the rectangle.
    let ix = (r.x1 - 5).min((r.x0 + 4).max(cx));
    let iy = (r.y1 - 5).min((r.y0 + 4).max(cy));
    let base = obs.pix[(iy * obs.w + ix) as usize];
    let mut differ = 0;
    let mut total = 0;
    let mut count = |x: i32, y: i32| {
        if x < 0 || y < 0 || x >= obs.w || y >= obs.h {
            return;
        }
        total += 1;
        if dist(obs.pix[(y * obs.w + x) as usize], base) > 110 {
            differ += 1;
        }
    };
    // The outline is one pixel wide and may sit a pixel off the drag line:
    // five rows around the top edge, five columns around the left edge.
    for dy in [-2, -1, 0, 1, 2] {
        for x in r.x0 + 6..r.x1 - 6 {
            count(x, r.y0 + dy);
        }
    }
    for dx in [-2, -1, 0, 1, 2] {
        for y in r.y0 + 6..r.y1 - 6 {
            count(r.x0 + dx, y);
        }
    }
    if total == 0 {
        return None;
    }
    let share = differ as f64 / total as f64;
    if share >= 0.04 { Some(share) } else { None }
}

/// An editor's welcome window ("Welcome to GIMP 3.2.2"), shown on the first
/// start over the editor's own window.
pub fn welcome_dialog(obs: Option<&Observation>, _editor: &str) -> Option<X11Window> {
    let obs = obs?;
    for w in x11_windows_of(obs) {
        if w.app() && !w.minimized && w.title.to_lowercase().contains("welcome to") {
            return Some(w);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::*;

    use std::sync::Arc;

    fn fill_rect(img: &mut Frame, r: Rect, c: [u8; 4]) {
        for y in r.y0..r.y1 {
            for x in r.x0..r.x1 {
                img.set(x, y, c);
            }
        }
    }

    fn seeded_runner() -> Runner {
        let s = Space::new_space(None, "", Config::default()).expect("the seeded space opens");
        Runner::new(RunnerDeps {
            space: Some(s),
            ..Default::default()
        })
    }

    const GIMP_WINDOWS: &str = concat!(
        r#"{"windows":[{"id":1,"title":"GNU Image Manipulation Program","class":"Gimp","instance":"gimp","type":"normal","x":0,"y":27,"width":810,"height":634},"#,
        r#"{"id":2,"title":"Welcome to GIMP 3.2.2","class":"Gimp","instance":"gimp","type":"dialog","x":81,"y":27,"width":657,"height":790}]}"#
    );

    fn gimp_ws() -> Vec<X11Window> {
        vec![
            X11Window {
                id: 1,
                title: "GNU Image Manipulation Program".to_string(),
                class: "Gimp".to_string(),
                instance: "gimp".to_string(),
                type_: "normal".to_string(),
                x: 0,
                y: 27,
                width: 810,
                height: 634,
                stack_rank: 1,
                ..X11Window::default()
            },
            X11Window {
                id: 2,
                title: "Welcome to GIMP 3.2.2".to_string(),
                class: "Gimp".to_string(),
                instance: "gimp".to_string(),
                type_: "dialog".to_string(),
                x: 81,
                y: 27,
                width: 657,
                height: 790,
                stack_rank: 2,
                ..X11Window::default()
            },
        ]
    }

    #[test]
    fn image_editor_keys_from_graph() {
        let r = seeded_runner();
        assert_eq!(r.new_image_key("app.gimp"), "ctrl+n");
        assert_eq!(r.new_image_key("app.firefox"), "");
        let (key, tool) = r.tool_key_for_shape("geo.rectangle", "app.gimp");
        assert_eq!(key, "r");
        assert!(tool.contains("rectangle"), "tool = {tool:?}");
        assert_eq!(r.tool_key_for_shape("geo.triangle", "app.gimp").0, "");
        let progs = r.image_editor_programs();
        assert!(
            progs.iter().any(|p| p == "app.gimp"),
            "image editors = {progs:?}"
        );
        assert!(
            !progs.iter().any(|p| p == "app.vlc"),
            "VLC is not an image editor"
        );
    }

    #[test]
    fn image_editor_window_skips_the_welcome_dialog() {
        let r = seeded_runner();
        let img = Frame::filled(1920, 1080, [255, 255, 255, 255]);
        let obs = Observation::new_shared(0, Some(Arc::new(img)), None);
        obs.set_windows(GIMP_WINDOWS);
        let (win, editor) = r
            .image_editor_window(Some(&obs))
            .expect("the editor's window");
        assert_eq!(editor, "app.gimp");
        assert_eq!(win.id, 1);
        assert_eq!(win.title, "GNU Image Manipulation Program");
        let wd = welcome_dialog(Some(&obs), "app.gimp").expect("the welcome dialog");
        assert_eq!(wd.id, 2);
        assert!(r.image_editor_window(None).is_none());
        assert_eq!(win_title(Some(&obs), 1), "GNU Image Manipulation Program");
        assert_eq!(win_title(Some(&obs), 9), "");
        assert_eq!(win_title(None, 1), "");
    }

    #[test]
    fn shape_in_request_finds_the_shape_word() {
        let r = seeded_runner();
        for (text, want) in [
            ("draw a rectangle on the canvas", "geo.rectangle"),
            ("draw a Rect in gimp", "geo.rectangle"),
            ("draw a square on the canvas", "geo.rectangle"), // a square is a rectangle
            ("draw a circle on the canvas", ""),
            ("draw something", ""),
            ("draw the rectangular thing", ""), // not an alias: only whole words
        ] {
            assert_eq!(r.shape_in_request(text), want, "shape_in_request({text:?})");
        }
    }

    #[test]
    fn window_by_id_and_untitled_titles() {
        let ws = gimp_ws();
        assert_eq!(window_by_id(&ws, 1).map(|w| w.id), Some(1));
        assert_eq!(window_by_id(&ws, 2).map(|w| w.id), Some(2));
        assert!(window_by_id(&ws, 0).is_none());
        assert!(window_by_id(&ws, 9).is_none());
        assert!(!titled_untitled(&ws, 1));
        let titled = vec![X11Window {
            id: 7,
            title: "[Untitled]-1.0 (imported) – GIMP".to_string(),
            ..X11Window::default()
        }];
        assert!(titled_untitled(&titled, 7));
        assert!(!titled_untitled(&titled, 8));
        let mut minimized = titled.clone();
        minimized[0].minimized = true;
        assert!(
            !titled_untitled(&minimized, 7),
            "a minimized window is not on screen"
        );
    }

    #[test]
    fn canvas_rect_finds_the_light_canvas() {
        let win = X11Window {
            x: 0,
            y: 27,
            width: 1920,
            height: 1053,
            ..X11Window::default()
        };
        let mut img = Frame::filled(1920, 1080, [60, 60, 60, 255]);
        fill_rect(
            &mut img,
            Rect::new(300, 200, 1500, 900),
            [255, 255, 255, 255],
        );
        let obs = Observation::new(0, Some(Arc::new(img)), None);
        let (c, light) = canvas_rect(Some(&obs), &win);
        assert!(light, "a white canvas must be found (got {c:?})");
        assert_eq!(c, Rect::new(300, 200, 1500, 900));
        assert!(canvas_open(Some(&obs), &win));
        // A dark window gives its central region and says so.
        let dark = Frame::filled(1920, 1080, [60, 60, 60, 255]);
        let obs = Observation::new(0, Some(Arc::new(dark)), None);
        let (c, light) = canvas_rect(Some(&obs), &win);
        assert!(!light);
        assert_eq!(c, Rect::new(480, 237, 1440, 869));
        assert!(!canvas_open(Some(&obs), &win));
        assert!(!canvas_open(None, &win));
    }

    #[test]
    fn edge_marks_finds_a_selection_outline() {
        let r = Rect::new(400, 300, 800, 600);
        let plain = Frame::filled(1920, 1080, [255, 255, 255, 255]);
        let obs = Observation::new(0, Some(Arc::new(plain)), None);
        assert!(
            edge_marks(Some(&obs), r).is_none(),
            "a plain canvas shows marks"
        );
        assert!(edge_marks(None, r).is_none());
        let mut img = Frame::filled(1920, 1080, [255, 255, 255, 255]);
        let black = [0, 0, 0, 255];
        for x in r.x0..r.x1 {
            if x % 8 < 4 {
                img.set(x, r.y0, black); // dashes along the top edge
            }
        }
        for y in r.y0..r.y1 {
            if y % 8 < 4 {
                img.set(r.x0, y, black); // dashes along the left edge
            }
        }
        let obs = Observation::new(0, Some(Arc::new(img)), None);
        let share = edge_marks(Some(&obs), r).expect("the dashed outline shows marks");
        assert!(
            (0.05..=0.5).contains(&share),
            "dashed outline share = {share}"
        );
    }

    /// VLC refuses to run as root: the concept space knows the refusal, the
    /// probe and the fix — and the fix is not taken for a way of opening or
    /// installing VLC (it is scoped to its own action)
    /// (Go: TestVlcRootRefusalKnowledge).
    #[test]
    fn vlc_root_refusal_knowledge() {
        let g = seed_graph();
        let mut found = false;
        for e in g.out("app.vlc", REL_DONE_BY) {
            if e.meta_string("action") != ROOT_REFUSAL_ACTION {
                continue;
            }
            found = true;
            assert!(
                e.meta_string("check")
                    .contains("not supposed to be run as root"),
                "check = {:?}, want VLC's refusal text",
                e.meta_string("check")
            );
            let cmd = e.meta_string("cmd");
            assert!(
                cmd.contains("geteuid/getppid") && cmd.contains("/usr/bin/vlc"),
                "fix = {cmd:?}, want the documented geteuid -> getppid switch on the launcher"
            );
            assert_eq!(e.meta_string("probe"), "vlc --version");
        }
        assert!(found, "no root-refusal knowledge for VLC");
        let s = new_test_space();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            ..Default::default()
        });
        for act in ["act.open", "act.install"] {
            let res = Resolution {
                concept_id: "app.vlc".into(),
                act_on: "app.vlc".into(),
                action_id: act.into(),
                ..Default::default()
            };
            for c in r.commands_for(
                &res,
                &Plan {
                    command: true,
                    ..Default::default()
                },
            ) {
                assert!(
                    !c.contains("sed "),
                    "the root fix {c:?} is listed as a {act} command of VLC"
                );
            }
        }
        let rr = r
            .known_root_refusal("app.vlc")
            .expect("knownRootRefusal(app.vlc)");
        assert!(
            !rr.fix.is_empty() && !rr.probe.is_empty() && !rr.check.is_empty(),
            "knownRootRefusal(app.vlc) = {rr:?}"
        );
        assert!(
            r.known_root_refusal("app.gimp").is_none(),
            "GIMP is not known to refuse root"
        );
    }

    /// The probe reads the refusal from what the program prints
    /// (Go: TestProgramRefusesRootProbe).
    #[test]
    fn program_refuses_root_probe() {
        let (refused, said) = program_refuses_root(
            "echo 'VLC is not supposed to be run as root. Sorry.'; exit 1",
            "not supposed to be run as root",
        );
        assert!(refused, "refused = {refused}, said {said:?}");
        assert!(
            said.contains("not supposed to be run as root"),
            "said = {said:?}"
        );
        let (refused, _) = program_refuses_root(
            "echo 'VLC version 3.0.23 Vetinari'",
            "not supposed to be run as root",
        );
        assert!(!refused, "a version banner is not a refusal");
        let (refused, _) = program_refuses_root("", "x");
        assert!(!refused, "no probe: nothing refused");
    }

    /// A program with no refusal recorded, or not root: nothing stands in the
    /// way and nothing is run (Go: TestAllowRootLaunchNothingKnown).
    #[test]
    fn allow_root_launch_nothing_known() {
        let s = new_test_space();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            ..Default::default()
        });
        let gimp = Resolution {
            concept_id: "app.gimp".into(),
            concept_name: "GIMP".into(),
            ..Default::default()
        };
        let why = r.allow_root_launch(&Ctx::background(), &gimp, "app.gimp");
        assert!(why.is_empty(), "GIMP has no root refusal, yet: {why:?}");
        let none = Resolution {
            concept_id: "app.nosuchprogram".into(),
            concept_name: "nosuchprogram".into(),
            ..Default::default()
        };
        let why = r.allow_root_launch(&Ctx::background(), &none, "app.nosuchprogram");
        assert!(why.is_empty(), "unknown program: {why:?}");
    }

    /// A button read on GIMP's header while its welcome dialog lies over it is
    /// the dialog's: it is not clicked (Go: TestButtonOfAnotherWindow).
    #[test]
    fn button_of_another_window_is_not_the_editors_own() {
        let ws = gimp_ws();
        assert!(
            button_of_another_window(&ws, 1, Rect::new(712, 33, 732, 53)),
            "the welcome dialog's close button was taken for GIMP's own"
        );
        assert!(
            !button_of_another_window(&ws, 1, Rect::new(762, 32, 782, 52)),
            "GIMP's own maximize button, right of the dialog, was taken for another window's"
        );
        assert!(
            !button_of_another_window(&ws, 2, Rect::new(712, 33, 732, 53)),
            "a window's own button is not another window's"
        );
    }
}
