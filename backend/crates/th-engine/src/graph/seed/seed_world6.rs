//! Port of `backend/internal/execution-engine/concept-space/v1/seed_world6.go`.

use crate::*;
use serde_json::{Value, json};

/// seedTheWorld6 enriches the concept space with structured state-transition
/// concepts, common desktop shortcuts/means, popular Linux programs with real
/// command mappings, and everyday physical/resource reasoning concepts for
/// backward-chaining goal search.
pub fn seed_the_world6(g: &Graph) {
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
            taskable: kind == KIND_SOFTWARE || kind == KIND_DESKTOP,
            ..Default::default()
        });
        if !parent.is_empty() && has(g, parent) {
            add_edge(g, id, parent, REL_IS_A, 0.95, None);
        }
    };
    let e = |from: &str, to: &str, relation: &str, p: f64, meta: Option<Value>| {
        add_edge(g, from, to, relation, p, meta);
    };

    // 1. Goal/result states and causal action -> state links for reverse search.
    let states = [
        ("state.selected", "selected", "an item is currently highlighted/chosen", "act.select"),
        ("state.updated", "updated", "packages or data are up to date", "act.update"),
        ("state.upgraded", "upgraded", "installed software is at the latest version", "act.upgrade"),
        ("state.found", "found", "a target file or item has been located", "act.find"),
        ("state.created", "created", "a new file or folder now exists", "act.create"),
        ("state.renamed", "renamed", "an item has a new name", "act.rename"),
        ("state.copied", "copied", "content is placed on the clipboard", "act.copy"),
        ("state.pasted", "pasted", "clipboard content was inserted", "act.paste"),
        ("state.saved", "saved", "changes are written to disk", "act.save"),
        ("state.locked", "locked", "the desktop session is locked", "act.lock"),
        ("state.unlocked", "unlocked", "the desktop session is unlocked", "act.unlock"),
        ("state.muted", "muted", "audio output is silenced", "act.mute"),
        ("state.refreshed", "refreshed", "view or list was reloaded", "act.refresh"),
    ];
    for &(id, name, desc, by_action) in &states {
        add(id, name, desc, KIND_ABSTRACT, "state", &[name.to_string()]);
        if has(g, by_action) {
            e(by_action, id, REL_CAUSES, 0.9, None);
        }
    }
    // Focus causality: keyboard input (keys, typing) requires the target window
    // or control to have input focus; clicking a window/control gives it focus.
    e(
        "act.key",
        "state.focused",
        REL_REQUIRES,
        0.92,
        Some(json!({"note": "keys go to whichever window currently has input focus"})),
    );
    e(
        "act.type",
        "state.focused",
        REL_REQUIRES,
        0.95,
        Some(json!({"note": "typed text requires keyboard focus on the target"})),
    );
    e(
        "act.click",
        "state.focused",
        REL_CAUSES,
        0.95,
        Some(json!({"note": "clicking a window or input field gives it keyboard focus"})),
    );

    // 2. Common desktop shortcut actions wired to primitives.
    let shortcuts: [(&str, &str, &str, &str, &str, &[&str]); 5] = [
        ("act.rename", "rename", "change the name of a selected item", "f2", "", &["rename", "change name"]),
        ("act.refresh", "refresh", "reload the current view", "f5", "", &["refresh", "reload"]),
        ("act.switch-window", "switch window", "switch focus to another open window", "alt+tab", "", &["switch window", "next window", "alt tab"]),
        ("act.lock", "lock screen", "lock the desktop session", "ctrl+alt+l", "", &["lock screen", "lock desktop", "lock computer"]),
        ("act.screenshot", "take screenshot", "capture an image of the screen", "printscreen", "", &["screenshot", "take screenshot", "capture screen"]),
    ];
    for &(id, name, desc, key, scope, alias) in &shortcuts {
        add(id, name, desc, KIND_ACTION, "change", &strs(alias));
        let mut meta = json!({"key": key});
        if !scope.is_empty() {
            meta["scope"] = json!(scope);
        }
        e(id, "act.key", REL_MEANS, 0.8, Some(meta));
    }
    e(
        "act.lock",
        "act.run",
        REL_MEANS,
        0.75,
        Some(json!({"host": true, "command": true, "verify": "exit", "note": "lock session via loginctl"})),
    );
    e(
        "act.lock",
        "command",
        REL_DONE_BY,
        0.85,
        Some(json!({"cmd": "loginctl lock-session", "action": "act.lock"})),
    );
    e(
        "act.lock",
        "command",
        REL_DONE_BY,
        0.7,
        Some(json!({"cmd": "xdg-screensaver lock", "action": "act.lock"})),
    );

    // 2b. Facts about this computer a question may ask for: each is a value the
    // concept space knows how to read (the command that prints it), so the
    // engine does not need to be told what "kernel version" means or how to
    // get it — the concept's own edge says so.
    let facts: [(&str, &str, &str, &str, &[&str]); 9] = [
        ("os.kernel-version", "kernel version", "the version of the kernel this system is running", "uname -r", &["kernel version", "version of kernel", "version of the kernel", "kernel release"]),
        ("os.name", "operating system", "the operating system this computer runs (its distribution and version)", ". /etc/os-release 2>/dev/null && printf '%s' \"$PRETTY_NAME\" || uname -s", &["operating system", "os name", "distribution", "distro", "which os", "what os", "linux version", "system version"]),
        ("os.hostname", "hostname", "this computer's name on the network", "hostname", &["hostname", "computer name", "machine name"]),
        ("os.uptime", "uptime", "how long the system has been running since its last start", "uptime -p 2>/dev/null || uptime", &["uptime", "how long the system has been running", "running since", "since when is the system running"]),
        ("os.ip", "IP address", "the network address of this computer", "hostname -I 2>/dev/null || ip -4 -o addr show scope global | awk '{print $4}'", &["ip address", "ip", "network address", "my ip", "lan address"]),
        ("os.memory", "memory", "the RAM of this computer and how much of it is in use", "free -g | awk 'NR==2 {printf \"%d GiB in total, %d GiB in use, %d GiB available\", $2, $3, $7}'", &["memory", "ram", "how much memory", "how much ram", "memory usage"]),
        ("os.disk", "disk space", "the storage of this computer and how much of it is free", "df -h / | awk 'NR==2 {printf \"%s in total, %s used, %s free\", $2, $3, $4}'", &["disk space", "disk", "storage", "free space", "how much disk", "disk usage"]),
        ("os.cpu", "processor", "the CPU of this computer and its number of cores", "printf '%s cores; ' \"$(nproc)\"; grep -m1 'model name' /proc/cpuinfo | cut -d: -f2 | sed 's/^ //'", &["cpu", "processor", "cores", "how many cores", "number of cores"]),
        ("os.user", "user", "the user account logged in", "whoami", &["user", "username", "who am i", "which user", "current user"]),
    ];
    for &(id, name, desc, cmd, alias) in &facts {
        add(id, name, desc, KIND_ABSTRACT, "value", &strs(alias));
        e(
            id,
            "command",
            REL_DONE_BY,
            0.9,
            Some(json!({"cmd": cmd, "action": "fact", "note": "the value is read by running this command and taking its output"})),
        );
    }
    if has(g, "os.kernel") {
        e(
            "os.kernel",
            "os.kernel-version",
            REL_HAS_PART,
            0.8,
            Some(json!({"note": "a kernel has a version"})),
        );
    }
    if has(g, "computer") {
        for id in [
            "os.name",
            "os.hostname",
            "os.uptime",
            "os.ip",
            "os.memory",
            "os.disk",
            "os.cpu",
            "os.user",
        ] {
            e("computer", id, REL_HAS_PART, 0.7, None);
        }
    }
    e(
        "os.name",
        "os.kernel-version",
        REL_HAS_PART,
        0.6,
        Some(json!({"optional": true, "note": "an operating system ships a kernel version"})),
    );

    // 3. Popular Linux desktop & CLI programs with real executable commands so
    // backward planning and local pre-flight installation probing work cleanly.
    let programs: [(&str, &str, &str, &str, &str, &[&str]); 32] = [
        ("app.vlc", "VLC", "VLC media player", "vlc", "", &["vlc", "vlc player", "vlc media player"]),
        ("app.mpv", "mpv", "lightweight video player", "mpv", "", &["mpv"]),
        ("app.gimp", "GIMP", "GNU Image Manipulation Program", "gimp", "", &["gimp"]),
        ("app.inkscape", "Inkscape", "vector graphics editor", "inkscape", "", &["inkscape"]),
        ("app.blender", "Blender", "3D creation suite", "blender", "", &["blender"]),
        ("app.obs", "OBS Studio", "screen recording and streaming studio", "obs", "", &["obs", "obs studio"]),
        ("app.libreoffice", "LibreOffice", "office productivity suite", "libreoffice", "", &["libreoffice", "libre office"]),
        ("app.vscode", "VS Code", "Visual Studio Code editor", "code", "", &["vscode", "vs code", "visual studio code"]),
        ("app.thunderbird", "Thunderbird", "email client", "thunderbird", "", &["thunderbird"]),
        ("app.spotify", "Spotify", "music streaming client", "spotify", "", &["spotify"]),
        ("app.discord", "Discord", "chat and voice client", "discord", "", &["discord"]),
        ("app.slack", "Slack", "team messaging client", "slack", "", &["slack"]),
        ("app.telegram", "Telegram", "messaging app", "telegram-desktop", "", &["telegram"]),
        ("app.steam", "Steam", "game store and launcher", "steam", "", &["steam"]),
        ("app.kcalc", "KCalc", "KDE scientific calculator", "kcalc", "kde", &["kcalc"]),
        ("app.gnome-calculator", "GNOME Calculator", "GNOME calculator", "gnome-calculator", "gnome", &["gnome calculator"]),
        ("app.galculator", "Galculator", "lightweight GTK calculator", "galculator", "xfce", &["galculator"]),
        ("app.pavucontrol", "Volume Control", "PulseAudio volume control", "pavucontrol", "", &["pavucontrol", "volume control", "sound mixer"]),
        ("app.gwenview", "Gwenview", "KDE image viewer", "gwenview", "kde", &["gwenview"]),
        ("app.okular", "Okular", "KDE document viewer", "okular", "kde", &["okular"]),
        ("app.spectacle", "Spectacle", "KDE screenshot utility", "spectacle", "kde", &["spectacle"]),
        ("app.xfce4-screenshooter", "Xfce Screenshot", "Xfce screenshot utility", "xfce4-screenshooter", "xfce", &["xfce4 screenshooter"]),
        ("app.evince", "Document Viewer", "GNOME PDF viewer", "evince", "gnome", &["evince"]),
        ("app.eog", "Image Viewer", "GNOME image viewer", "eog", "gnome", &["eog", "eye of gnome"]),
        ("app.ark", "Ark", "KDE archive manager", "ark", "kde", &["ark"]),
        ("app.file-roller", "Archive Manager", "GNOME archive manager", "file-roller", "gnome", &["file roller"]),
        ("app.audacity", "Audacity", "audio editor", "audacity", "", &["audacity"]),
        ("app.wireshark", "Wireshark", "network protocol analyzer", "wireshark", "", &["wireshark"]),
        ("app.keepassxc", "KeePassXC", "offline password manager", "keepassxc", "", &["keepassxc"]),
        ("app.qbittorrent", "qBittorrent", "BitTorrent client", "qbittorrent", "", &["qbittorrent"]),
        ("app.htop", "htop", "interactive process viewer", "htop", "", &["htop"]),
        ("app.btop", "btop", "resource monitor", "btop", "", &["btop"]),
    ];
    for &(id, name, desc, cmd, de, alias) in &programs {
        add(id, name, desc, KIND_SOFTWARE, "program", &strs(alias));
        let mut meta = json!({"cmd": cmd});
        if !de.is_empty() {
            meta["requires"] = json!(de);
        }
        e(id, "command", REL_DONE_BY, 0.85, Some(meta));
        e(id, "desktop.window", REL_HAS_PART, 0.9, None);
        e(id, "act.open", REL_AFFORDS, 0.95, None);
        e(id, "act.close", REL_AFFORDS, 0.9, None);
        e(
            id,
            "desktop.window",
            REL_EXPECT,
            0.85,
            Some(json!({"after": ["act.open"], "minMs": 300, "maxMs": 8000})),
        );
    }

    // Wire generic calculator / screenshot / archive / image-viewer / pdf-viewer
    // categories to their DE-specific implementations.
    let category_cmds: [(&str, &[(&str, &str, f64)]); 5] = [
        (
            "app.calculator",
            &[
                ("kcalc", "kde", 0.85),
                ("galculator", "xfce", 0.8),
                ("gnome-calculator", "gnome", 0.85),
                ("xcalc", "", 0.5),
            ],
        ),
        (
            "app.screenshot-tool",
            &[
                ("spectacle", "kde", 0.85),
                ("xfce4-screenshooter", "xfce", 0.85),
                ("gnome-screenshot", "gnome", 0.85),
            ],
        ),
        (
            "app.archive-manager",
            &[
                ("ark", "kde", 0.85),
                ("file-roller", "gnome", 0.8),
                ("xarchiver", "xfce", 0.8),
            ],
        ),
        (
            "app.pdf-viewer",
            &[
                ("okular", "kde", 0.85),
                ("evince", "gnome", 0.85),
                ("atril", "mate", 0.7),
            ],
        ),
        (
            "app.system-monitor",
            &[
                ("plasma-systemmonitor", "kde", 0.85),
                ("xfce4-taskmanager", "xfce", 0.85),
                ("gnome-system-monitor", "gnome", 0.85),
            ],
        ),
    ];
    for (cid, list) in category_cmds {
        if !has(g, cid) {
            continue;
        }
        for &(cmd, de, p) in list {
            let mut meta = json!({"cmd": cmd});
            if !de.is_empty() {
                meta["requires"] = json!(de);
            }
            e(cid, "command", REL_DONE_BY, p, Some(meta));
        }
    }

    // 4. General world/resource/cost reasoning concepts (abstract, non-taskable
    // so they enrich reasoning without polluting desktop object matching).
    let abstract_domains: [(&str, &[&str]); 3] = [
        (
            "resource",
            &[
                "cpu", "memory", "disk space", "battery", "bandwidth", "money", "time budget", "energy",
                "permission", "credentials", "privileges",
            ],
        ),
        (
            "transport",
            &[
                "walking", "bicycle", "bus", "train", "car", "taxi", "airplane", "subway", "ferry",
                "distance", "route", "destination", "origin",
            ],
        ),
        (
            "sys-ops",
            &[
                "package index", "software repository", "dependency tree", "systemd service",
                "journal log", "cron job", "disk mount", "swap space", "firewall rule", "dns resolver",
            ],
        ),
    ];
    for (domain, names) in abstract_domains {
        let mut parent = "abstract";
        if !has(g, parent) {
            parent = "object";
        }
        for &n in names {
            let id = format!("{domain}.{}", n.to_lowercase().replace(' ', "-"));
            add(
                &id,
                n,
                &format!("{n} ({domain})"),
                KIND_ABSTRACT,
                parent,
                &[n.to_lowercase()],
            );
        }
    }
}
