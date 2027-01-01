//! Port of `backend/internal/execution-engine/concept-space/v1/background_verify.go`.
//!
//! Confirming a background color when the desktop's own pixels cannot show it
//! (a maximized window covers it): the setting the host command wrote is read
//! back from the desktop's configuration, and windows covering the desktop are
//! minimized before the change so it can be seen and verified on screen.

use crate::*;

use std::sync::{Arc, LazyLock};
use std::time::Duration;

use chrono::Utc;

use regex::Regex;

/// Whether any of the desktop surface shows on the screen: the wallpaper
/// between the windows (Go's `desktopVisibleIn`).
pub fn desktop_visible_in(obs: &Observation) -> bool {
    if obs.w <= 0 {
        return false;
    }
    for l in obs.layers().layers.iter() {
        if l.kind == LAYER_DESKTOP && l.visible_area > 0 {
            return true;
        }
    }
    false
}

/// The xfconf-query setter in a host command: connection, property, value.
static XFCONF_SET_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"xfconf-query\s+-c\s+(\S+)\s+-p\s+(\S+)\s+(?:--create\s+)?-s\s+('[^']*'|"[^"]*"|\S+)"#)
        .expect("valid xfconf regex")
});

/// The gsettings setter in a host command: schema, key, value.
static GSETTINGS_SET_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"gsettings\s+set\s+(\S+)\s+(\S+)\s+('[^']*'|"[^"]*"|\S+)"#).expect("valid gsettings regex")
});

/// Derives the command that reads a setting back from the host command that
/// wrote the color: an xfconf-query set becomes the same query without its
/// `-s` value (with the shell set-up before it kept, so a per-monitor variable
/// still expands), and a gsettings set becomes its get (Go's
/// `settingReadbackCommand`).
pub fn setting_readback_command(cmd: &str, want_hex: &str) -> Option<String> {
    let want = want_hex.trim().to_lowercase();
    let bare = want.strip_prefix('#').unwrap_or(&want);
    if bare.is_empty() {
        return None;
    }
    // The value written may be the color itself ("#ff8000") or the flat image
    // of it the desktop sets as its wallpaper (".../colorff8000.png").
    let same = |v: &str| -> bool {
        let v = v.trim().trim_matches(|c| c == '\'' || c == '"').to_lowercase();
        v == want || v.contains(bare)
    };
    for m in XFCONF_SET_RE.captures_iter(cmd) {
        let whole = m.get(0).expect("group 0");
        let value = m.get(3).expect("group 3");
        if !same(value.as_str()) {
            continue;
        }
        let conn = m.get(1).expect("group 1").as_str();
        let prop = m.get(2).expect("group 2").as_str();
        return Some(format!(
            "{}xfconf-query -c {conn} -p {prop}",
            &cmd[..whole.start()]
        ));
    }
    for m in GSETTINGS_SET_RE.captures_iter(cmd) {
        let value = m.get(3).expect("group 3");
        if same(value.as_str()) {
            return Some(format!("gsettings get {} {}", &m[1], &m[2]));
        }
    }
    None
}

/// The share of the screen covered by application windows: when nearly all of
/// it is, the desktop's own pixels cannot show a background color that was set
/// (Go's `screenCoveredShare`).
pub fn screen_covered_share(obs: &Observation) -> f64 {
    if obs.w <= 0 || obs.h <= 0 {
        return 0.0;
    }
    let mut wins: Vec<Rect> = Vec::new();
    for w in x11_windows_of(obs) {
        if w.minimized || !w.app() {
            continue;
        }
        let r = w.rect().clamp(obs.w, obs.h);
        if r.w() > 0 && r.h() > 0 {
            wins.push(r);
        }
    }
    if wins.is_empty() {
        return 0.0;
    }
    const GRID: i32 = 12;
    let (mut covered, mut total) = (0i32, 0i32);
    for gy in 0..GRID {
        for gx in 0..GRID {
            let x = (gx * 2 + 1) * obs.w / (GRID * 2);
            let y = (gy * 2 + 1) * obs.h / (GRID * 2);
            total += 1;
            for r in &wins {
                if r.contains_point(x, y) {
                    covered += 1;
                    break;
                }
            }
        }
    }
    if total == 0 {
        return 0.0;
    }
    covered as f64 / total as f64
}

