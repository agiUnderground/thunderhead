package conceptspace

import (
	"strings"
)

// seedTheWorld6 enriches the concept space with structured state-transition
// concepts, common desktop shortcuts/means, popular Linux programs with real
// command mappings, and everyday physical/resource reasoning concepts for
// backward-chaining goal search.
func seedTheWorld6(g *Graph) {
	add := func(id, name, desc, kind, parent string, aliases ...string) {
		if _, ok := g.Get(id); ok {
			return
		}
		c := &Concept{
			ID: id, Name: name, Description: desc, Kind: kind,
			Aliases: aliases, Prior: 0.3, FalsePositive: 0.15,
			Taskable: kind == KindSoftware || kind == KindDesktop,
		}
		g.AddConcept(c)
		if parent != "" {
			if _, ok := g.Get(parent); ok {
				g.AddEdge(id, parent, RelIsA, 0.95, nil)
			}
		}
	}

	// 1. Goal/result states and causal action -> state links for reverse search.
	states := []struct {
		id, name, desc string
		byAction       string
	}{
		{"state.selected", "selected", "an item is currently highlighted/chosen", "act.select"},
		{"state.updated", "updated", "packages or data are up to date", "act.update"},
		{"state.upgraded", "upgraded", "installed software is at the latest version", "act.upgrade"},
		{"state.found", "found", "a target file or item has been located", "act.find"},
		{"state.created", "created", "a new file or folder now exists", "act.create"},
		{"state.renamed", "renamed", "an item has a new name", "act.rename"},
		{"state.copied", "copied", "content is placed on the clipboard", "act.copy"},
		{"state.pasted", "pasted", "clipboard content was inserted", "act.paste"},
		{"state.saved", "saved", "changes are written to disk", "act.save"},
		{"state.locked", "locked", "the desktop session is locked", "act.lock"},
		{"state.unlocked", "unlocked", "the desktop session is unlocked", "act.unlock"},
		{"state.muted", "muted", "audio output is silenced", "act.mute"},
		{"state.refreshed", "refreshed", "view or list was reloaded", "act.refresh"},
	}
	for _, st := range states {
		add(st.id, st.name, st.desc, KindAbstract, "state", st.name)
		if _, ok := g.Get(st.byAction); ok {
			g.AddEdge(st.byAction, st.id, RelCauses, 0.9, nil)
		}
	}
	// Focus causality: keyboard input (keys, typing) requires the target window
	// or control to have input focus; clicking a window/control gives it focus.
	g.AddEdge("act.key", "state.focused", RelRequires, 0.92, map[string]any{"note": "keys go to whichever window currently has input focus"})
	g.AddEdge("act.type", "state.focused", RelRequires, 0.95, map[string]any{"note": "typed text requires keyboard focus on the target"})
	g.AddEdge("act.click", "state.focused", RelCauses, 0.95, map[string]any{"note": "clicking a window or input field gives it keyboard focus"})

	// 2. Common desktop shortcut actions wired to primitives.
	shortcuts := []struct {
		id, name, desc, key, scope string
		aliases                    []string
	}{
		{"act.rename", "rename", "change the name of a selected item", "f2", "", []string{"rename", "change name"}},
		{"act.refresh", "refresh", "reload the current view", "f5", "", []string{"refresh", "reload"}},
		{"act.switch-window", "switch window", "switch focus to another open window", "alt+tab", "", []string{"switch window", "next window", "alt tab"}},
		{"act.lock", "lock screen", "lock the desktop session", "ctrl+alt+l", "", []string{"lock screen", "lock desktop", "lock computer"}},
		{"act.screenshot", "take screenshot", "capture an image of the screen", "printscreen", "", []string{"screenshot", "take screenshot", "capture screen"}},
	}
	for _, sc := range shortcuts {
		add(sc.id, sc.name, sc.desc, KindAction, "change", sc.aliases...)
		meta := map[string]any{"key": sc.key}
		if sc.scope != "" {
			meta["scope"] = sc.scope
		}
		g.AddEdge(sc.id, "act.key", RelMeans, 0.8, meta)
	}
	g.AddEdge("act.lock", "act.run", RelMeans, 0.75, map[string]any{"host": true, "command": true, "verify": "exit", "note": "lock session via loginctl"})
	g.AddEdge("act.lock", "command", RelDoneBy, 0.85, map[string]any{"cmd": "loginctl lock-session", "action": "act.lock"})
	g.AddEdge("act.lock", "command", RelDoneBy, 0.7, map[string]any{"cmd": "xdg-screensaver lock", "action": "act.lock"})

	// 2b. Facts about this computer a question may ask for: each is a value the
	// concept space knows how to read (the command that prints it), so the
	// engine does not need to be told what "kernel version" means or how to
	// get it — the concept's own edge says so.
	facts := []struct {
		id, name, desc, cmd string
		aliases             []string
	}{
		{"os.kernel-version", "kernel version", "the version of the kernel this system is running", "uname -r", []string{"kernel version", "version of kernel", "version of the kernel", "kernel release"}},
		{"os.name", "operating system", "the operating system this computer runs (its distribution and version)", ". /etc/os-release 2>/dev/null && printf '%s' \"$PRETTY_NAME\" || uname -s", []string{"operating system", "os name", "distribution", "distro", "which os", "what os", "linux version", "system version"}},
		{"os.hostname", "hostname", "this computer's name on the network", "hostname", []string{"hostname", "computer name", "machine name"}},
		{"os.uptime", "uptime", "how long the system has been running since its last start", "uptime -p 2>/dev/null || uptime", []string{"uptime", "how long the system has been running", "running since", "since when is the system running"}},
		{"os.ip", "IP address", "the network address of this computer", "hostname -I 2>/dev/null || ip -4 -o addr show scope global | awk '{print $4}'", []string{"ip address", "ip", "network address", "my ip", "lan address"}},
		{"os.memory", "memory", "the RAM of this computer and how much of it is in use", "free -g | awk 'NR==2 {printf \"%d GiB in total, %d GiB in use, %d GiB available\", $2, $3, $7}'", []string{"memory", "ram", "how much memory", "how much ram", "memory usage"}},
		{"os.disk", "disk space", "the storage of this computer and how much of it is free", "df -h / | awk 'NR==2 {printf \"%s in total, %s used, %s free\", $2, $3, $4}'", []string{"disk space", "disk", "storage", "free space", "how much disk", "disk usage"}},
		{"os.cpu", "processor", "the CPU of this computer and its number of cores", "printf '%s cores; ' \"$(nproc)\"; grep -m1 'model name' /proc/cpuinfo | cut -d: -f2 | sed 's/^ //'", []string{"cpu", "processor", "cores", "how many cores", "number of cores"}},
		{"os.user", "user", "the user account logged in", "whoami", []string{"user", "username", "who am i", "which user", "current user"}},
	}
	for _, f := range facts {
		add(f.id, f.name, f.desc, KindAbstract, "value", f.aliases...)
		g.AddEdge(f.id, "command", RelDoneBy, 0.9, map[string]any{"cmd": f.cmd, "action": "fact", "note": "the value is read by running this command and taking its output"})
	}
	if _, ok := g.Get("os.kernel"); ok {
		g.AddEdge("os.kernel", "os.kernel-version", RelHasPart, 0.8, map[string]any{"note": "a kernel has a version"})
	}
	if _, ok := g.Get("computer"); ok {
		for _, id := range []string{"os.name", "os.hostname", "os.uptime", "os.ip", "os.memory", "os.disk", "os.cpu", "os.user"} {
			g.AddEdge("computer", id, RelHasPart, 0.7, nil)
		}
	}
	g.AddEdge("os.name", "os.kernel-version", RelHasPart, 0.6, map[string]any{"optional": true, "note": "an operating system ships a kernel version"})

	// 3. Popular Linux desktop & CLI programs with real executable commands so
	// backward planning and local pre-flight installation probing work cleanly.
	programs := []struct {
		id, name, desc, cmd, de string
		aliases                 []string
	}{
		{"app.vlc", "VLC", "VLC media player", "vlc", "", []string{"vlc", "vlc player", "vlc media player"}},
		{"app.mpv", "mpv", "lightweight video player", "mpv", "", []string{"mpv"}},
		{"app.gimp", "GIMP", "GNU Image Manipulation Program", "gimp", "", []string{"gimp"}},
		{"app.inkscape", "Inkscape", "vector graphics editor", "inkscape", "", []string{"inkscape"}},
		{"app.blender", "Blender", "3D creation suite", "blender", "", []string{"blender"}},
		{"app.obs", "OBS Studio", "screen recording and streaming studio", "obs", "", []string{"obs", "obs studio"}},
		{"app.libreoffice", "LibreOffice", "office productivity suite", "libreoffice", "", []string{"libreoffice", "libre office"}},
		{"app.vscode", "VS Code", "Visual Studio Code editor", "code", "", []string{"vscode", "vs code", "visual studio code"}},
		{"app.thunderbird", "Thunderbird", "email client", "thunderbird", "", []string{"thunderbird"}},
		{"app.spotify", "Spotify", "music streaming client", "spotify", "", []string{"spotify"}},
		{"app.discord", "Discord", "chat and voice client", "discord", "", []string{"discord"}},
		{"app.slack", "Slack", "team messaging client", "slack", "", []string{"slack"}},
		{"app.telegram", "Telegram", "messaging app", "telegram-desktop", "", []string{"telegram"}},
		{"app.steam", "Steam", "game store and launcher", "steam", "", []string{"steam"}},
		{"app.kcalc", "KCalc", "KDE scientific calculator", "kcalc", "kde", []string{"kcalc"}},
		{"app.gnome-calculator", "GNOME Calculator", "GNOME calculator", "gnome-calculator", "gnome", []string{"gnome calculator"}},
		{"app.galculator", "Galculator", "lightweight GTK calculator", "galculator", "xfce", []string{"galculator"}},
		{"app.pavucontrol", "Volume Control", "PulseAudio volume control", "pavucontrol", "", []string{"pavucontrol", "volume control", "sound mixer"}},
		{"app.gwenview", "Gwenview", "KDE image viewer", "gwenview", "kde", []string{"gwenview"}},
		{"app.okular", "Okular", "KDE document viewer", "okular", "kde", []string{"okular"}},
		{"app.spectacle", "Spectacle", "KDE screenshot utility", "spectacle", "kde", []string{"spectacle"}},
		{"app.xfce4-screenshooter", "Xfce Screenshot", "Xfce screenshot utility", "xfce4-screenshooter", "xfce", []string{"xfce4 screenshooter"}},
		{"app.evince", "Document Viewer", "GNOME PDF viewer", "evince", "gnome", []string{"evince"}},
		{"app.eog", "Image Viewer", "GNOME image viewer", "eog", "gnome", []string{"eog", "eye of gnome"}},
		{"app.ark", "Ark", "KDE archive manager", "ark", "kde", []string{"ark"}},
		{"app.file-roller", "Archive Manager", "GNOME archive manager", "file-roller", "gnome", []string{"file roller"}},
		{"app.audacity", "Audacity", "audio editor", "audacity", "", []string{"audacity"}},
		{"app.wireshark", "Wireshark", "network protocol analyzer", "wireshark", "", []string{"wireshark"}},
		{"app.keepassxc", "KeePassXC", "offline password manager", "keepassxc", "", []string{"keepassxc"}},
		{"app.qbittorrent", "qBittorrent", "BitTorrent client", "qbittorrent", "", []string{"qbittorrent"}},
		{"app.htop", "htop", "interactive process viewer", "htop", "", []string{"htop"}},
		{"app.btop", "btop", "resource monitor", "btop", "", []string{"btop"}},
	}
	for _, pr := range programs {
		add(pr.id, pr.name, pr.desc, KindSoftware, "program", pr.aliases...)
		meta := map[string]any{"cmd": pr.cmd}
		if pr.de != "" {
			meta["requires"] = pr.de
		}
		g.AddEdge(pr.id, "command", RelDoneBy, 0.85, meta)
		g.AddEdge(pr.id, "desktop.window", RelHasPart, 0.9, nil)
		g.AddEdge(pr.id, "act.open", RelAffords, 0.95, nil)
		g.AddEdge(pr.id, "act.close", RelAffords, 0.9, nil)
		g.AddEdge(pr.id, "desktop.window", RelExpect, 0.85, map[string]any{"after": []string{"act.open"}, "minMs": 300, "maxMs": 8000})
	}

	// Wire generic calculator / screenshot / archive / image-viewer / pdf-viewer
	// categories to their DE-specific implementations.
	categoryCmds := map[string][]struct {
		cmd, de string
		p       float64
	}{
		"app.calculator": {
			{"kcalc", "kde", 0.85}, {"galculator", "xfce", 0.8}, {"gnome-calculator", "gnome", 0.85}, {"xcalc", "", 0.5},
		},
		"app.screenshot-tool": {
			{"spectacle", "kde", 0.85}, {"xfce4-screenshooter", "xfce", 0.85}, {"gnome-screenshot", "gnome", 0.85},
		},
		"app.archive-manager": {
			{"ark", "kde", 0.85}, {"file-roller", "gnome", 0.8}, {"xarchiver", "xfce", 0.8},
		},
		"app.pdf-viewer": {
			{"okular", "kde", 0.85}, {"evince", "gnome", 0.85}, {"atril", "mate", 0.7},
		},
		"app.system-monitor": {
			{"plasma-systemmonitor", "kde", 0.85}, {"xfce4-taskmanager", "xfce", 0.85}, {"gnome-system-monitor", "gnome", 0.85},
		},
	}
	for cid, list := range categoryCmds {
		if _, ok := g.Get(cid); !ok {
			continue
		}
		for _, item := range list {
			meta := map[string]any{"cmd": item.cmd}
			if item.de != "" {
				meta["requires"] = item.de
			}
			g.AddEdge(cid, "command", RelDoneBy, item.p, meta)
		}
	}

	// 4. General world/resource/cost reasoning concepts (abstract, non-taskable
	// so they enrich reasoning without polluting desktop object matching).
	abstractDomains := map[string][]string{
		"resource":  {"cpu", "memory", "disk space", "battery", "bandwidth", "money", "time budget", "energy", "permission", "credentials", "privileges"},
		"transport": {"walking", "bicycle", "bus", "train", "car", "taxi", "airplane", "subway", "ferry", "distance", "route", "destination", "origin"},
		"sys-ops":   {"package index", "software repository", "dependency tree", "systemd service", "journal log", "cron job", "disk mount", "swap space", "firewall rule", "dns resolver"},
	}
	for domain, names := range abstractDomains {
		parent := "abstract"
		if _, ok := g.Get(parent); !ok {
			parent = "object"
		}
		for _, n := range names {
			id := domain + "." + strings.ReplaceAll(strings.ToLower(n), " ", "-")
			add(id, n, n+" ("+domain+")", KindAbstract, parent, strings.ToLower(n))
		}
	}
}
