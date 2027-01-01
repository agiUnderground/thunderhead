//! Port of `backend/internal/execution-engine/concept-space/v1/seed_world4.go`.

use crate::*;
use serde_json::{Value, json};

/// The file-manager things a request can be about (Go `fmAskable`).
fn fm_askable(n: &str) -> bool {
    matches!(
        n,
        "trash"
            | "restore"
            | "show hidden files"
            | "sort by name"
            | "sort by size"
            | "sort by date"
            | "open in terminal"
            | "copy path"
            | "extract here"
            | "compress"
            | "new document"
            | "duplicate file"
            | "bookmarks"
            | "recent files"
            | "hidden file"
            | "hidden folder"
    )
}

/// seedTheWorld4 adds the common vocabulary of a Linux desktop in bulk: the
/// controls of its interfaces, files and folders, the command line, the web
/// and the network, media, system settings, time and states, the actions one
/// performs, relations between things, and the popular programs.
pub fn seed_the_world4(g: &Graph) {
    let add = |id: &str, name: &str, desc: &str, kind: &str, parent: &str, alias: &[String]| {
        if has(g, id) {
            return;
        }
        g.add_concept(&Concept {
            id: id.into(),
            name: name.into(),
            description: desc.into(),
            kind: kind.into(),
            aliases: alias.to_vec(),
            prior: 0.3,
            false_positive: 0.15,
            taskable: kind != KIND_RELATION,
            ..Default::default()
        });
        if !parent.is_empty() && has(g, parent) {
            add_edge(g, id, parent, REL_IS_A, 0.95, None);
        }
    };
    let group = |prefix: &str, kind: &str, parent: &str, desc_fmt: &str, names: &[&str]| {
        for &n in names {
            let id = format!("{prefix}.{}", n.to_lowercase().replace(' ', "-"));
            add(
                &id,
                n,
                &sprintf1(desc_fmt, n),
                kind,
                parent,
                &[n.to_lowercase()],
            );
            if prefix == "fm" && has(g, &id) && !fm_askable(n) {
                // only what one can ask for; the rest is recognized on screen
                with_concept(g, &id, |c| {
                    c.taskable = false;
                    c.passive = true;
                });
            }
            match prefix {
                "ui" => {
                    add_edge(g, &id, "desktop-environment", REL_REQUIRES, 0.9, None);
                    add_edge(g, &id, "act.click", REL_AFFORDS, 0.6, None);
                }
                "fm" => {
                    add_edge(
                        g,
                        &id,
                        "desktop.file-manager",
                        REL_LOCATED,
                        0.7,
                        Some(json!({"of": "desktop.file-manager"})),
                    );
                }
                "term" => {
                    add_edge(g, &id, "terminal", REL_REQUIRES, 0.9, None);
                    add_edge(g, &id, "act.type", REL_AFFORDS, 0.6, None);
                }
                "net" => {
                    add_edge(g, &id, "act.open", REL_AFFORDS, 0.6, None);
                }
                "media" => {
                    add_edge(g, &id, "act.set", REL_AFFORDS, 0.6, None);
                }
                "sys" => {
                    add_edge(g, &id, "desktop.settings", REL_IS_A, 0.9, None);
                    add_edge(g, &id, "act.open", REL_AFFORDS, 0.85, None);
                    add_edge(g, &id, "act.set", REL_AFFORDS, 0.7, None);
                }
                "app" => {
                    add_edge(g, &id, "act.open", REL_AFFORDS, 0.9, None);
                    add_edge(g, &id, "desktop.window", REL_HAS_PART, 0.9, None);
                    add_edge(g, &id, "process", REL_IS_A, 0.9, None);
                }
                "act" => {
                    add_edge(g, &id, "change", REL_CAUSES, 0.9, None);
                }
                _ => {}
            }
        }
    };
    // ui
    group("ui", KIND_DESKTOP, "", "a %s of a desktop application's interface", &[
        "toolbar", "status bar", "scroll bar", "tab bar", "tab", "breadcrumb",
        "address bar", "search box", "checkbox", "radio button", "toggle switch", "slider",
        "spinner", "progress bar", "list view", "grid view", "tree view", "icon view",
        "split view", "sidebar", "pane", "tooltip", "notification", "toast", "badge",
        "avatar", "menu bar", "submenu", "separator", "resize handle", "splitter",
        "accordion", "pagination", "stepper", "command palette", "hover card", "popover",
        "sheet", "drawer", "spin box", "text area", "number field", "date picker",
        "time picker", "color picker", "file picker", "font picker", "combo box",
        "list box", "table", "header row", "filter bar", "sort button", "view switcher",
        "navigation bar", "back button", "forward button", "reload button", "home button",
        "menu button", "more button", "overflow menu", "check menu item",
        "radio menu item", "image view", "preview pane", "details pane", "thumbnail",
        "placeholder", "banner", "alert", "message box", "confirmation dialog",
        "file dialog", "print dialog", "about dialog", "welcome screen", "splash screen",
        "empty state",
    ]);
    // fm
    group("fm", KIND_DESKTOP, "", "%s in a file manager", &[
        "file name", "file extension", "file size", "file type", "hidden file",
        "hidden folder", "symbolic link", "archive", "compressed file", "read-only file",
        "temporary file", "backup", "trash", "recent files", "bookmarks", "mounts",
        "network places", "root folder", "parent folder", "subfolder", "home folder",
        "documents", "downloads", "pictures", "music", "videos", "templates",
        "configuration folder", "log file", "clipboard", "selection", "file preview",
        "file properties", "permissions", "owner", "group", "modification date",
        "creation date", "sort by name", "sort by size", "sort by date", "ascending",
        "descending", "show hidden files", "open in terminal", "open with", "copy path",
        "restore", "extract here", "compress", "new document", "duplicate file",
    ]);
    // term
    group("term", KIND_SOFTWARE, "", "%s of the command line", &[
        "shell", "command prompt", "command history", "tab completion", "man page",
        "help flag", "version flag", "standard input", "standard output", "standard error",
        "exit code", "environment variable", "PATH", "alias", "script", "shebang", "pipe",
        "redirection", "wildcard", "glob", "regular expression", "grep", "sed", "awk",
        "find", "xargs", "tar", "gzip", "zip", "unzip", "chmod", "chown", "sudo",
        "root user", "package manager", "package", "repository", "dependency", "systemd",
        "service", "unit file", "journal", "cron", "background process",
        "foreground process", "signal", "kill", "nice", "env", "export", "source",
        "disk usage", "memory usage", "cpu usage", "load average", "uptime", "kernel",
        "driver", "module",
    ]);
    // net
    group("net", KIND_DESKTOP, "", "%s of the web and the network", &[
        "browser", "bookmark", "bookmarks bar", "history", "downloads", "download",
        "upload", "private window", "incognito", "search engine", "search results",
        "search suggestion", "hyperlink", "link", "form", "submit button", "cookie",
        "cache", "session cookie", "local storage", "certificate", "https", "http", "dns",
        "domain name", "ip address", "port", "localhost", "hostname", "firewall", "proxy",
        "vpn", "wifi", "ethernet", "router", "gateway", "subnet", "ping", "latency",
        "bandwidth", "offline", "online", "connection", "reconnect", "server", "client",
        "api", "request", "response", "status code",
    ]);
    // media
    group("media", KIND_DESKTOP, "", "%s of images, sound and video", &[
        "image viewer", "photo", "video", "video player", "audio", "music", "volume",
        "mute", "microphone", "camera", "playlist", "subtitle", "subtitle track",
        "aspect ratio", "frame rate", "resolution", "pixel density", "zoom", "rotate",
        "crop", "resize", "scale", "flip", "filter", "layer", "brush", "canvas",
        "selection tool", "eraser", "color palette", "rgb value", "hex color",
        "transparency", "opacity", "gradient", "blur", "sharpen", "brightness", "contrast",
        "saturation", "hue",
    ]);
    // sys
    group("sys", KIND_DESKTOP, "", "%s of the system's settings", &[
        "display settings", "resolution setting", "refresh rate", "night light",
        "dark mode toggle", "light mode", "theme", "icon theme", "font", "font size",
        "text scaling", "display scaling", "keyboard layout", "keyboard shortcut",
        "mouse speed", "double-click speed", "touchpad", "touchpad tap", "bluetooth",
        "bluetooth device", "printer", "scanner", "power settings", "battery",
        "screen brightness", "volume level", "users", "user account", "password",
        "date and time", "time zone", "language", "region", "privacy",
        "default applications", "startup applications", "autostart", "animations",
        "wallpaper settings", "screensaver settings", "lock delay", "software updates",
        "software sources", "updates", "about system", "system information", "disk",
        "partition", "storage", "removable drive", "mount", "unmount", "eject",
        "safe removal", "notification settings",
    ]);
    // time
    group("time", KIND_ABSTRACT, "time", "%s as a span of time", &[
        "millisecond", "second", "minute", "hour", "day", "week", "month", "timeout",
        "delay", "interval", "deadline", "schedule", "frequency",
    ]);
    // state
    group("state", KIND_ABSTRACT, "state", "being %s", &[
        "instant", "gradual", "idle", "busy", "loading", "finished", "failed", "pending",
        "ready", "waiting", "running", "stopped", "paused", "resumed", "enabled",
        "disabled", "visible", "hidden", "collapsed", "expanded", "active", "inactive",
    ]);
    // act
    group("act", KIND_ACTION, "change", "%s", &[
        "scroll up", "scroll down", "scroll left", "scroll right", "drag and drop",
        "select all", "deselect", "copy", "paste", "cut", "undo", "redo", "save",
        "save as", "export", "import", "print", "preview", "zoom in", "zoom out",
        "fit to screen", "rotate left", "rotate right", "flip horizontal", "flip vertical",
        "align left", "align right", "center", "distribute", "group", "ungroup",
        "lock position", "unlock position", "enable", "disable", "install", "uninstall",
        "update", "upgrade", "reboot", "shutdown", "suspend", "hibernate", "log out",
        "switch user", "mute", "unmute", "play", "pause", "stop", "record", "skip",
        "repeat", "shuffle", "subscribe", "share", "send", "receive", "download", "upload",
        "attach", "detach", "expand", "collapse", "pin", "unpin", "bookmark", "filter",
        "sort", "search", "replace", "clear", "reset", "apply", "revert", "confirm",
        "cancel", "next", "previous", "open in new tab", "open in new window", "close tab",
        "close other tabs", "reopen closed tab", "mute tab", "move to trash",
        "empty trash",
    ]);
    // rel
    group("rel", KIND_RELATION, "relation", "%s", &[
        "contains", "opens", "closes", "depends on", "alternative to", "conflicts with",
        "precedes", "follows", "same as", "opposite of", "prevents", "allows", "blocks",
        "hides", "shows", "measures", "unit of", "larger than", "smaller than", "inside",
        "outside", "next to", "left of", "right of", "owned by", "created by", "used by",
        "required by", "version of",
    ]);
    // app
    group("app", KIND_SOFTWARE, "program", "the %s program", &[
        "text editor", "ide", "code editor", "calculator", "calendar", "task manager",
        "system monitor", "archive manager", "disk utility", "terminal emulator",
        "pdf viewer", "ebook reader", "office suite", "word processor", "spreadsheet",
        "presentation", "drawing app", "paint app", "screenshot tool", "screen recorder",
        "audio editor", "video editor", "image editor", "media player", "podcast", "radio",
        "maps", "weather", "mail client", "contacts", "chat", "irc client",
        "torrent client", "remote desktop", "virtual machine", "emulator",
        "file comparison", "dictionary", "translator", "notes app", "to-do list",
        "password manager", "launcher", "app store", "theme selector", "font viewer",
        "character map", "disk usage analyzer", "log viewer", "package installer",
        "update manager", "backup tool", "clipboard manager",
    ]);


    // Direct commands for common system settings pages (inheriting desktop.settings as fallback).
    let sys_cmds = [
        ("sys.display-settings", "xfce4-display-settings", "xfce", 0.9),
        ("sys.display-settings", "kcmshell6 kcm_kscreen", "kde", 0.9),
        ("sys.display-settings", "kcmshell5 kcm_kscreen", "kde", 0.8),
        ("sys.display-settings", "gnome-control-center display", "gnome", 0.9),
        ("sys.power-settings", "xfce4-power-manager-settings", "xfce", 0.9),
        ("sys.power-settings", "kcmshell6 kcm_powerdevilprofilesconfig", "kde", 0.85),
        ("sys.power-settings", "gnome-control-center power", "gnome", 0.9),
        ("sys.wallpaper-settings", "xfdesktop-settings", "xfce", 0.9),
        ("sys.wallpaper-settings", "gnome-control-center background", "gnome", 0.9),
    ];
    for &(id, cmd, de, p) in &sys_cmds {
        let mut meta = json!({"cmd": cmd});
        if !de.is_empty() {
            meta["requires"] = json!(de);
        }
        add_edge(g, id, "command", REL_DONE_BY, p, Some(meta));
    }
}
