package conceptspace

// seedCommonDesktop adds the visual anatomy and the everyday relations of the
// programs a Linux desktop is used through most: the terminal (its prompt,
// line, output and the states a running command leaves on screen), the panel
// and its task buttons, the file manager (its list, columns, path bar and
// sidebar) and the dialogs that appear over them. These are the concepts
// requests name most often ("open the terminal", "type in the terminal",
// "open the file manager", "close the window", "change the background"), so
// their parts and what each action brings about are spelled out rather than
// left to the generic controls.
func seedCommonDesktop(g *Graph) {
	addc := func(id, name, desc, kind string, opts ...conceptOpt) *Concept {
		if c, ok := g.Get(id); ok {
			return c
		}
		c := &Concept{ID: id, Name: name, Description: desc, Kind: kind}
		for _, o := range opts {
			o(c)
		}
		return g.AddConcept(c)
	}
	type pendEdge struct {
		from, to, rel string
		p             float64
		meta          map[string]any
	}
	var pending []pendEdge
	e := func(from, to, relation string, p float64, meta map[string]any) {
		pending = append(pending, pendEdge{from, to, relation, p, meta})
	}
	defer func() {
		for _, x := range pending {
			if _, ok := g.Get(x.from); !ok {
				continue
			}
			if _, ok := g.Get(x.to); !ok {
				continue
			}
			g.AddEdge(x.from, x.to, x.rel, x.p, x.meta)
		}
	}()

	// ==========================================================================
	// The terminal
	// ==========================================================================

	// A terminal window is a window; inside it the last line is the prompt the
	// shell waits at, and above it the output of what was run.
	addc("terminal.window", "terminal window", "the window of a terminal emulator: its prompt, the line being typed and the output above", KindDesktop)
	e("terminal.window", CWindow, RelIsA, 0.95, nil)
	e("desktop.terminal", "terminal.window", RelHasPart, 0.9, map[string]any{"optional": true})

	addc("terminal.prompt", "shell prompt", "the line a shell prints when it waits for a command (user@host:~$)", KindDesktop,
		aliases("shell prompt", "command prompt line", "terminal prompt", "prompt line"))
	e("terminal.prompt", "terminal.content", RelLocated, 0.95, map[string]any{"of": "terminal.content"})
	e("terminal.prompt", "desktop.label", RelIsA, 0.85, nil)
	e("terminal.prompt", "rel.bottom", RelLocated, 0.7, map[string]any{"of": "terminal.content"})
	e("terminal.prompt", "terminal.awaiting-command", RelShows, 0.9, nil)

	addc("terminal.caret", "terminal cursor", "the block or bar caret of a terminal where the next character goes", KindDesktop,
		aliases("terminal cursor", "block cursor", "terminal caret"))
	e("terminal.caret", "desktop.caret", RelIsA, 0.9, nil)
	e("terminal.caret", "rel.bottom", RelLocated, 0.7, map[string]any{"of": "terminal.content"})

	addc("terminal.command-line", "command line", "the line being typed at the prompt: the command and its arguments", KindDesktop,
		aliases("typed command", "terminal command line", "command being typed"))
	e("terminal.command-line", "terminal.content", RelLocated, 0.9, map[string]any{"of": "terminal.content"})
	e("terminal.command-line", "act.type", RelAffords, 0.95, nil)
	e("terminal.command-line", "act.key", RelAffords, 0.9, nil)

	addc("terminal.awaiting-command", "terminal at a prompt", "the shell waits for a command: the prompt is the last line and nothing is running", KindAbstract,
		aliases("waiting at prompt", "shell ready", "terminal idle"))
	e("terminal.awaiting-command", "state", RelIsA, 0.85, nil)
	addc("terminal.command-running", "command running", "a command is running in the terminal: its output is coming and no new prompt has appeared", KindAbstract,
		aliases("command is running", "terminal busy", "command in progress"))
	e("terminal.command-running", "state", RelIsA, 0.85, nil)
	e("terminal.command-running", "desktop.terminal", RelLocated, 0.8, map[string]any{"of": "desktop.terminal"})
	e("terminal.awaiting-command", "terminal.command-running", RelExcludes, 0.95, nil)
	e("terminal.command-running", "terminal.awaiting-command", RelExcludes, 0.95, nil)

	// What typing at the prompt does: the line fills, Enter runs it, output
	// appears, and a prompt returns when the command ends.
	e("desktop.terminal", "terminal.output-region", RelHasPart, 0.9, map[string]any{"optional": true})
	addc("terminal.output-region", "terminal output", "the output a command printed above the prompt", KindDesktop,
		aliases("output region", "terminal output area"))
	e("terminal.output-region", "terminal.content", RelIsA, 0.95, nil)
	e("terminal.content", "change", RelExpect, 0.85, map[string]any{"after": []string{"act.type", "act.key"}, "spatial": "content-changed", "minMs": 80, "maxMs": 5000, "note": "what is typed and what it prints show in the content"})
	e("desktop.terminal", "terminal.awaiting-command", RelHasState, 0.7, nil)
	e("desktop.terminal", "terminal.command-running", RelHasState, 0.5, nil)

	// The parts every terminal window has: a tab bar with its new-tab button, a
	// title, a context menu (copy/paste), a find bar, zoom.
	addc("terminal.tab-bar", "terminal tab bar", "the row of tabs at the top of a terminal window", KindDesktop)
	e("terminal.tab-bar", "desktop.toolbar", RelIsA, 0.8, nil)
	e("terminal.tab-bar", "terminal.tab", RelHasPart, 0.9, map[string]any{"optional": true, "count": -1})
	e("terminal.tab-bar", "terminal.new-tab-button", RelHasPart, 0.9, map[string]any{"optional": true})
	e("terminal.tab", "desktop.tab", RelIsA, 0.95, nil)
	addc("terminal.new-tab-button", "terminal new tab button", "the + at the end of a terminal's tab bar", KindDesktop)
	e("terminal.new-tab-button", "desktop.button", RelIsA, 0.9, nil)
	e("terminal.new-tab-button", "act.click", RelAffords, 0.95, nil)
	e("terminal.new-tab-button", "terminal.tab", RelExpect, 0.85, map[string]any{"after": []string{"act.click"}, "minMs": 80, "maxMs": 2000})
	addc("terminal.title", "terminal title", "the text in a terminal window's header: the running program or the shell", KindDesktop)
	e("terminal.title", "desktop.window-title", RelIsA, 0.95, nil)
	e("terminal.title", "desktop.terminal", RelLocated, 0.85, map[string]any{"of": "desktop.window-header"})
	addc("terminal.context-menu", "terminal context menu", "the menu a right-click in a terminal opens: copy, paste, open link, split", KindDesktop)
	e("terminal.context-menu", "desktop.context-menu", RelIsA, 0.95, nil)
	e("desktop.terminal", "terminal.context-menu", RelExpect, 0.85, map[string]any{"after": []string{"act.right-click"}, "minMs": 80, "maxMs": 1500, "spatial": "rel.near"})
	addc("terminal.find-bar", "terminal find bar", "the bar that searches the terminal's scrollback (Ctrl+Shift+F)", KindDesktop)
	e("terminal.find-bar", "desktop.toolbar", RelIsA, 0.85, nil)
	e("terminal.find-bar", "desktop.text-field", RelHasPart, 0.9, map[string]any{"optional": true})
	e("terminal.find-bar", "act.find", RelAffords, 0.85, nil)
	addc("terminal.link", "terminal link", "a URL or path in a terminal's output that opens on Ctrl+click", KindDesktop)
	e("terminal.link", "desktop.link", RelIsA, 0.9, nil)
	e("terminal.link", "web.url", RelRequires, 0.5, map[string]any{"optional": true})
	e("terminal.link", "act.click", RelAffords, 0.7, nil)
	addc("terminal.bell", "terminal bell", "the flash or sound a terminal gives when a command rings the bell", KindAbstract)
	e("terminal.bell", "state", RelIsA, 0.85, nil)
	addc("terminal.selection", "terminal selection", "the text selected in a terminal, ready to copy", KindDesktop)
	e("terminal.selection", "ui.text-selection", RelIsA, 0.95, nil)
	e("terminal.selection", "act.copy", RelAffords, 0.9, nil)

	// ==========================================================================
	// The panel, its task buttons, tray and workspace cells
	// ==========================================================================

	addc("desktop.taskbar-button", "taskbar button", "a panel button for one open window: its icon and title; clicking it focuses or minimizes the window", KindDesktop,
		aliases("task button", "window button in the panel", "taskbar item", "panel window button"))
	e("desktop.taskbar-button", CPanelButton, RelIsA, 0.95, nil)
	e("desktop.taskbar-button", "desktop.window", RelRepresents, 0.85, nil)
	e("desktop.taskbar-button", "act.click", RelAffords, 0.95, nil)
	e("desktop.taskbar-button", "state.focused", RelHasState, 0.4, nil)
	e("desktop.taskbar-button", "state.minimized", RelHasState, 0.4, nil)
	e("desktop.taskbar", "desktop.panel-button", RelIsA, 0.8, nil)

	addc("desktop.system-tray-icon", "tray icon", "a small icon in the panel's notification area (volume, network, battery, an application's status)", KindDesktop,
		aliases("notification area icon", "status icon"))
	e("desktop.system-tray-icon", CIcon, RelIsA, 0.85, nil)
	e("desktop.system-tray-icon", "act.click", RelAffords, 0.85, nil)
	e("desktop.system-tray", "desktop.notification", RelExpect, 0.5, map[string]any{"after": []string{"act.click"}, "minMs": 100, "maxMs": 2000, "spatial": "rel.near"})

	addc("desktop.panel-clock", "panel clock", "the clock in a panel: the time as text, often with a calendar popup on click", KindDesktop,
		aliases("panel time", "desktop clock"))
	e("desktop.panel-clock", "de.panel-clock", RelIsA, 0.95, nil)
	e("desktop.panel-clock", "desktop.panel", RelLocated, 0.85, map[string]any{"of": CPanel})
	e("desktop.panel-clock", "time.clock-time", RelShows, 0.95, nil)
	e("desktop.panel-clock", "act.click", RelAffords, 0.9, nil)
	e("desktop.panel-clock", "desktop.popup", RelExpect, 0.7, map[string]any{"after": []string{"act.click"}, "minMs": 100, "maxMs": 2000, "spatial": "rel.near"})

	addc("workspace.cell", "workspace cell", "one cell of the workspace switcher: a small rectangle standing for a virtual desktop", KindDesktop,
		aliases("workspace cell", "desktop cell", "virtual desktop cell"))
	e("workspace.cell", CPanelButton, RelIsA, 0.9, nil)
	e("workspace.cell", "workspace", RelRepresents, 0.9, nil)
	e("workspace.cell", "act.click", RelAffords, 0.95, nil)
	e("workspace", "workspace.current", RelHasState, 0.8, nil)
	addc("workspace.current", "current workspace", "the workspace shown now: its cell is marked in the switcher", KindAbstract)
	e("workspace.current", "state.focused", RelIsA, 0.8, nil)

	addc("desktop.show-desktop-button", "show desktop button", "the small strip at the far end of a panel that hides every window", KindDesktop)
	e("desktop.show-desktop-button", CPanelButton, RelIsA, 0.9, nil)
	e("desktop.show-desktop-button", "act.show-desktop", RelCauses, 0.9, nil)
	e("desktop.show-desktop-button", "act.click", RelAffords, 0.9, nil)

	// ==========================================================================
	// The file manager in everyday use
	// ==========================================================================

	addc("fm.file-row", "file row", "one line of the file manager's list: an icon, the name, type, size and date", KindDesktop,
		aliases("file row", "file entry row", "list row of files"))
	e("fm.file-row", "desktop.list", RelIsA, 0.8, nil)
	e("fm.file-row", "file", RelRepresents, 0.85, nil)
	e("fm.file-row", "act.click", RelAffords, 0.95, nil)
	e("fm.file-row", "act.double-click", RelAffords, 0.9, nil)
	e("fm.file-list", "fm.file-row", RelHasPart, 0.9, map[string]any{"optional": true, "count": -1})
	e("fm.file-grid", "fm.file-row", RelHasPart, 0.5, map[string]any{"optional": true, "count": -1})
	addc("fm.column-header", "column header", "the clickable header of a file-list column (name, size, type, modified): clicking sorts", KindDesktop,
		aliases("column header", "list header", "sort header", "name column header"))
	e("fm.column-header", "desktop.label", RelIsA, 0.85, nil)
	e("fm.column-header", "act.click", RelAffords, 0.9, nil)
	addc("fm.status-bar", "file manager status bar", "the bottom strip of a file manager: how many items are shown and how much space is free", KindDesktop)
	e("fm.status-bar", "desktop.status-bar", RelIsA, 0.95, nil)
	e("fm.status-bar", "text", RelShows, 0.8, nil)
	addc("fm.sort-indicator", "sort indicator", "the small arrow in a column header showing which way the list is sorted", KindDesktop)
	e("fm.sort-indicator", "desktop.icon", RelIsA, 0.8, nil)
	e("fm.sort-indicator", "act.click", RelAffords, 0.85, nil)
	addc("fm.search-field", "file manager search field", "the search box of the file manager: narrows the list to matching names", KindDesktop,
		aliases("file manager search", "search files field"))
	e("fm.search-field", "desktop.text-field", RelIsA, 0.95, nil)
	e("fm.search-field", "act.type", RelAffords, 0.95, nil)
	e("fm.search-field", "fm.file-list", RelExpect, 0.7, map[string]any{"after": []string{"act.type"}, "spatial": "content-changed", "minMs": 150, "maxMs": 2500})
	e("fm.search-field", "file", RelShows, 0.85, nil)
	e("desktop.file-manager", "fm.search-field", RelHasPart, 0.5, map[string]any{"optional": true})
	e("desktop.file-manager", "fm.status-bar", RelHasPart, 0.7, map[string]any{"optional": true})
	e("desktop.file-manager", "fm.sidebar", RelHasPart, 0.8, map[string]any{"optional": true})
	e("desktop.file-manager", "fm.path-bar", RelHasPart, 0.8, map[string]any{"optional": true})
	e("desktop.file-manager", "fm.location-entry", RelHasPart, 0.5, map[string]any{"optional": true})
	e("fm.path-bar", "folder", RelShows, 0.9, nil)
	e("fm.path-bar", "desktop.address-bar", RelIsA, 0.9, nil)
	e("fm.location-entry", "desktop.text-field", RelIsA, 0.95, nil)
	addc("fm.sidebar-item", "sidebar item", "a place in the file manager's sidebar (Home, Desktop, Documents, Downloads, Trash)", KindDesktop)
	e("fm.sidebar-item", "desktop.list", RelIsA, 0.8, nil)
	e("fm.sidebar-item", "act.click", RelAffords, 0.95, nil)
	e("fm.sidebar", "fm.sidebar-item", RelHasPart, 0.85, map[string]any{"optional": true, "count": -1})
	e("fm.sidebar", "desktop.sidebar", RelIsA, 0.9, nil)
	addc("fm.new-folder-button", "new folder button", "the toolbar button that creates a folder in the folder shown", KindDesktop,
		aliases("create folder button", "new folder toolbar button"))
	e("fm.new-folder-button", "desktop.button", RelIsA, 0.9, nil)
	e("fm.new-folder-button", "act.click", RelAffords, 0.95, nil)
	e("fm.new-folder-button", "folder", RelExpect, 0.75, map[string]any{"after": []string{"act.click"}, "minMs": 100, "maxMs": 2500, "spatial": "content-changed"})
	e("desktop.file-manager", "fm.new-folder-button", RelHasPart, 0.5, map[string]any{"optional": true})

	// ==========================================================================
	// Dialogs in everyday use
	// ==========================================================================

	addc("dialog.message", "dialog message", "the text a dialog shows: what happened or what it asks", KindDesktop, aliases("dialog message", "dialog text", "message text"))
	e("dialog.message", CLabel, RelIsA, 0.9, nil)
	addc("dialog.title", "dialog title", "the title bar text of a dialog naming it", KindDesktop, aliases("title of a dialog", "dialog caption"))
	e("dialog.title", "desktop.window-title", RelIsA, 0.95, nil)
	addc("dialog.button-row", "dialog button row", "the row of buttons at the bottom of a dialog (OK/Cancel, Yes/No)", KindDesktop,
		aliases("dialog buttons", "button row of a dialog"))
	e("dialog.button-row", "desktop.button-group", RelIsA, 0.9, nil)
	e("dialog.button-row", "act.click", RelAffords, 0.9, nil)
	// (The dialog's own parts are not added to desktop.dialog as requirements:
	// a requirement that is not confirmed costs a recognised dialog belief, and
	// every dialog would need the message, title and button row to be seen as
	// one. They stay the parts of the concrete dialog kinds below.)
	e("dialog.message", "desktop.dialog", RelLocated, 0.8, map[string]any{"of": "desktop.dialog"})
	e("dialog.button-row", "desktop.dialog", RelLocated, 0.8, map[string]any{"of": "desktop.dialog"})

	// A file chooser: places on the left, the files in the middle, a name field
	// and the Open/Save buttons.
	addc("dlg.places-sidebar", "places sidebar", "the left column of a file chooser listing Home, Desktop, Documents, Downloads", KindDesktop)
	e("dlg.places-sidebar", "desktop.sidebar", RelIsA, 0.9, nil)
	e("ui.file-chooser", "dlg.places-sidebar", RelHasPart, 0.7, map[string]any{"optional": true})
	e("ui.file-chooser", "desktop.text-field", RelHasPart, 0.7, map[string]any{"optional": true})
	e("ui.file-chooser", "desktop.entry.ok", RelHasPart, 0.8, map[string]any{"optional": true})
	e("ui.file-chooser", "desktop.entry.cancel", RelHasPart, 0.8, map[string]any{"optional": true})
	e("ui.file-chooser", "file", RelShows, 0.9, nil)
	e("ui.file-chooser", "folder", RelShows, 0.9, nil)

	// ==========================================================================
	// Expectation methods: what typing, toggling, dragging and scrolling change
	// ==========================================================================

	// A text field that receives typing shows it: the field's own box changes.
	e("desktop.text-field", "change", RelExpect, 0.9, map[string]any{"after": []string{"act.type", "act.paste"}, "spatial": "content-changed", "minMs": 80, "maxMs": 2000, "note": "what is typed shows in the field"})
	e("desktop.text-area", "change", RelExpect, 0.85, map[string]any{"after": []string{"act.type", "act.paste"}, "spatial": "content-changed", "minMs": 80, "maxMs": 2000})
	e("desktop.checkbox", "change", RelExpect, 0.85, map[string]any{"after": []string{"act.click"}, "spatial": "content-changed", "minMs": 50, "maxMs": 1500, "note": "a checkbox is ticked or unticked by its click"})
	e("desktop.radio-button", "change", RelExpect, 0.8, map[string]any{"after": []string{"act.click"}, "spatial": "content-changed", "minMs": 50, "maxMs": 1500})
	e("desktop.slider", "change", RelExpect, 0.8, map[string]any{"after": []string{"act.drag", "act.click"}, "spatial": "content-changed", "minMs": 50, "maxMs": 1500})
	e("desktop.progress-bar", "change", RelExpect, 0.7, map[string]any{"after": []string{"act.click", "act.type", "act.key"}, "spatial": "content-changed", "minMs": 100, "maxMs": 5000})
	e("desktop.list", "change", RelExpect, 0.75, map[string]any{"after": []string{"act.click", "act.type", "act.key"}, "spatial": "content-changed", "minMs": 80, "maxMs": 2000})
	e("desktop.table", "change", RelExpect, 0.75, map[string]any{"after": []string{"act.click", "act.type", "act.key"}, "spatial": "content-changed", "minMs": 80, "maxMs": 2000})

	// The keyboard works what has the focus: a window or a field, not the
	// screen at large (the display is only a target when nothing else is named).
	e("desktop.window", "act.key", RelAffords, 0.9, nil)

	// A right-click on the things one right-clicks most opens their menu near.
	for _, id := range []string{"desktop.icon", "desktop.launcher", "file", "folder", "desktop.window", "desktop.terminal", "desktop.file-manager"} {
		e(id, "desktop.context-menu", RelExpect, 0.75, map[string]any{"after": []string{"act.right-click"}, "minMs": 80, "maxMs": 1500, "spatial": "rel.near"})
	}
}
