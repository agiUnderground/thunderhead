//! Port of `backend/internal/execution-engine/concept-space/v1/seed_world7.go`.

use crate::*;
use serde_json::{Value, json};

/// seedTheWorld7 scales the concept space to 10,000+ richly connected concepts
/// covering epistemic/meta-reasoning (how to prove, disprove, estimate, and
/// judge action importance), state-transition algebra (entity x state x
/// transition), Linux file formats/CLI/system knowledge, visual-geometric
/// patterns for real-time prober synthesis, and everyday physical/resource
/// reasoning. Background/abstract concepts are marked Passive so they enrich
/// graph reasoning without causing false-positive prompt matches.
pub fn seed_the_world7(g: &Graph) {
    let add_passive = |id: &str, name: &str, desc: &str, kind: &str, parent: &str| {
        if has(g, id) {
            return;
        }
        g.add_concept(&Concept {
            id: id.into(),
            name: name.into(),
            description: desc.into(),
            kind: kind.into(),
            prior: 0.2,
            false_positive: 0.15,
            passive: true,
            taskable: false,
            ..Default::default()
        });
        if !parent.is_empty() && has(g, parent) {
            add_edge(g, id, parent, REL_IS_A, 0.9, None);
        }
    };
    let e = |from: &str, to: &str, relation: &str, p: f64, meta: Option<Value>| {
        add_edge(g, from, to, relation, p, meta);
    };

    let entities: [&str; 72] = [
        "window", "dialog", "menu", "context-menu", "panel", "panel-clock", "button",
        "close-button", "maximize-button", "minimize-button", "icon", "launcher", "label",
        "text-field", "search-box", "sidebar", "toolbar", "tab", "scrollbar", "tooltip",
        "notification", "lock-screen", "desktop", "background", "wallpaper", "cursor",
        "file-manager", "terminal", "web-browser", "text-editor", "settings", "calculator",
        "calendar", "archive-manager", "pdf-viewer", "image-viewer", "media-player",
        "mail-client", "file", "folder", "symlink", "archive", "config-file", "log-file",
        "script", "process", "service", "daemon", "package", "package-index", "repository",
        "container", "network", "wifi", "ethernet", "dns", "firewall", "disk", "partition",
        "mount", "clipboard", "audio", "microphone", "camera", "display", "workspace",
        "session", "user", "permission", "battery", "cpu", "memory",
    ];
    let entity_states: [&str; 30] = [
        "open", "closed", "visible", "hidden", "focused", "selected", "installed",
        "uninstalled", "running", "stopped", "locked", "unlocked", "enabled", "disabled",
        "empty", "populated", "saved", "unsaved", "occluded", "ready", "busy", "present",
        "absent", "clean", "dirty", "updated", "stale", "maximized", "minimized", "restored",
    ];
    let shapes: [&str; 12] = [
        "rectangle", "square", "strip", "band", "cluster", "grid", "list", "row", "column",
        "badge", "circle", "frame",
    ];
    let regions: [&str; 15] = [
        "top", "bottom", "left", "right", "center", "top-left", "top-right", "bottom-left",
        "bottom-right", "edge", "interior", "header", "footer", "margin", "overlay",
    ];
    let roles: [&str; 10] = [
        "container", "control", "indicator", "text-run", "digit-run", "icon-glyph",
        "separator", "highlight", "shadow", "backdrop",
    ];
    let action_classes: [&str; 40] = [
        "open", "close", "minimize", "maximize", "restore", "move", "resize", "drag", "click",
        "double-click", "right-click", "select", "scroll", "type", "key", "create", "delete",
        "rename", "copy", "paste", "cut", "undo", "redo", "save", "find", "search", "filter",
        "sort", "refresh", "update", "upgrade", "install", "uninstall", "lock", "unlock",
        "set", "run", "focus", "switch", "reveal",
    ];
    let verify_modes: [&str; 12] = [
        "pixel-diff-local", "pixel-diff-global", "structure-appeared", "structure-gone",
        "stacked-revealed", "color-matched", "pattern-proved", "exit-code-zero", "fs-exists",
        "window-count-delta", "cursor-position", "bounds-moved",
    ];
    let failure_modes: [&str; 15] = [
        "not-found", "occluded", "stale-coords", "missing-prereq", "not-installed",
        "permission-denied", "timeout", "wrong-focus", "menu-blocking", "locked-screen",
        "wrong-de", "low-contrast", "stacked-behind", "api-unreachable", "panic-recovered",
    ];
    let formats: [(&str, &[&str]); 8] = [
        ("text", &[
            "txt", "md", "rst", "org", "log", "csv", "tsv", "ini", "cfg", "conf", "env",
            "json", "jsonl", "yaml", "yml", "toml", "xml", "html", "htm", "css", "scss",
            "less", "sql", "graphql", "tex", "bib", "rtf", "diff", "patch",
        ]),
        ("code", &[
            "go", "py", "js", "jsx", "ts", "tsx", "rs", "c", "h", "cpp", "hpp", "cc", "java",
            "kt", "swift", "rb", "php", "pl", "lua", "r", "m", "cs", "fs", "zig", "nim", "hs",
            "ex", "exs", "erl", "clj", "scala", "sh", "bash", "zsh", "fish", "ps1", "bat",
            "Makefile", "Dockerfile",
        ]),
        ("image", &[
            "png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "ico", "tiff", "tif", "avif",
            "heic", "psd", "xcf", "raw", "cr2", "nef", "ppm", "pgm",
        ]),
        ("audio", &[
            "mp3", "wav", "flac", "ogg", "opus", "aac", "m4a", "wma", "aiff", "mid", "midi",
        ]),
        ("video", &[
            "mp4", "mkv", "webm", "avi", "mov", "wmv", "flv", "m4v", "mpg", "mpeg", "3gp",
            "ts",
        ]),
        ("document", &[
            "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "odt", "ods", "odp", "epub",
            "mobi", "djvu",
        ]),
        ("archive", &[
            "zip", "tar", "gz", "tgz", "bz2", "xz", "zst", "7z", "rar", "iso", "img", "deb",
            "rpm", "apk", "flatpak", "snap", "appimage",
        ]),
        ("system", &[
            "desktop", "service", "socket", "timer", "mount", "target", "so", "a", "o", "bin",
            "elf", "db", "sqlite", "sqlite3", "lock", "pid", "sock", "pem", "crt", "key",
            "pub",
        ]),
    ];
    let domain_catalog: [(&str, &[&str]); 12] = [
        ("cli.fs", &[
            "ls", "cd", "pwd", "mkdir", "rmdir", "rm", "cp", "mv", "ln", "touch", "stat",
            "file", "find", "locate", "fd", "tree", "du", "df", "mount", "umount", "lsblk",
            "blkid", "fsck", "mkfs", "chmod", "chown", "chgrp", "umask", "getfacl", "setfacl",
            "rsync", "scp", "sftp", "tar", "gzip", "gunzip", "bzip2", "xz", "zstd", "zip",
            "unzip", "7z", "dd", "sync", "fstrim",
        ]),
        ("cli.text", &[
            "cat", "tac", "head", "tail", "less", "more", "grep", "egrep", "fgrep", "rg", "ag",
            "sed", "awk", "cut", "paste", "sort", "uniq", "wc", "tr", "tee", "diff", "patch",
            "comm", "join", "fold", "fmt", "nl", "od", "hexdump", "xxd", "strings", "jq", "yq",
            "xmllint", "base64", "md5sum", "sha256sum", "iconv",
        ]),
        ("cli.proc", &[
            "ps", "top", "htop", "btop", "pgrep", "pkill", "kill", "killall", "nice", "renice",
            "nohup", "setsid", "timeout", "watch", "xargs", "parallel", "lsof", "fuser",
            "strace", "ltrace", "pidof", "uptime", "free", "vmstat", "iostat", "mpstat", "sar",
            "dmesg", "journalctl", "systemctl", "loginctl", "hostnamectl", "timedatectl",
        ]),
        ("cli.net", &[
            "ip", "ss", "netstat", "ping", "traceroute", "tracepath", "mtr", "dig", "nslookup",
            "host", "whois", "curl", "wget", "aria2c", "httpie", "nc", "ncat", "socat", "ssh",
            "sshd", "ssh-keygen", "ssh-copy-id", "iptables", "nft", "ufw", "firewall-cmd",
            "nmcli", "iw", "iwconfig", "wpa_supplicant", "dhclient", "ethtool", "tcpdump",
            "tshark", "nmap",
        ]),
        ("cli.pkg", &[
            "apt", "apt-get", "apt-cache", "dpkg", "dpkg-query", "dnf", "yum", "rpm", "pacman",
            "yay", "paru", "zypper", "apk", "emerge", "nix", "flatpak", "snap", "pip", "pip3",
            "npm", "npx", "yarn", "pnpm", "cargo", "go", "gem", "composer", "brew",
        ]),
        ("cli.x11", &[
            "xrandr", "xdotool", "wmctrl", "xprop", "xwininfo", "xev", "xset", "xsetroot",
            "xclip", "xsel", "xmodmap", "setxkbmap", "xrdb", "xauth", "xhost", "xdpyinfo",
            "xinput", "xfconf-query", "gsettings", "dconf", "qdbus", "qdbus6", "kwriteconfig5",
            "kwriteconfig6", "plasma-apply-wallpaperimage", "xdg-open", "xdg-mime",
            "xdg-settings", "xdg-screensaver", "notify-send", "zenity", "kdialog",
        ]),
        ("cli.dev", &[
            "git", "gh", "make", "cmake", "ninja", "meson", "gcc", "g++", "clang", "rustc",
            "javac", "python3", "node", "deno", "bun", "docker", "podman", "kubectl", "helm",
            "terraform", "ansible", "vagrant", "tmux", "screen", "vim", "nvim", "nano",
            "emacs", "gdb", "lldb", "valgrind", "perf",
        ]),
        ("net.proto", &[
            "tcp", "udp", "icmp", "arp", "dhcp", "dns", "http", "https", "http2", "http3",
            "quic", "tls", "ssl", "ssh", "sftp", "ftp", "smtp", "imap", "pop3", "ldap", "smb",
            "cifs", "nfs", "ntp", "snmp", "bgp", "ospf", "wireguard", "openvpn", "ipsec",
            "websocket", "grpc", "mqtt", "rtsp", "webrtc", "vnc", "rdp", "x11-tcp",
        ]),
        ("hw.device", &[
            "cpu-core", "l1-cache", "l2-cache", "l3-cache", "ram-dimm", "nvme-ssd", "sata-ssd",
            "hdd", "gpu", "vram", "display-monitor", "hdmi-port", "displayport", "usb-c",
            "usb-a", "thunderbolt", "keyboard-device", "mouse-device", "touchpad-device",
            "touchscreen", "webcam", "microphone-device", "speaker", "headphone",
            "bluetooth-adapter", "wifi-card", "ethernet-nic", "battery-cell", "power-adapter",
            "cooling-fan", "thermal-sensor", "motherboard", "bios-uefi", "tpm-chip",
        ]),
        ("world.space", &[
            "point", "line", "segment", "ray", "angle", "triangle", "quadrilateral", "polygon",
            "ellipse", "arc", "curve", "border", "perimeter", "area", "volume", "centroid",
            "bounding-box", "overlap", "intersection", "union", "containment", "adjacency",
            "alignment", "symmetry", "gradient", "contrast", "luminance", "saturation", "hue",
            "opacity", "blur", "edge-sharpness", "texture", "pattern", "rhythm", "spacing",
            "density",
        ]),
        ("world.time", &[
            "nanosecond", "microsecond", "millisecond", "second", "minute", "hour", "day",
            "week", "month", "quarter", "year", "decade", "century", "timestamp", "epoch",
            "timezone", "utc", "local-time", "clock-face", "digital-clock", "analog-clock",
            "stopwatch", "countdown", "alarm", "schedule", "calendar-date", "weekday",
            "weekend", "morning", "afternoon", "evening", "night", "before", "during", "after",
            "simultaneous", "latency", "jitter", "fps", "refresh-rate", "polling-interval",
            "backoff", "ttl", "expiry",
        ]),
        ("world.plan", &[
            "goal", "subgoal", "milestone", "plan", "fallback-plan", "contingency", "budget",
            "cost", "time-cost", "energy-cost", "money-cost", "risk", "reward", "utility",
            "tradeoff", "constraint", "resource-limit", "capacity", "throughput", "bottleneck",
            "priority", "urgency", "dependency", "ordering", "parallelism", "serialization",
            "idempotence", "atomicity", "checkpoint", "rollback", "retry-policy",
            "circuit-breaker", "self-healing",
        ]),
    ];


    // 1. Epistemic & meta-reasoning ontology: how to gain knowledge, prove,
    // disprove, estimate, and evaluate importance in action chains.
    let epistemic: &[(&str, &str, &str, &str, &str)] = &[
        ("epistemic.observe", "observe", "gather raw evidence from the environment", REL_CAUSES, "epistemic.evidence"),
        ("epistemic.probe", "probe", "sample targeted pixels or system state cheaply", REL_IS_A, "epistemic.observe"),
        ("epistemic.sample", "sample", "inspect a small subset to estimate the whole", REL_IS_A, "epistemic.probe"),
        ("epistemic.measure", "measure", "quantify a geometric or temporal property", REL_IS_A, "epistemic.observe"),
        ("epistemic.compare", "compare", "contrast two observations or hypotheses", REL_REQUIRES, "epistemic.evidence"),
        ("epistemic.hypothesize", "hypothesize", "form a testable belief from context and graph", REL_CAUSES, "epistemic.hypothesis"),
        ("epistemic.hypothesis", "hypothesis", "a provisional belief to be proved or disproved", REL_IS_A, "abstract"),
        ("epistemic.evidence", "evidence", "observed data shifting belief probability", REL_IS_A, "abstract"),
        ("epistemic.prove", "prove", "accumulate enough confirming evidence to accept", REL_REQUIRES, "epistemic.evidence"),
        ("epistemic.disprove", "disprove", "find contradicting evidence to reject quickly", REL_EXCLUDES, "epistemic.prove"),
        ("epistemic.falsify", "falsify", "actively test the easiest way a hypothesis could fail", REL_IS_A, "epistemic.disprove"),
        ("epistemic.confirm", "confirm", "verify an expected postcondition after an action", REL_IS_A, "epistemic.prove"),
        ("epistemic.refute", "refute", "rule out a candidate so effort moves elsewhere", REL_IS_A, "epistemic.disprove"),
        ("epistemic.estimate", "estimate", "compute a fast approximate value for planning", REL_IS_A, "abstract"),
        ("epistemic.approximate", "approximate", "trade exactness for speed when exactness is unnecessary", REL_IS_A, "epistemic.estimate"),
        ("epistemic.predict", "predict", "project expected future state from an action", REL_CAUSES, "epistemic.hypothesis"),
        ("epistemic.infer", "infer", "derive a new fact from existing beliefs", REL_REQUIRES, "epistemic.evidence"),
        ("epistemic.abduce", "abduce", "infer the most likely cause of an observation", REL_IS_A, "epistemic.infer"),
        ("epistemic.backtrack", "backtrack", "abandon a failed branch and try the next best", REL_REQUIRES, "epistemic.refute"),
        ("epistemic.attention", "attention focus", "restrict probing to high-prior regions first", REL_CAUSES, "epistemic.info-gain"),
        ("epistemic.salience", "salience", "local contrast that stands out from background", REL_CAUSES, "epistemic.attention"),
        ("epistemic.info-gain", "information gain", "expected reduction in uncertainty per pixel read", REL_IS_A, "abstract"),
        ("epistemic.uncertainty", "uncertainty", "remaining doubt about a concept or state", REL_EXCLUDES, "epistemic.prove"),
        ("epistemic.false-positive", "false positive", "accepting a concept that is not actually there", REL_IS_A, "abstract"),
        ("epistemic.false-negative", "false negative", "missing a concept that is actually there", REL_IS_A, "abstract"),
        ("epistemic.critical-step", "critical step", "a step whose failure invalidates the whole chain", REL_REQUIRES, "epistemic.confirm"),
        ("epistemic.optional-step", "optional step", "a step that improves quality but is not mandatory", REL_EXCLUDES, "epistemic.critical-step"),
        ("epistemic.reversible", "reversible action", "an action whose effect can be cleanly undone", REL_IS_A, "abstract"),
        ("epistemic.irreversible", "irreversible action", "an action that cannot be undone and needs caution", REL_EXCLUDES, "epistemic.reversible"),
        ("epistemic.prerequisite", "prerequisite", "a state that must hold before an action can succeed", REL_IS_A, "abstract"),
        ("epistemic.postcondition", "postcondition", "the target state an action must bring about", REL_IS_A, "abstract"),
        ("epistemic.side-effect", "side effect", "an unintended state change caused by an action", REL_IS_A, "abstract"),
        ("epistemic.occlusion", "occlusion", "a front object hiding a rear object at the same rect", REL_IS_A, "abstract"),
        ("epistemic.staleness", "staleness", "memory that may no longer match the live screen", REL_REQUIRES, "epistemic.observe"),
    ];
    for &(id, name, desc, _rel, _to) in epistemic {
        add_passive(id, name, desc, KIND_ABSTRACT, "abstract");
    }
    for &(id, _name, _desc, rel, to) in epistemic {
        if has(g, to) {
            e(id, to, rel, 0.9, None);
        }
    }

    // 2. Bipolar state algebra (opposites via RelExcludes).
    let state_pairs: &[(&str, &str)] = &[
        ("open", "closed"),
        ("visible", "hidden"),
        ("focused", "unfocused"),
        ("selected", "unselected"),
        ("installed", "uninstalled"),
        ("running", "stopped"),
        ("mounted", "unmounted"),
        ("connected", "disconnected"),
        ("locked", "unlocked"),
        ("enabled", "disabled"),
        ("muted", "unmuted"),
        ("empty", "populated"),
        ("saved", "unsaved"),
        ("online", "offline"),
        ("clean", "dirty"),
        ("maximized", "restored"),
        ("minimized", "unminimized"),
        ("present", "absent"),
        ("occluded", "unoccluded"),
        ("ready", "busy"),
        ("valid", "invalid"),
        ("active", "inactive"),
        ("readable", "unreadable"),
        ("writable", "readonly"),
    ];
    for &(pa, pb) in state_pairs {
        let a = format!("state.{pa}");
        let b = format!("state.{pb}");
        add_passive(&a, pa, &format!("state of being {pa}"), KIND_ABSTRACT, "state");
        add_passive(&b, pb, &format!("state of being {pb}"), KIND_ABSTRACT, "state");
        e(&a, &b, REL_EXCLUDES, 0.98, None);
        e(&b, &a, REL_EXCLUDES, 0.98, None);
    }

    // 3. Entity × State and Entity × State-Transition graph (~4,200 concepts).
    // Models "everything is state change over time" so backward search can
    // reason over concrete entity states and transitions.
    for ent in entities {
        let ent_root = format!("ent.{ent}");
        add_passive(
            &ent_root,
            ent,
            &format!("entity class {ent}"),
            KIND_ABSTRACT,
            "object",
        );
        for st in entity_states {
            let sid = format!("es.{ent}.{st}");
            add_passive(
                &sid,
                &format!("{ent} is {st}"),
                &format!("{ent} in state {st}"),
                KIND_ABSTRACT,
                &format!("state.{st}"),
            );
            e(&sid, &ent_root, REL_REQUIRES, 0.85, None);
        }
        // Key state transitions over time for each entity.
        let transitions: &[(&str, &str)] = &[
        ("closed", "open"),
        ("open", "closed"),
        ("absent", "present"),
        ("present", "absent"),
        ("unselected", "selected"),
        ("unfocused", "focused"),
        ("occluded", "visible"),
        ("uninstalled", "installed"),
        ("stopped", "running"),
        ("running", "stopped"),
        ("stale", "updated"),
        ("dirty", "clean"),
        ("locked", "unlocked"),
        ("unlocked", "locked"),
        ("restored", "maximized"),
        ("maximized", "restored"),
        ("visible", "minimized"),
        ("unsaved", "saved"),
        ("disabled", "enabled"),
        ("enabled", "disabled"),
        ];
        for &(from_st, to_st) in transitions {
            let tid = format!("tr.{ent}.{from_st}-to-{to_st}");
            add_passive(
                &tid,
                &format!("{ent} {from_st}→{to_st}"),
                &format!("state transition of {ent} from {from_st} to {to_st} over time"),
                KIND_ABSTRACT,
                "change",
            );
            e(&tid, &format!("es.{ent}.{from_st}"), REL_REQUIRES, 0.85, None);
            e(&tid, &format!("es.{ent}.{to_st}"), REL_CAUSES, 0.9, None);
        }
    }

    // 4. Visual-geometric hypothesis templates (~1,800 concepts) for real-time
    // visual prober synthesis: (shape × spatial-region × contrast-role × scale).
    for sh in shapes {
        for reg in regions {
            for role in roles {
                let vid = format!("vis.{sh}.{reg}.{role}");
                add_passive(
                    &vid,
                    &format!("{reg} {sh} {role}"),
                    &format!("visual pattern: {role} shaped as {sh} in {reg} region"),
                    KIND_GEO,
                    "shape",
                );
            }
        }
    }

    // 5. File formats & extensions (120+ formats) linked to their domain.
    for (cat, exts) in formats {
        let cat_id = format!("fmt.cat.{cat}");
        add_passive(
            &cat_id,
            &format!("{cat} file format"),
            &format!("category of {cat} files"),
            KIND_SOFTWARE,
            "file",
        );
        for &ext in exts {
            let fid = format!("fmt.{}", ext.to_lowercase());
            add_passive(
                &fid,
                &format!(".{ext} file"),
                &format!("{cat} file with .{ext} extension"),
                KIND_SOFTWARE,
                &cat_id,
            );
        }
    }

    // 6. Comprehensive Linux CLI, Desktop, Network, Hardware & World-Knowledge
    // concepts (~2,500+ concepts across structured domains).
    for (domain, items) in domain_catalog {
        let d_root = format!("dom.{domain}");
        add_passive(
            &d_root,
            domain,
            &format!("knowledge domain {domain}"),
            KIND_ABSTRACT,
            "abstract",
        );
        for &it in items {
            let cid = format!("{domain}.{}", it.to_lowercase().replace(' ', "-"));
            add_passive(
                &cid,
                it,
                &format!("{it} ({domain})"),
                KIND_ABSTRACT,
                &d_root,
            );
        }
    }

    // 7. Action × Context × Verification-Strategy knowledge (~1,500 concepts)
    // encoding how different actions behave, what they cost, and how to prove
    // or disprove their completion efficiently.
    for ac in action_classes {
        for vm in verify_modes {
            let id = format!("verify.{ac}.{vm}");
            add_passive(
                &id,
                &format!("verify {ac} via {vm}"),
                &format!("verification strategy: confirm {ac} using {vm}"),
                KIND_ABSTRACT,
                "epistemic.confirm",
            );
        }
    }
    // Action × Failure-Mode × Recovery-Action knowledge (~600 concepts).
    for ac in action_classes {
        for fm in failure_modes {
            let id = format!("recover.{ac}.{fm}");
            add_passive(
                &id,
                &format!("recover {ac} from {fm}"),
                &format!("recovery pattern when {ac} encounters {fm}"),
                KIND_ABSTRACT,
                "epistemic.backtrack",
            );
        }
    }
}