/// The application windows on screen now (the current workspace's, not
/// minimized, in the way of the desktop) (Go's `coveringWindowIDs`).
pub fn covering_window_ids(obs: &Observation) -> Vec<u32> {
    let mut out = Vec::new();
    let (cur, _) = x11_desktops(obs);
    for w in x11_windows_of(obs) {
        if !w.app() || w.minimized || w.width <= 0 || w.height <= 0 {
            continue;
        }
        if cur >= 0 && w.desktop >= 0 && w.desktop != cur {
            continue;
        }
        out.push(w.id);
    }
    out
}

impl Runner {
    /// Confirms a background color the pixels cannot show — a maximized window
    /// covers the desktop — by reading the setting the host command wrote back
    /// from the desktop's own configuration (xfconf, gsettings). It is only
    /// used when the desktop is not visible at all: where the desktop can be
    /// seen, its pixels decide. `Err` says what stopped it when it could not
    /// confirm (for the episode timeline) (Go's `backgroundSettingReadsBack`).
    pub fn background_setting_reads_back(
        &mut self,
        ctx: &Ctx,
        obs: &Arc<Observation>,
        res: &Resolution,
        e: &ExpectationState,
    ) -> Result<String, String> {
        if e.want_color.is_empty() {
            return Err(String::new());
        }
        if !is_background_thing(self.s.graph(), &res.concept_id) && !is_background_thing(self.s.graph(), &res.act_on) {
            return Err(String::new());
        }
        if self.plan.primitive != "act.run" {
            return Err("the way is not a command".to_string());
        }
        if desktop_visible_in(obs) {
            return Err("the desktop shows on screen: its pixels decide".to_string());
        }
        if !self.plan.params.get("host").and_then(|v| v.as_bool()).unwrap_or(false) {
            return Err("the command is not a host command".to_string());
        }
        let tpl = self.plan.params.get("cmd").and_then(|v| v.as_str()).unwrap_or("");
        if tpl.is_empty() {
            return Err("no command to read back".to_string());
        }
        let tpl = tpl.to_string();
        let Ok(cmd) = self.fill_command(res, &tpl) else {
            return Err(String::new());
        };
        let Some(read) = setting_readback_command(&cmd, &e.want_color) else {
            return Err(format!("no setting readback known for: {}", clip_text(&cmd, 80)));
        };
        // The actuator under the stepping guard: reading a setting is not a
        // step on the screen (the guard wraps the actuator with only the
        // action methods).
        let act = self.raw_actuator();
        let Some(rd) = act.filter(|a| a.can_read()) else {
            return Err("the actuator cannot read a command's output".to_string());
        };
        let out: String = match rd.read(ctx, &read) {
            Ok(o) => o,
            Err(err) => return Err(format!("readback failed: {err}")),
        };
        if out.to_lowercase().contains(&e.want_color.trim_start_matches('#').to_lowercase()) {
            return Ok(format!(
                "the desktop is covered by windows; the setting reads back {} ({read})",
                out.trim()
            ));
        }
        Err(format!("the setting reads {:?}, not {}", out.trim(), e.want_color))
    }

    /// Whether the desktop's own settings hold the background color `want_hex`:
    /// Xfce's xfconf backdrop (color1, or the flat image of the color whose
    /// path names it) or GNOME's primary-color. It is how a changed background
    /// is confirmed when the desktop is covered by windows and its pixels are
    /// not on screen (Go's `backgroundSettingShows`).
    pub fn background_setting_shows(&mut self, ctx: &Ctx, want_hex: &str) -> bool {
        let want = want_hex.trim().to_lowercase();
        if want.len() != 7 || !want.starts_with('#') {
            return false;
        }
        let Some(rd) = self.raw_actuator().filter(|a| a.can_read()) else {
            return false;
        };
        let mut out = String::new();
        for command in [
            "xfconf-query -c xfce4-desktop -l -v 2>/dev/null | grep -iE 'color1|last-image'",
            "gsettings get org.gnome.desktop.background primary-color 2>/dev/null",
        ] {
            if let Ok(s) = rd.read(ctx, command) {
                out += &s.to_lowercase();
            }
        }
        out.contains(&want) || out.contains(want.trim_start_matches('#'))
    }

