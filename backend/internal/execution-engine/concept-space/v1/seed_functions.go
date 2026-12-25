package conceptspace

import "strings"

// seedFunctionsAndStates gives things what they are for, what they can do,
// what they are inside, and how long their doing takes.
//
// A thing made by someone is made for a purpose (a calculator for
// computation): designed-for names that purpose. What it can do in detail
// beyond the bare purpose are its capabilities (adding, subtracting,
// remembering a number). Being a physical object, it also serves purposes
// nobody designed it for — it is flat and heavy, so it can press papers,
// prop a window open, be thrown: serves-as. A thing with an inner structure
// (a state: the calculator's display value and pending operation, the
// terminal's directory and running command) does not change in an instant:
// the result shows a moment after the keys, a command's output after the
// Enter — the duration sits on the function and on the thing's edge to it,
// and every expectation after an action on the thing is given at least that
// long.

// Relation names of this part of the space.
const (
	RelDesignedFor = "designed-for" // From (a thing made by someone) is made for the purpose To (a function)
	RelCan         = "can"          // From is capable of the finer function To
	RelServesAs    = "serves-as"    // From can be used as To, though it was not made for it (a natural function)
)

func seedFunctionsAndStates(g *Graph) {
	add := func(id, name, desc, kind, parent string, aliases ...string) *Concept {
		c := &Concept{ID: id, Name: name, Description: desc, Kind: KindAbstract, Aliases: aliases}
		g.AddConcept(c)
		if parent != "" {
			if _, ok := g.Get(parent); ok {
				g.AddEdge(id, parent, RelIsA, 0.95, nil)
			}
		}
		return c
	}
	if _, ok := g.Get("function"); !ok {
		add("function", "function", "what a thing does or is for", KindAbstract, "", "function", "purpose", "use")
	}

	// ---- Purposes (designed for) and capabilities --------------------------
	purposes := []struct {
		id, name, alias, desc string
		caps                  []string // capability ids (created below)
	}{
		{"fn.compute", "computation", "compute,computation,calculate,calculation,arithmetic,do math,mathematics", "producing the result of arithmetic on numbers", []string{"fn.add", "fn.subtract", "fn.multiply", "fn.divide", "fn.percent", "fn.square-root", "fn.remember-number"}},
		{"fn.run-command", "running commands", "run commands,run a command,execute commands,command line,shell commands", "having the operating system execute command lines and show their output", []string{"fn.clear-screen", "fn.navigate-folders", "fn.edit-text"}},
		{"fn.edit-text", "editing text", "edit text,write text,text editing,typing text,write code", "entering and changing text", nil},
		{"fn.organize-files", "managing files", "manage files,organize files,file management,browse files,move files,copy files", "finding, moving, copying, renaming and deleting files and folders", []string{"fn.navigate-folders"}},
		{"fn.browse-web", "browsing the web", "browse the web,web browsing,surf the web,open a website,search the web", "loading and showing web pages", []string{"fn.search-web"}},
		{"fn.play-media", "playing media", "play media,playback,play music,play video,play a file", "playing audio and video", []string{"fn.pause", "fn.resume", "fn.set-volume"}},
		{"fn.show-time", "showing the time", "show the time,tell the time,show the clock,what time is it", "showing what time it is", nil},
		{"fn.compose-document", "writing documents", "write a document,word processing,compose text,write a letter", "writing and formatting documents", nil},
		{"fn.compute-tables", "spreadsheets", "spreadsheet,spreadsheets,calculate a table,table of numbers,excel", "computing over tables of numbers", nil},
		{"fn.edit-image", "editing images", "edit an image,image editing,draw,paint,retouch,photoshop", "creating and changing images", nil},
		{"fn.send-message", "messaging", "send a message,messaging,chat,email,mail,instant messaging", "sending messages to other people", nil},
		{"fn.switch-workspace", "switching workspaces", "switch workspaces,change workspace,virtual desktops", "going to another virtual desktop", nil},
	}
	caps := []struct{ id, name, alias, desc, of string }{
		{"fn.add", "adding", "add,plus,sum,addition", "summing numbers", "fn.compute"},
		{"fn.subtract", "subtracting", "subtract,minus,subtraction,difference", "taking one number from another", "fn.compute"},
		{"fn.multiply", "multiplying", "multiply,times,multiplication,product", "multiplying numbers", "fn.compute"},
		{"fn.divide", "dividing", "divide,division,quotient,over", "dividing numbers", "fn.compute"},
		{"fn.percent", "percent", "percent,percentage", "a share of a hundred", "fn.compute"},
		{"fn.square-root", "square root", "square root,sqrt,root", "the root of a number", "fn.compute"},
		{"fn.remember-number", "number memory", "memory,remember number,memory recall,m+", "keeping a number to use later", "fn.compute"},
		{"fn.clear-screen", "clearing the screen", "clear screen,clear the terminal,clear output", "wiping what a terminal shows", "fn.run-command"},
		{"fn.navigate-folders", "navigating folders", "navigate folders,open folder,go to folder,change directory,cd", "going into another folder", "fn.organize-files"},
		{"fn.search-web", "searching the web", "search web,web search,google,search online", "finding pages by words", "fn.browse-web"},
		{"fn.pause", "pausing", "pause,pausing", "stopping playback for a moment", "fn.play-media"},
		{"fn.resume", "resuming", "resume,continue playback,unpause", "continuing playback", "fn.play-media"},
		{"fn.set-volume", "setting the volume", "set volume,volume,turn up,turn down,mute,unmute", "how loud playback is", "fn.play-media"},
	}
	for _, p := range purposes {
		add(p.id, p.name, p.desc, KindAbstract, "function", splitAliases(p.alias)...)
	}
	for _, c := range caps {
		add(c.id, c.name, c.desc, KindAbstract, "function", splitAliases(c.alias)...)
		if _, ok := g.Get(c.of); ok {
			g.AddEdge(c.of, c.id, RelHasPart, 0.85, nil) // a purpose is met by its capabilities
		}
	}
	// How long a function takes (the state of the thing changes in that time).
	durations := []struct {
		id, note string
		min, max float64
	}{
		{"fn.compute", "a computation shows a moment after the keys", 80, 600},
		{"fn.run-command", "a command's output takes as long as the command", 200, 8000},
		{"fn.edit-text", "typed text appears at once", 30, 300},
		{"fn.organize-files", "opening a folder takes a moment", 150, 2500},
		{"fn.browse-web", "a page loads in a to several seconds", 500, 10000},
		{"fn.play-media", "playback starts in a moment", 100, 3000},
		{"fn.show-time", "the time is there at once", 50, 300},
		{"fn.compose-document", "a document opens in a moment", 300, 3000},
		{"fn.compute-tables", "a spreadsheet opens in a moment", 300, 3000},
		{"fn.edit-image", "an image editor takes seconds", 500, 8000},
		{"fn.send-message", "a message is sent in a moment", 100, 2000},
		{"fn.switch-workspace", "the desktop changes in a blink", 80, 800},
	}
	for _, d := range durations {
		g.AddEdge(d.id, "duration", RelDuration, 0.9, map[string]any{"minMs": d.min, "maxMs": d.max, "note": d.note})
	}

	// ---- Internal state ------------------------------------------------------
	states := []struct {
		id, name, alias, desc string
		parts                 []string
	}{
		{"calc.state", "the calculator's state", "calculator state,calculator memory,calculator display,what the calculator shows", "what the calculator holds inside: the number shown, the operation waiting, the number remembered",
			[]string{"calc.display", "calc.pending-op", "calc.memory"}},
		{"terminal.state", "the terminal's state", "terminal state,shell state,terminal session", "what the terminal holds inside: the folder it is in, the command running, what scrolled away",
			[]string{"terminal.cwd", "terminal.foreground", "terminal.scrollback"}},
		{"editor.state", "the editor's state", "editor state,document state,unsaved changes", "what the editor holds inside: the text being edited, where the caret is, whether it is saved",
			[]string{"editor.document", "editor.modified"}},
		{"fm.state", "the file manager's state", "file manager state,current folder,selection", "what the file manager holds inside: the folder shown and what is selected in it",
			[]string{"fm.location", "fm.selection"}},
		{"player.state", "the player's state", "player state,playback state", "what a media player holds inside: whether it plays, where in the file it is, how loud",
			[]string{"media.playback", "player.position", "player.volume"}},
		{"browser.state", "the browser's state", "browser state,tabs,open pages", "what a browser holds inside: the pages open, the page shown, where one has been",
			[]string{"browser.page", "browser.tabs", "browser.history"}},
	}
	parts := []struct{ id, name, alias, desc string }{
		{"calc.display", "what the calculator shows", "calculator display,display value,shown result", "the number on the calculator's display"},
		{"calc.pending-op", "pending operation", "pending operation,pending operator", "the operation waiting for its second number"},
		{"calc.memory", "the remembered number", "calculator memory,memory value", "the number kept in the calculator's memory"},
		{"terminal.cwd", "current directory", "current directory,working directory,current folder,where the shell is", "the folder the shell is in"},
		{"terminal.foreground", "the running command", "running command,foreground command,foreground process", "the command the shell is running, if any"},
		{"editor.document", "the document", "document,text being edited,buffer,file contents", "the text the editor holds"},
		{"editor.modified", "unsaved changes", "unsaved changes,modified,dirty buffer,not saved", "whether the document differs from the file"},
		{"fm.location", "current folder", "current folder,open folder,shown folder", "the folder the file manager shows"},
		{"fm.selection", "the selection", "selection,selected files,selected items", "the files selected in the file manager"},
		{"player.position", "playback position", "playback position,position in the file,seek position", "where in the file playback is"},
		{"player.volume", "volume", "volume,loudness", "how loud the player plays"},
		{"browser.page", "the current page", "current page,open page,web page shown", "the page the browser shows"},
		{"browser.tabs", "open tabs", "tabs,open tabs,tab strip", "the pages open in the browser"},
		{"browser.history", "browsing history", "history,browsing history,visited pages", "the pages visited before"},
	}
	for _, s := range states {
		add(s.id, s.name, s.desc, KindAbstract, "state", splitAliases(s.alias)...)
	}
	for _, p := range parts {
		if _, ok := g.Get(p.id); !ok {
			add(p.id, p.name, p.desc, KindAbstract, "information", splitAliases(p.alias)...)
		}
	}
	for _, s := range states {
		for _, p := range s.parts {
			if _, ok := g.Get(p); ok {
				g.AddEdge(s.id, p, RelHasPart, 0.85, nil)
			}
		}
	}

	// ---- Many instances of one program ----------------------------------------
	// N windows of one program may lie exactly on one another: the pixels
	// show one window whether one or three are open. Three things know: the
	// window manager lists every one; the taskbar groups them under one
	// button that carries their count (a small number — a digit to read);
	// and dragging the top one aside shows the next. A program's instances
	// are part of its state.
	add("rel.stacked-on", "stacked on", "lying exactly over another window of the same program", KindRelation, "", "stacked on", "exactly behind", "one on top of another")
	add("program.instances", "instances of a program", "how many windows of the program are open, stacked or apart", KindAbstract, "state", "instances", "window count", "number of windows", "copies of the program", "how many are open")
	add("desktop.taskbar-group", "taskbar group button", "the taskbar's one button for a program, standing for all of its windows", KindDesktop, CPanelButton, "taskbar group button", "grouped taskbar button", "taskbar button group", "program's taskbar button")
	add("desktop.badge-count", "instance count badge", "the small number on a taskbar group button: how many windows of the program are open", KindDesktop, "desktop.label", "instance count badge", "count badge", "taskbar count", "number on the taskbar button", "group count")
	if _, ok := g.Get("program"); ok {
		g.AddEdge("program", "program.instances", RelHasState, 0.9, map[string]any{"note": "a program has as many instances as it has windows"})
		g.AddEdge("program", "desktop.badge-count", RelShows, 0.7, map[string]any{"optional": true, "note": "the taskbar shows how many are open"})
	}
	if _, ok := g.Get("desktop.taskbar-group"); ok {
		g.AddEdge("desktop.taskbar-group", "desktop.badge-count", RelHasPart, 0.7, map[string]any{"optional": true, "note": "shown when more than one is open"})
		g.AddEdge("desktop.taskbar-group", "program", RelRepresents, 0.9, nil)
	}
	if _, ok := g.Get("desktop.badge-count"); ok {
		if _, ok := g.Get("text.number"); ok {
			g.AddEdge("desktop.badge-count", "text.number", RelHasPart, 0.9, nil)
		}
	}
	if _, ok := g.Get("desktop.window"); ok {
		g.AddEdge("desktop.window", "rel.stacked-on", RelLocated, 0.5, map[string]any{"optional": true, "note": "a window may lie exactly on another window of its program: the pixels cannot tell"})
	}
	// Revealing what is behind: the top window is dragged aside; the next one
	// shows where the first one was.
	if _, ok := g.Get("act.reveal"); ok {
		g.AddEdge("act.reveal", "act.drag", RelMeans, 0.7, map[string]any{"scope": "desktop.window", "target": "desktop.window-header", "note": "drag the top window aside: a window exactly behind it shows"})
		if _, ok := g.Get("desktop.window"); ok {
			g.AddEdge("act.reveal", "desktop.window", RelExpect, 0.7, map[string]any{"after": []string{"act.reveal"}, "spatial": "rel.stacked-on", "minMs": 200, "maxMs": 3000, "note": "another window of the program at the place the top one left"})
		}
	}

	// ---- Natural functions (what a thing serves as though not made for it) --
	natural := []struct{ id, name, alias, desc string }{
		{"nat.flat-weight", "a flat heavy object", "flat heavy object,paperweight,press something down,prop something up", "something flat and heavy: it presses papers, holds a door, props a window"},
		{"nat.throwable", "something to throw", "be thrown,throwing,throw it", "any object of a hand's size can be thrown"},
		{"nat.surface", "a surface to put things on", "surface,put something on it,stand something on", "a flat top on which other things can stand"},
		{"nat.space-heater", "a space heater", "space heater,warm the room,heat", "a running computer warms the room"},
	}
	for _, n := range natural {
		add(n.id, n.name, n.desc, KindAbstract, "function", splitAliases(n.alias)...)
	}

	// ---- Things: what they are for, can do, hold inside, and also serve as --
	type thing struct {
		id, purpose, state string
		natural            []string
	}
	things := []thing{
		{"app.calculator", "fn.compute", "calc.state", []string{"nat.flat-weight", "nat.throwable", "nat.surface"}},
		{"desktop.terminal", "fn.run-command", "terminal.state", nil},
		{"desktop.text-editor", "fn.edit-text", "editor.state", nil},
		{"desktop.file-manager", "fn.organize-files", "fm.state", nil},
		{"desktop.web-browser", "fn.browse-web", "browser.state", nil},
		{"de.panel-clock", "fn.show-time", "", nil},
		{"app.word-processor", "fn.compose-document", "editor.state", nil},
		{"app.spreadsheet", "fn.compute-tables", "editor.state", nil},
		{"app.image-editor", "fn.edit-image", "editor.state", nil},
		{"computer", "fn.run-command", "", []string{"nat.space-heater", "nat.flat-weight", "nat.surface"}},
	}
	for _, t := range things {
		if _, ok := g.Get(t.id); !ok {
			continue
		}
		if _, ok := g.Get(t.purpose); ok {
			// The purpose names how long the thing takes to do it: its state
			// (the result) is not there in an instant.
			var minMs, maxMs float64
			for _, d := range durations {
				if d.id == t.purpose {
					minMs, maxMs = d.min, d.max
				}
			}
			g.AddEdge(t.id, t.purpose, RelDesignedFor, 0.95, map[string]any{"stateChange": "inner", "minMs": minMs, "maxMs": maxMs, "note": "made for this; its inner state changes in that time"})
			// Capabilities of the purpose are capabilities of the thing.
			for _, cp := range g.Out(t.purpose, RelHasPart) {
				g.AddEdge(t.id, cp.To, RelCan, 0.9, nil)
			}
		}
		if t.state != "" {
			if _, ok := g.Get(t.state); ok {
				g.AddEdge(t.id, t.state, RelHasState, 0.9, map[string]any{"note": "an inner structure: many parts and connections that change"})
			}
		}
		for _, n := range t.natural {
			if _, ok := g.Get(n); ok {
				g.AddEdge(t.id, n, RelServesAs, 0.6, map[string]any{"note": "not what it was made for; it serves anyway"})
			}
		}
	}
	// Media players: whatever plays media is made for it and holds a player's state.
	for _, id := range []string{"app.vlc", "app.mpv", "media.player", "app.music-player", "app.video-player"} {
		if _, ok := g.Get(id); ok {
			g.AddEdge(id, "fn.play-media", RelDesignedFor, 0.95, map[string]any{"stateChange": "inner", "minMs": 100, "maxMs": 3000, "note": "made for this; playback starts in that time"})
			g.AddEdge(id, "player.state", RelHasState, 0.9, nil)
		}
	}
	// What the state's parts show after the thing's keys: the display of a
	// calculator changes when a digit is pressed; a terminal's shown text
	// changes when a command runs.
	if _, ok := g.Get("app.calculator"); ok {
		g.AddEdge("app.calculator", "calc.display", RelExpect, 0.85, map[string]any{"after": []string{"act.key", "act.type", "act.click"}, "spatial": "content-changed", "minMs": 80, "maxMs": 800, "note": "a key changes what the calculator shows (the inner state's visible part)"})
		g.AddEdge("app.calculator", "calc.state", RelExpect, 0.7, map[string]any{"after": []string{"act.key", "act.type"}, "spatial": "content-changed", "minMs": 80, "maxMs": 800, "note": "the state changed: shown by the display"})
	}
	if _, ok := g.Get("desktop.terminal"); ok {
		g.AddEdge("desktop.terminal", "terminal.state", RelExpect, 0.75, map[string]any{"after": []string{"act.type", "act.key"}, "spatial": "content-changed", "minMs": 200, "maxMs": 8000, "note": "a command changes the terminal: its output, its directory, what runs"})
	}
	if _, ok := g.Get("desktop.text-editor"); ok {
		g.AddEdge("desktop.text-editor", "editor.document", RelExpect, 0.85, map[string]any{"after": []string{"act.type"}, "spatial": "content-changed", "minMs": 30, "maxMs": 500, "note": "typed text appears in the document"})
	}
	if _, ok := g.Get("desktop.file-manager"); ok {
		g.AddEdge("desktop.file-manager", "fm.location", RelExpect, 0.8, map[string]any{"after": []string{"act.double-click", "act.click"}, "spatial": "content-changed", "minMs": 150, "maxMs": 2500, "note": "a folder opened: the file manager shows another folder"})
	}
}

// splitAliases splits a comma-separated alias list.
func splitAliases(list string) []string {
	var out []string
	for _, a := range strings.FieldsFunc(list, func(r rune) bool { return r == ',' }) {
		if a = strings.TrimSpace(a); a != "" {
			out = append(out, a)
		}
	}
	return out
}
