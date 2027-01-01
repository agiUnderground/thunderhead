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
    Regex::new(
        r#"xfconf-query\s+-c\s+(\S+)\s+-p\s+(\S+)\s+(?:--create\s+)?-s\s+('[^']*'|"[^"]*"|\S+)"#,
    )
    .expect("valid xfconf regex")
});

/// The gsettings setter in a host command: schema, key, value.
static GSETTINGS_SET_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"gsettings\s+set\s+(\S+)\s+(\S+)\s+('[^']*'|"[^"]*"|\S+)"#)
        .expect("valid gsettings regex")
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
        let v = v
            .trim()
            .trim_matches(|c| c == '\'' || c == '"')
            .to_lowercase();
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
        if !is_background_thing(self.s.graph(), &res.concept_id)
            && !is_background_thing(self.s.graph(), &res.act_on)
        {
            return Err(String::new());
        }
        if self.plan.primitive != "act.run" {
            return Err("the way is not a command".to_string());
        }
        if desktop_visible_in(obs) {
            return Err("the desktop shows on screen: its pixels decide".to_string());
        }
        if !self
            .plan
            .params
            .get("host")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            return Err("the command is not a host command".to_string());
        }
        let tpl = self
            .plan
            .params
            .get("cmd")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if tpl.is_empty() {
            return Err("no command to read back".to_string());
        }
        let tpl = tpl.to_string();
        let Ok(cmd) = self.fill_command(res, &tpl) else {
            return Err(String::new());
        };
        let Some(read) = setting_readback_command(&cmd, &e.want_color) else {
            return Err(format!(
                "no setting readback known for: {}",
                clip_text(&cmd, 80)
            ));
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
        if out
            .to_lowercase()
            .contains(&e.want_color.trim_start_matches('#').to_lowercase())
        {
            return Ok(format!(
                "the desktop is covered by windows; the setting reads back {} ({read})",
                out.trim()
            ));
        }
        Err(format!(
            "the setting reads {:?}, not {}",
            out.trim(),
            e.want_color
        ))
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
            &format!(
                "Uncover the desktop: minimize {} window(s) covering it",
                ids.len()
            ),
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
        let deadline = Utc::now()
            + chrono::Duration::from_std(scaled_dur(Duration::from_secs(2))).unwrap_or_default();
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
            &format!(
                "the {} window(s) minimized to change the background are shown again",
                ids.len()
            ),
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
            Some(
                "MON=HDMI-1; xfconf-query -c xfce4-desktop -p /backdrop/screen0/monitor$MON/workspace0/color1"
            )
        );
        // A flat image of the color names it in its path.
        let cmd = "xfconf-query -c xfce4-desktop -p /backdrop/screen0/monitor0/workspace0/last-image -s /usr/share/backgrounds/colorff8000.png";
        assert_eq!(
            setting_readback_command(cmd, "#ff8000").as_deref(),
            Some(
                "xfconf-query -c xfce4-desktop -p /backdrop/screen0/monitor0/workspace0/last-image"
            )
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
        let obs2 = Observation::new_shared(
            2,
            Some(Arc::new(Frame::filled(1920, 1080, [0, 0, 0, 255]))),
            None,
        );
        obs2.set_windows(r#"{"windows":[{"id":1,"title":"Term","class":"Xfce4-terminal","type":"normal","x":0,"y":0,"width":1920,"height":1080}]}"#);
        assert_eq!(screen_covered_share(&obs2), 1.0);
        let _ = obs;
        // Half the screen covered by a window on the left.
        let obs3 = Observation::new_shared(
            3,
            Some(Arc::new(Frame::filled(1000, 1000, [0, 0, 0, 255]))),
            None,
        );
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

/// Phase-A port (g-rust-2 — CLAIM: r5i_fixes_test.go on this test block; crashdialog.rs is frozen).
#[cfg(test)]
mod r5i_tests {
    use super::*;
    use crate::test_support::{FakeActuator, FakeReporter, new_synth_screen, still_capture};
    use std::sync::atomic::{AtomicBool, Ordering};

    /// A browser window showing its tab-crash page is the browser itself, not a
    /// crash-reporter dialog; a real crash reporter dialog stays one.
    ///
    /// Go: `TestR5iTabCrashPageWindowIsNotACrashReporter` (r5i_fixes_test.go).
    #[test]
    fn test_r5i_tab_crash_page_window_is_not_a_crash_reporter() {
        let win =
            |title: &str, class: &str, instance: &str, type_: &str, w: i32, h: i32| X11Window {
                title: title.into(),
                class: class.into(),
                instance: instance.into(),
                type_: type_.into(),
                width: w,
                height: h,
                ..Default::default()
            };
        for w in [
            win(
                "Tab crash reporter — Mozilla Firefox",
                "firefox",
                "Navigator",
                "normal",
                1280,
                947,
            ),
            win(
                "Aw, Snap! - Google Chrome",
                "Google-chrome",
                "google-chrome",
                "normal",
                1280,
                947,
            ),
        ] {
            assert!(
                !crash_reporter_title(&w),
                "{:?} (class {}) must not be a crash-reporter dialog: it is the browser window",
                w.title,
                w.class
            );
        }
        for w in [
            win(
                "Mozilla Crash Reporter",
                "firefox",
                "Navigator",
                "dialog",
                500,
                300,
            ),
            win(
                "GIMP Crash Debug",
                "Gimp-debug-tool-3.2",
                "gimp-debug-tool-3.2",
                "dialog",
                782,
                458,
            ),
        ] {
            assert!(
                crash_reporter_title(&w),
                "{:?} (class {}) must still be a crash-reporter dialog",
                w.title,
                w.class
            );
        }
        // The tab-crash browser window is a Firefox window (the program's window).
        let s = Space::new_space_with(None, "", Config::default(), false).expect("seeded space");
        let r = Runner::new(RunnerDeps {
            space: Some(s),
            no_sentinel: true,
            ..Default::default()
        });
        let firefox = X11Window {
            id: 9,
            title: "Tab crash reporter — Mozilla Firefox".into(),
            class: "firefox".into(),
            instance: "Navigator".into(),
            type_: "normal".into(),
            width: 1280,
            height: 947,
            ..Default::default()
        };
        assert!(
            r.window_names_program(&firefox, "app.firefox"),
            "the Firefox window showing its tab-crash page must still be a Firefox window"
        );
    }

    /// "open firefox" from workspace 2 while Firefox is minimized on workspace 1:
    /// the window is brought back through the window manager and reported shown
    /// again — never a second Firefox started.
    ///
    /// Go: `TestR5iOpenFirefoxFromWorkspace2RestoresMinimizedOnWorkspace1` (r5i_fixes_test.go).
    #[test]
    fn test_r5i_open_firefox_from_workspace2_restores_minimized_on_workspace1() {
        let s = Space::new_space_with(None, "", Config::default(), false).expect("seeded space");
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let restored = Arc::new(AtomicBool::new(false));
        let act2 = act.clone();
        let restored2 = restored.clone();
        let windows: Arc<dyn Fn(&Ctx) -> anyhow::Result<String> + Send + Sync> = Arc::new(
            move |_ctx: &Ctx| {
                for c in act2.commands() {
                    if c.contains("wmctrl -i -a 0x9")
                        || c.contains("windowactivate 9")
                        || c.contains("windowmap 9")
                    {
                        restored2.store(true, Ordering::SeqCst);
                    }
                }
                if restored2.load(Ordering::SeqCst) {
                    return Ok(r#"{"windows":[{"id":9,"title":"Mozilla Firefox","class":"firefox","instance":"Navigator","type":"normal","desktop":0,"x":0,"y":27,"width":1920,"height":1053,"active":true}],"desktop":0,"desktops":4}"#.to_string());
                }
                Ok(r#"{"windows":[{"id":9,"title":"Mozilla Firefox","class":"firefox","instance":"Navigator","type":"normal","desktop":0,"visible":false,"state":["_NET_WM_STATE_HIDDEN"],"x":0,"y":27,"width":1920,"height":1053}],"desktop":1,"desktops":4}"#.to_string())
            },
        );
        let img = Arc::new(new_synth_screen(1920, 1080).with_panel().img);
        let mut r = Runner::new(RunnerDeps {
            space: Some(s),
            task_id: "open-ff-ws2".into(),
            request: "open firefox".into(),
            reporter: Some(rep.clone() as Arc<dyn Reporter>),
            actuator: Some(act.clone() as Arc<dyn Actuator>),
            capture: Some(still_capture(img)),
            windows: Some(windows),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(4),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(20),
            no_sentinel: true,
            ..Default::default()
        });
        r.run(&Ctx::background())
            .expect("open firefox from workspace 2");
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {:?} ({:?}), want completed",
            rep.status(),
            rep.detail()
        );
        assert!(
            restored.load(Ordering::SeqCst),
            "commands = {:?}, want the minimized window brought back through the window manager",
            act.commands()
        );
        for c in act.commands() {
            let tm = c.trim().to_string();
            let start = tm == "firefox"
                || tm.starts_with("firefox ")
                || c.contains("&& firefox")
                || c.contains("; firefox")
                || c.contains("nohup firefox");
            assert!(
                !start,
                "commands = {:?}: a second Firefox was started instead of showing the minimized window",
                act.commands()
            );
        }
        assert!(
            rep.detail().contains("shown again"),
            "detail = {:?}, want the window reported shown again",
            rep.detail()
        );
    }
}

/// Go: `r4d_fixes_test.go` — a background colour change with a window covering
/// the desktop: the covering window is minimized first, the background command
/// runs, and the window is shown again when done.
#[cfg(test)]
mod r4d_background_tests {
    use super::*;
    use crate::test_support::{
        DesktopEnvGuard, FakeActuator, FakeReporter, fill, new_synth_screen, new_test_space,
    };
    use std::time::Duration;

    /// Go: `TestR4dBackgroundCoveredMinimizesWindowsAndVerifies`.
    #[test]
    fn r4d_background_covered_minimizes_windows_and_verifies() {
        let _env = DesktopEnvGuard::empty();
        let s = new_test_space();
        let old_bg = [0x20, 0x30, 0x40, 255];
        let new_bg = [0xe0, 0x20, 0x20, 255];
        let covered = |bg: [u8; 4]| -> Frame {
            let mut img = new_synth_screen(1920, 1080).with_panel().img;
            fill(&mut img, Rect::new(0, 27, 1920, 1080), bg);
            fill(
                &mut img,
                Rect::new(0, 27, 1920, 1040),
                [0x30, 0x30, 0x30, 255],
            );
            img
        };
        let uncovered = |bg: [u8; 4]| -> Frame {
            let mut img = new_synth_screen(1920, 1080).with_panel().img;
            fill(&mut img, Rect::new(0, 27, 1920, 1080), bg);
            img
        };
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let act_cap = act.clone();
        let capture = Arc::new(move |_ctx: &Ctx| -> anyhow::Result<Arc<Frame>> {
            let cmds = act_cap.commands();
            let ran = |sub: &str| cmds.iter().any(|c| c.contains(sub));
            let changed = ran("xconf-query") || ran("xfconf-query") || ran("xsetroot");
            if !changed {
                return Ok(Arc::new(covered(old_bg)));
            }
            if ran("windowminimize 7") {
                return Ok(Arc::new(uncovered(new_bg)));
            }
            Ok(Arc::new(covered(new_bg)))
        });
        let act_win = act.clone();
        let windows = Arc::new(move |_ctx: &Ctx| -> anyhow::Result<String> {
            if act_win
                .commands()
                .iter()
                .any(|c| c.contains("windowminimize 7"))
            {
                return Ok(r#"{"windows":[{"id":7,"title":"Terminal","class":"Xfce4-terminal","instance":"xfce4-terminal","type":"normal","x":0,"y":27,"width":1920,"height":1053,"minimized":true}]}"#.to_string());
            }
            Ok(r#"{"windows":[{"id":7,"title":"Terminal","class":"Xfce4-terminal","instance":"xfce4-terminal","type":"normal","x":0,"y":27,"width":1920,"height":1053,"active":true}]}"#.to_string())
        });
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "bg-covered".into(),
            request: "change background to red".into(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(capture),
            windows: Some(windows),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(4),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(18),
            ..Default::default()
        });
        if let Err(e) = r.run(&Ctx::background()) {
            panic!("change background to red (covered): {e}");
        }
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {:?} ({:?}), want completed",
            rep.status(),
            rep.detail()
        );
        let commands = act.commands();
        let ran = |sub: &str| commands.iter().any(|c| c.contains(sub));
        assert!(
            ran("windowminimize 7"),
            "commands = {commands:?}, want the covering window minimized first"
        );
        // The minimize ran before the background command.
        let min_at = commands.iter().position(|c| c.contains("windowminimize 7"));
        let bg_at = commands
            .iter()
            .position(|c| c.contains("xfconf-query") || c.contains("xsetroot"));
        match (min_at, bg_at) {
            (Some(m), Some(b)) if m < b => {}
            _ => panic!(
                "commands = {commands:?}, want the minimize ({min_at:?}) before the background command ({bg_at:?})"
            ),
        }
        assert!(
            ran("wmctrl -i -a 0x7"),
            "commands = {commands:?}, want the minimized window shown again when done"
        );
        let met = r
            .episode()
            .expectations
            .iter()
            .any(|e| e.relation == "color-changed" && e.status == "met");
        assert!(
            met,
            "expectations = {:?}, want color-changed met on the pixels",
            r.episode().expectations
        );
    }
}

/// Phase-A ports (g-rust-2 — CLAIM: lockscreen_test.go + revisions_test.go test blocks live here).
#[cfg(test)]
mod lockscreen_and_revisions_tests {
    use super::*;
    use crate::test_support::{fill, new_synth_screen, probe};
    use std::sync::Mutex;

    /// On KDE Plasma the locker window (kscreenlocker_greet) names the locked
    /// screen: the X11 env prober proves it, and a stale panel patch of wallpaper
    /// does not hide it; an unlocked desktop is not a lock screen.
    ///
    /// Go: `TestLockedScreenRecognizedOnKDE` (lockscreen_test.go).
    #[test]
    fn test_locked_screen_recognized_on_kde() {
        let s = Space::new_space_with(None, "", Config::default(), false).expect("seeded space");
        let mut img = new_synth_screen(1920, 1080).img;
        fill(&mut img, Rect::new(0, 0, 1920, 1080), [0x2c, 0x4a, 0x3a, 255]);
        let obs = Observation::new_shared(0, Some(Arc::new(img)), None);
        obs.set_windows(r#"{"windows":[{"id":9,"title":"kscreenlocker_greet","class":"kscreenlocker_greet","instance":"kscreenlocker_greet","type":"normal","x":0,"y":0,"width":1920,"height":1080,"active":true,"state":[]}]}"#);
        obs.set_cursor(960, 540, true);
        obs.set_read_text(true);
        let ctx = Ctx::background();
        // A desktop-environment lookup runs first on the frame (shared prober).
        let _ = s.new_evaluator(&obs).evaluate(&ctx, "kde", 4);
        let found = s
            .new_evaluator(&obs)
            .evaluate(&ctx, "de.lock-screen", 4)
            .into_iter()
            .any(|inst| inst.identified);
        assert!(found, "de.lock-screen not identified on a KDE lock screen: {} evidence", obs.evidence("de.lock-screen").len());
        // The pixel prober alone sees the locker window too, with or without
        // stale panel-shaped wallpaper patches.
        obs.add(Evidence::new(C_PANEL, "pixel.panel", 0.7, Rect::new(1280, 1008, 1500, 1080)));
        let evs = probe(
            &LockScreenProber,
            &obs,
            Scope { space: Some(s.clone()), concept_id: "de.lock-screen".into(), ..Default::default() },
        );
        assert!(
            !evs.is_empty() && evs[0].conf >= 0.9,
            "pixel.lock-screen on a locked KDE screen = {} evidence, want high-confidence evidence",
            evs.len()
        );
        // An unlocked desktop with a real full-width panel is not a lock screen.
        let unlocked = new_synth_screen(1920, 1080).with_panel().img;
        let obs2 = Observation::new_shared(0, Some(Arc::new(unlocked)), None);
        obs2.set_windows(r#"{"windows":[{"id":3,"title":"Desktop","class":"plasmashell","instance":"plasmashell","type":"desktop","x":0,"y":0,"width":1920,"height":1080,"active":false,"state":[]}]}"#);
        obs2.set_cursor(960, 540, true);
        let evs = probe(
            &LockScreenProber,
            &obs2,
            Scope { space: Some(s.clone()), concept_id: "de.lock-screen".into(), ..Default::default() },
        );
        assert!(evs.is_empty(), "an unlocked desktop was taken for a lock screen: {} evidence", evs.len());
    }

    /// A concept added at runtime (LLM style, with RevisionMeta), its edge, a
    /// learned attribute and a fact revision survive a reopen of the store.
    ///
    /// Go: `TestAddConceptLLMStyleAndRestore` (revisions_test.go).
    #[test]
    fn test_add_concept_llm_style_and_restore() {
        let dir = std::env::temp_dir().join(format!("th-rev-llm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("space.db");
        let ps = path.to_string_lossy().into_owned();
        let s = crate::open(&ps, "1920x1080").expect("open space");
        let clk = Arc::new(Mutex::new(
            chrono::DateTime::parse_from_rfc3339("2026-08-01T10:00:00Z").expect("time").with_timezone(&chrono::Utc),
        ));
        let clk2 = clk.clone();
        s.revisions().set_clock(move || *clk2.lock().expect("clock"));
        let meta = RevisionMeta {
            cause: "llm".into(),
            source: "llm".into(),
            confidence: 0.6,
            reason: "suggested".into(),
            ..Default::default()
        };
        let (c, rev) = s.add_concept(
            Concept {
                id: "app.demo".into(),
                name: "Demo".into(),
                description: "a demo program".into(),
                kind: KIND_SOFTWARE.into(),
                aliases: vec!["demo".into()],
                taskable: true,
                ..Default::default()
            },
            &meta,
        );
        assert!(
            c.is_some() && rev.as_ref().is_some_and(|r| r.kind == REV_CREATED),
            "AddConcept = {}, {}",
            c.is_some(),
            rev.map(|r| r.kind).unwrap_or_default()
        );
        let add = s.add_edge(
            "app.demo",
            "program",
            REL_IS_A,
            0.6,
            std::collections::HashMap::new(),
            &RevisionMeta { cause: "llm".into(), source: "llm".into(), ..Default::default() },
        );
        assert!(add.is_ok() && add.as_ref().is_ok_and(|(_, r)| r.is_some()), "AddEdge on new concept: {add:?}");
        // Change an attribute of a seeded concept too.
        s.set_concept_attribute(
            "app.firefox",
            "latestVersion",
            Some(serde_json::json!("1.5")),
            &RevisionMeta { cause: "learned".into(), source: "website".into(), ..Default::default() },
        )
        .expect("set attribute");
        s.memory().set_fact_meta(
            "ui.theme",
            "theme",
            serde_json::json!("dark"),
            0.9,
            "observation",
            Duration::ZERO,
            RevisionMeta { cause: "observed".into(), source: "screen".into(), ..Default::default() },
        );
        s.flush().expect("flush");
        s.close().expect("close");

        // Reopen: runtime concepts, their edges and learned attributes are back.
        let s2 = crate::open(&ps, "1920x1080").expect("reopen");
        let c2 = s2.graph().get("app.demo");
        assert!(c2.as_ref().is_some_and(|c| c.name == "Demo" && c.taskable), "runtime concept not restored");
        assert!(s2.graph().is_a("app.demo", "program"), "runtime edge not restored");
        let f = s2.graph().get("app.firefox").expect("app.firefox");
        assert_eq!(
            f.attributes.get("latestVersion"),
            Some(&serde_json::json!("1.5")),
            "learned attribute not restored on reopen: {:?}",
            f.attributes
        );
        let v = s2.fact_value_at("ui.theme", zero_time());
        assert!(v.as_ref().is_some_and(|v| v == &serde_json::json!("dark")), "fact revision not restored: {v:?}");
        assert_eq!(s2.concept_history("app.firefox").len(), 2, "concept history not restored");
        assert!(s2.concept_history("app.demo").len() >= 2, "runtime concept history not restored");
        let _ = s2.close();
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod r3i_covered_background_tests {
    use super::*;
    use crate::test_support::{new_synth_screen, new_test_space};

    /// An actuator whose command read answers a fixed output (Go: `fakeReader`
    /// in r3i_fixes_test.go).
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
        fn drag_to(
            &self,
            _ctx: &Ctx,
            _x: i32,
            _y: i32,
            _to_x: i32,
            _to_y: i32,
        ) -> anyhow::Result<()> {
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

    /// Go: `TestCoveredBackgroundConfirmedFromSetting` (r3i_fixes_test.go) —
    /// the covered share of the screen, and the background colour confirmed
    /// from the desktop's own settings when the desktop is covered by windows.
    #[test]
    fn test_covered_background_confirmed_from_setting() {
        let s = new_test_space();
        let img = new_synth_screen(1920, 1080).with_panel().img;
        let obs = s.new_observation(
            Some(Arc::new(img.clone())),
            "",
            Point::new(960, 540),
            true,
            Duration::ZERO,
        );
        assert_eq!(
            screen_covered_share(&obs),
            0.0,
            "empty desktop covered share = {:.2}, want 0",
            screen_covered_share(&obs)
        );
        let full = r#"{"windows":[{"id":7,"title":"Terminal","class":"Xfce4-terminal","instance":"xfce4-terminal","type":"normal","x":0,"y":27,"width":1920,"height":1053,"active":true,"stackRank":3}]}"#;
        let obs2 = s.new_observation(
            Some(Arc::new(img)),
            full,
            Point::new(960, 975),
            true,
            Duration::ZERO,
        );
        assert!(
            screen_covered_share(&obs2) >= 0.8,
            "maximized window covered share = {:.2}, want >= 0.8",
            screen_covered_share(&obs2)
        );
        let rd: Arc<dyn Actuator> = Arc::new(FakeReader {
            out: "/backdrop/screen0/monitorscreen/workspace0/color1 #f08020\n\
                  /backdrop/screen0/monitorscreen/workspace0/last-image /tmp/concept-space/colorf08020.png\n"
                .to_string(),
        });
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            ..Default::default()
        });
        r.raw = Some(rd);
        let ctx = Ctx::background();
        assert!(
            r.background_setting_shows(&ctx, "#f08020"),
            "backgroundSettingShows(#f08020) = false, want true"
        );
        assert!(
            !r.background_setting_shows(&ctx, "#ffc0cb"),
            "backgroundSettingShows(#ffc0cb) = true, want false"
        );
        r.remember_background_color("#f08020");
        let f = s.memory().get_fact("background.color").expect("background.color fact");
        assert_eq!(f.value, serde_json::json!("#f08020"), "background.color fact");
    }
}