    /// Records the background color confirmed from the desktop's settings, so
    /// a question about it answers with what was set even while the desktop is
    /// covered by windows (Go's `rememberBackgroundColor`).
    pub fn remember_background_color(&mut self, hex: &str) {
        let hex = hex.trim().to_lowercase();
        if hex.len() != 7 || !hex.starts_with('#') {
            return;
        }
        self.s.memory().set_fact_meta(
            "background.color",
            "background",
            serde_json::json!(hex),
            0.9,
            "setting",
            Duration::ZERO,
            RevisionMeta {
                cause: "observed".to_string(),
                source: "setting".to_string(),
                confidence: 0.85,
                reason: format!("desktop background color set: {hex}"),
                ..Default::default()
            },
        );
    }

    /// Minimizes the windows covering the desktop before a background color
    /// command runs, so the change can be seen and verified on the screen
    /// itself. The window ids are kept to show them again when the task ends
    /// (Go's `uncoverDesktopForBackground`).
    pub fn uncover_desktop_for_background(&mut self, ctx: &Ctx) {
        let Some(a) = self.deps.actuator.clone() else {
            return;
        };
        if self.deps.windows.is_none() || ctx.is_done() {
            return;
        }
        let Some(obs) = self.observe(ctx, false) else {
            return;
        };
        let ids = covering_window_ids(&obs);
        if ids.is_empty() {
            return;
        }
        self.event(
            "act",
            "desktop",
            "x11.windows",
            &format!(
                "the desktop is covered by {} window(s): minimize them first so the background change can be seen and verified",
                ids.len()
            ),
        );
        self.subtask(
            3,
            &format!("Uncover the desktop: minimize {} window(s) covering it", ids.len()),
            true,
            None,
        );
        for id in &ids {
            let _ = a.run_sync(
                ctx,
                &format!(
                    "xdotool windowminimize {id} 2>/dev/null || wmctrl -i -r 0x{id:x} -b add,hidden 2>/dev/null"
                ),
            );
            self.bg_hidden.push(*id);
        }
        // Wait a moment for the windows to be gone and the desktop to show.
        let deadline = Utc::now() + chrono::Duration::from_std(scaled_dur(Duration::from_secs(2))).unwrap_or_default();
        while Utc::now() < deadline && ctx.is_live() {
            sleep_ctx(ctx, Duration::from_millis(150));
            if let Some(o) = self.observe(ctx, false) {
                if desktop_visible_in(&o) || screen_covered_share(&o) < 0.2 {
                    break;
                }
            } else {
                break;
            }
        }
    }

    /// Shows again the windows minimized to change the background, as a person
    /// brings their windows back after changing it (Go's
    /// `restoreBackgroundWindows`).
    pub fn restore_background_windows(&mut self, ctx: &Ctx) {
        if self.bg_hidden.is_empty() {
            return;
        }
        let Some(act) = self.raw_actuator() else {
            return;
        };
        let ids: Vec<u32> = std::mem::take(&mut self.bg_hidden);
        if ctx.is_done() {
            return;
        }
        for id in &ids {
            let _ = act.run_sync(
                ctx,
                &format!("wmctrl -i -a 0x{id:x} 2>/dev/null || xdotool windowmap {id} 2>/dev/null || xdotool windowactivate {id} 2>/dev/null"),
            );
        }
        self.event(
            "act",
            "desktop",
            "x11.windows",
            &format!("the {} window(s) minimized to change the background are shown again", ids.len()),
        );
    }
}

#[cfg(test)]
mod workday_readback_tests {
    use super::*;

    /// Go: `TestSettingReadbackCommand` (workday_fixes_test.go).
    #[test]
    fn test_setting_readback_command() {
        // colorOfOrange is the hex the seed graph gives the color orange.
        const COLOR_OF_ORANGE: &str = "#f08020";
        let xfce = r#"mon=$(xrandr --query | awk '/ connected/{print $1; exit}'); xfconf-query -c xfce4-desktop -p /backdrop/screen0/monitor$mon/workspace0/color-style -s 1 --create -t int; xfconf-query -c xfce4-desktop -p /backdrop/screen0/monitor$mon/workspace0/color1 -s '#ff8000' --create -t string"#;
        let Some(got) = setting_readback_command(xfce, "#ff8000") else {
            panic!("no readback for the xfce color command");
        };
        assert!(
            got.starts_with("mon=$(xrandr")
                && got.ends_with("xfconf-query -c xfce4-desktop -p /backdrop/screen0/monitor$mon/workspace0/color1"),
            "xfce readback = {got:?}, want the shell set-up kept and the color query without -s"
        );
        assert!(
            !got.contains(COLOR_OF_ORANGE),
            "xfce readback still names the color it wrote: {got:?}"
        );
        assert!(
            setting_readback_command(xfce, "#00ff00").is_none(),
            "a color the command never wrote must not be read back"
        );
        // The Xfce way that sets a flat image of the color as the wallpaper.
        let xfce_img = r#"mon=$(xrandr --query | awk '/ connected/{print $1; exit}'); xfconf-query -c xfce4-desktop -p /backdrop/screen0/monitor$mon/workspace0/last-image -s /tmp/concept-space/colorff8000.png --create -t string; xfconf-query -c xfce4-desktop -p /backdrop/screen0/monitor$mon/workspace0/image-style -s 5 --create -t int"#;
        match setting_readback_command(xfce_img, "#ff8000") {
            Some(got) if got.ends_with("xfconf-query -c xfce4-desktop -p /backdrop/screen0/monitor$mon/workspace0/last-image") => {}
            other => panic!("xfce image readback = {other:?}"),
        }
        // The GNOME way: gsettings set ... primary-color '#ff8000'.
        let gnome = "gsettings set org.gnome.desktop.background picture-options 'none' && gsettings set org.gnome.desktop.background primary-color '#ff8000'";
        match setting_readback_command(gnome, "#ff8000") {
            Some(got) if got == "gsettings get org.gnome.desktop.background primary-color" => {}
            other => panic!("gsettings readback = {other:?}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setting_readback_command_turns_a_set_into_a_get() {
        // xfconf: the query without its -s value.
        let cmd = "xfconf-query -c xfce4-desktop -p /backdrop/screen0/monitor0/workspace0/color1 --create -s '#ff8000'";
        assert_eq!(
            setting_readback_command(cmd, "#ff8000").as_deref(),
            Some("xfconf-query -c xfce4-desktop -p /backdrop/screen0/monitor0/workspace0/color1")
        );
        // The shell set-up before it (a per-monitor variable) is kept.
        let cmd = "MON=HDMI-1; xfconf-query -c xfce4-desktop -p /backdrop/screen0/monitor$MON/workspace0/color1 -s \"#ff8000\"";
        assert_eq!(
            setting_readback_command(cmd, "ff8000").as_deref(),
            Some("MON=HDMI-1; xfconf-query -c xfce4-desktop -p /backdrop/screen0/monitor$MON/workspace0/color1")
        );
        // A flat image of the color names it in its path.
        let cmd = "xfconf-query -c xfce4-desktop -p /backdrop/screen0/monitor0/workspace0/last-image -s /usr/share/backgrounds/colorff8000.png";
        assert_eq!(
            setting_readback_command(cmd, "#ff8000").as_deref(),
            Some("xfconf-query -c xfce4-desktop -p /backdrop/screen0/monitor0/workspace0/last-image")
        );
        // gsettings: set becomes get.
        let cmd = "gsettings set org.gnome.desktop.background primary-color '#ff8000'";
        assert_eq!(
            setting_readback_command(cmd, "#ff8000").as_deref(),
            Some("gsettings get org.gnome.desktop.background primary-color")
        );
        // Another color is not what the command wrote.
        assert!(setting_readback_command(cmd, "#00ff00").is_none());
        assert!(setting_readback_command("", "#ff8000").is_none());
        assert!(setting_readback_command(cmd, "#").is_none());
    }

    #[test]
    fn screen_covered_share_counts_the_application_windows() {
        let obs = Observation::new_shared(0, None, None);
        obs.set_windows(r#"{"windows":[]}"#);
        assert_eq!(screen_covered_share(&obs), 0.0);
        let obs = Observation::new_shared(0, None, None);
        obs.set_windows(r#"{"windows":[{"id":1,"title":"Term","class":"Xfce4-terminal","type":"normal","x":0,"y":0,"width":1920,"height":1080}]}"#);
        // The observation carries no pixels: its w/h are 0 until a frame is
        // wrapped. Build it from a frame instead.
        let obs2 = Observation::new_shared(2, Some(Arc::new(Frame::filled(1920, 1080, [0, 0, 0, 255]))), None);
        obs2.set_windows(r#"{"windows":[{"id":1,"title":"Term","class":"Xfce4-terminal","type":"normal","x":0,"y":0,"width":1920,"height":1080}]}"#);
        assert_eq!(screen_covered_share(&obs2), 1.0);
        let _ = obs;
        // Half the screen covered by a window on the left.
        let obs3 = Observation::new_shared(3, Some(Arc::new(Frame::filled(1000, 1000, [0, 0, 0, 255]))), None);
        obs3.set_windows(r#"{"windows":[{"id":1,"title":"Term","class":"Xfce4-terminal","type":"normal","x":0,"y":0,"width":500,"height":1000}]}"#);
        let share = screen_covered_share(&obs3);
        assert!((0.4..=0.6).contains(&share), "half covered, got {share}");
    }

    #[test]
    fn covering_window_ids_skips_other_desktops_and_minimized_windows() {
        let obs = Observation::new_shared(0, None, None);
        obs.set_windows(
            r#"{"desktop":0,"windows":[
                {"id":1,"title":"Term","class":"Xfce4-terminal","type":"normal","x":0,"y":0,"width":400,"height":300,"desktop":0},
                {"id":2,"title":"Other","class":"x","type":"normal","x":0,"y":0,"width":400,"height":300,"desktop":1},
                {"id":3,"title":"Min","class":"x","type":"normal","x":0,"y":0,"width":400,"height":300,"desktop":0,"visible":false}]}"#,
        );
        assert_eq!(covering_window_ids(&obs), vec![1]);
    }
}

/// Go: `r3i_fixes_test.go` — the covered background confirmed from the
/// desktop's own settings, and the Xfce command that replaces an image
/// wallpaper.
#[cfg(test)]
mod r3i_fixes_tests {
    use super::*;
    use crate::test_support::*;

    use std::sync::Arc;
    use std::time::Duration;

    /// An actuator that answers a command's output (Go's `fakeReader`).
    struct FakeReader {
        out: String,
    }

    impl Actuator for FakeReader {
        fn click(&self, _ctx: &Ctx, _x: i32, _y: i32) -> anyhow::Result<()> {
            Ok(())
        }
        fn double_click(&self, _ctx: &Ctx, _x: i32, _y: i32) -> anyhow::Result<()> {
            Ok(())
        }
        fn right_click(&self, _ctx: &Ctx, _x: i32, _y: i32) -> anyhow::Result<()> {
            Ok(())
        }
        fn move_to(&self, _ctx: &Ctx, _x: i32, _y: i32) -> anyhow::Result<()> {
            Ok(())
        }
        fn type_text(&self, _ctx: &Ctx, _text: &str) -> anyhow::Result<()> {
            Ok(())
        }
        fn tap_key(&self, _ctx: &Ctx, _key: &str, _mods: Option<&[String]>) -> anyhow::Result<()> {
            Ok(())
        }
        fn scroll(&self, _ctx: &Ctx, _x: i32, _y: i32, _amount: i32) -> anyhow::Result<()> {
            Ok(())
        }
        fn drag_to(&self, _ctx: &Ctx, _x: i32, _y: i32, _to_x: i32, _to_y: i32) -> anyhow::Result<()> {
            Ok(())
        }
        fn run(&self, _ctx: &Ctx, _command: &str) -> anyhow::Result<()> {
            Ok(())
        }
        fn run_sync(&self, _ctx: &Ctx, _command: &str) -> anyhow::Result<()> {
            Ok(())
        }
        fn can_read(&self) -> bool {
            true
        }
        fn read(&self, _ctx: &Ctx, _command: &str) -> anyhow::Result<String> {
            Ok(self.out.clone())
        }
    }

    /// With the desktop covered by windows the color change is confirmed from
    /// the desktop's own settings (xfconf / gsettings) and remembered for
    /// questions (Go: `TestCoveredBackgroundConfirmedFromSetting`).
    #[test]
    fn r3i_covered_background_confirmed_from_setting() {
        let s = new_test_space();
        let img = new_synth_screen(1920, 1080).with_panel().img;
        let obs = s.new_observation(Some(Arc::new(img.clone())), "", Point::new(960, 540), true, Duration::ZERO);
        assert_eq!(screen_covered_share(&obs), 0.0, "empty desktop covered share");
        let full = r#"{"windows":[{"id":7,"title":"Terminal","class":"Xfce4-terminal","instance":"xfce4-terminal","type":"normal","x":0,"y":27,"width":1920,"height":1053,"active":true,"stackRank":3}]}"#;
        let obs2 = s.new_observation(Some(Arc::new(img)), full, Point::new(960, 975), true, Duration::ZERO);
        assert!(
            screen_covered_share(&obs2) >= 0.8,
            "maximized window covered share = {:.2}, want >= 0.8",
            screen_covered_share(&obs2)
        );
        let rd = FakeReader {
            out: "/backdrop/screen0/monitorscreen/workspace0/color1 #f08020\n/backdrop/screen0/monitorscreen/workspace0/last-image /tmp/concept-space/colorf08020.png\n".to_string(),
        };
        let mut r = Runner::new(RunnerDeps { space: Some(s.clone()), ..Default::default() });
        r.raw = Some(Arc::new(rd));
        let ctx = Ctx::background();
        assert!(r.background_setting_shows(&ctx, "#f08020"), "background_setting_shows(#f08020) = false, want true");
        assert!(!r.background_setting_shows(&ctx, "#ffc0cb"), "background_setting_shows(#ffc0cb) = true, want false");
        r.remember_background_color("#f08020");
        let fact = s.memory().get_fact("background.color").expect("background.color fact");
        assert_eq!(fact.value.as_str(), Some("#f08020"), "background.color fact");
    }

    /// The Xfce background command writes the flat color image to every
    /// backdrop (so an image wallpaper is replaced) with image-style 5 and the
    /// colour as the fallback — a color1 alone does not repaint over an image
    /// (Go: `TestBackgroundCommandReplacesImageOnEveryBackdrop`).
    #[test]
    fn r3i_background_command_replaces_image_on_every_backdrop() {
        let g = seed_graph();
        let mut found = false;
        for e in g.out("background", REL_DONE_BY) {
            let cmd = e.meta_string("cmd");
            let all = ["xfce4-desktop", "last-image", "image-style -s 5", "color1", "workspace[0-9]"]
                .iter()
                .all(|sub| cmd.contains(sub));
            if all {
                found = true;
            }
        }
        assert!(
            found,
            "no Xfce background command sets last-image + image-style 5 + color1 on every backdrop"
        );
    }
}

/// Phase-A port (g-rust-2 — CLAIM: r3i_fixes_test.go on this test block).
#[cfg(test)]
mod r3i_background_tests {
    use super::*;
    use crate::test_support::{new_synth_screen, TempDir};

    /// A fake reader: an actuator whose `read` returns a fixed shell output.
    struct FakeReader {
        out: String,
    }

    impl Actuator for FakeReader {
        fn click(&self, _ctx: &Ctx, _x: i32, _y: i32) -> anyhow::Result<()> {
            Ok(())
        }
        fn double_click(&self, _ctx: &Ctx, _x: i32, _y: i32) -> anyhow::Result<()> {
            Ok(())
        }
        fn right_click(&self, _ctx: &Ctx, _x: i32, _y: i32) -> anyhow::Result<()> {
            Ok(())
        }
        fn move_to(&self, _ctx: &Ctx, _x: i32, _y: i32) -> anyhow::Result<()> {
            Ok(())
        }
        fn type_text(&self, _ctx: &Ctx, _text: &str) -> anyhow::Result<()> {
            Ok(())
        }
        fn tap_key(&self, _ctx: &Ctx, _key: &str, _mods: Option<&[String]>) -> anyhow::Result<()> {
            Ok(())
        }
        fn scroll(&self, _ctx: &Ctx, _x: i32, _y: i32, _amount: i32) -> anyhow::Result<()> {
            Ok(())
        }
        fn drag_to(&self, _ctx: &Ctx, _x: i32, _y: i32, _to_x: i32, _to_y: i32) -> anyhow::Result<()> {
            Ok(())
        }
        fn run(&self, _ctx: &Ctx, _command: &str) -> anyhow::Result<()> {
            Ok(())
        }
        fn run_sync(&self, _ctx: &Ctx, _command: &str) -> anyhow::Result<()> {
            Ok(())
        }
        fn can_read(&self) -> bool {
            true
        }
        fn read(&self, _ctx: &Ctx, _command: &str) -> anyhow::Result<String> {
            Ok(self.out.clone())
        }
    }

    /// With the desktop covered by windows the colour change is confirmed from
    /// the desktop's own settings (xfconf / gsettings) and remembered for
    /// questions.
    ///
    /// Go: `TestCoveredBackgroundConfirmedFromSetting` (r3i_fixes_test.go).
    #[test]
    fn test_covered_background_confirmed_from_setting() {
        let s = Space::new_space_with(None, "", Config::default(), false).expect("seeded space");
        let img = new_synth_screen(1920, 1080).with_panel().img;
        let obs = Observation::new_shared(0, Some(Arc::new(img.clone())), None);
        obs.set_cursor(960, 540, true);
        assert_eq!(screen_covered_share(&obs), 0.0, "empty desktop covered share");
        let full = r#"{"windows":[{"id":7,"title":"Terminal","class":"Xfce4-terminal","instance":"xfce4-terminal","type":"normal","x":0,"y":27,"width":1920,"height":1053,"active":true,"stackRank":3}]}"#;
        let obs2 = Observation::new_shared(0, Some(Arc::new(img)), None);
        obs2.set_windows(full);
        obs2.set_cursor(960, 975, true);
        assert!(screen_covered_share(&obs2) >= 0.8, "maximized window covered share = {}", screen_covered_share(&obs2));
        let rd = Arc::new(FakeReader {
            out: "/backdrop/screen0/monitorscreen/workspace0/color1 #f08020\n/backdrop/screen0/monitorscreen/workspace0/last-image /tmp/concept-space/colorf08020.png\n".into(),
        });
        let mut r = Runner::new(RunnerDeps { space: Some(s.clone()), actuator: Some(rd), no_sentinel: true, ..Default::default() });
        assert!(r.background_setting_shows(&Ctx::background(), "#f08020"), "backgroundSettingShows(#f08020) = false, want true");
        assert!(!r.background_setting_shows(&Ctx::background(), "#ffc0cb"), "backgroundSettingShows(#ffc0cb) = true, want false");
        r.remember_background_color("#f08020");
        let f = s.memory().get_fact("background.color");
        assert!(
            f.as_ref().is_some_and(|f| f.value == serde_json::json!("#f08020")),
            "background.color fact = {:?}, want #f08020",
            f.map(|f| f.value)
        );
        let _ = TempDir::new("unused-r3i").str();
    }
}
