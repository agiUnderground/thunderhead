package conceptspace

import "strings"

// seedFileManager adds the file manager to the concept space in depth: what a
// file manager window is made of and where each part sits, what the things a
// person does with it are (browse, open, create, rename, copy, move, delete,
// search, sort, change view, bookmarks, properties, open in terminal,
// compress, mount), how the file manager is connected to the file system it
// shows (paths, folders, files, mounts, devices, permissions, trash, mime
// types, default applications) and what the file managers of the common Linux
// desktops (Thunar, Nautilus, Dolphin, Nemo, Caja, PCManFM) have of their own.
//
// The existing fm.* vocabulary from the bulk seeds is named, not connected;
// this seed gives those concepts their kinds, parts, positions, affordances,
// means and outcomes.
func seedFileManager(g *Graph) {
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
	// part declares a visual part of a whole and where in the whole it sits
	// (a rel.* concept and the whole it belongs to).
	part := func(whole, child, loc string, p float64) {
		e(whole, child, RelHasPart, p, map[string]any{"optional": true})
		if loc != "" {
			e(child, loc, RelLocated, p, map[string]any{"of": whole})
		}
	}
	// afford says what a control takes and what it brings about.
	afford := func(control, action string, p float64) {
		e(control, action, RelAffords, p, nil)
	}
	// means records a way to reach a goal: the primitive, where it is for,
	// and the parameters that make the way work.
	means := func(goal, primitive string, p float64, scope string, meta map[string]any) {
		m := map[string]any{}
		for k, v := range meta {
			m[k] = v
		}
		if scope != "" {
			m["scope"] = scope
		}
		e(goal, primitive, RelMeans, p, m)
	}
	// loc places a concept inside another one (a static fact, not a part).
	loc := func(child, relation, whole string, p float64) {
		e(child, relation, RelLocated, p, map[string]any{"of": whole})
	}

	// ==========================================================================
	// 1. The file manager window and its layout
	// ==========================================================================

	addc("fm.window", "file manager window", "the window of a file manager: its menus and toolbar on top, the places on the left, the files in the middle and the status bar below", KindDesktop)
	e("fm.window", CWindow, RelIsA, 0.95, nil)
	e("desktop.file-manager", "fm.window", RelShows, 0.95, nil)
	e("fm.window", "desktop.file-manager", RelLocated, 0.8, map[string]any{"of": "desktop.file-manager"})
	e("fm.window", "fm.working-area", RelHasPart, 0.9, map[string]any{"optional": true})
	e("fm.window", "fm.menu-bar", RelHasPart, 0.75, map[string]any{"optional": true})
	e("fm.window", "fm.toolbar", RelHasPart, 0.9, map[string]any{"optional": true})
	e("fm.window", "fm.path-bar", RelHasPart, 0.9, map[string]any{"optional": true})
	e("fm.window", "fm.sidebar", RelHasPart, 0.8, map[string]any{"optional": true})
	e("fm.window", "fm.status-bar", RelHasPart, 0.8, map[string]any{"optional": true})
	e("fm.window", "fm.search-field", RelHasPart, 0.4, map[string]any{"optional": true})
	e("fm.window", "fm.view-mode", RelHasPart, 0.6, map[string]any{"optional": true})
	e("fm.window", "fm.sort-menu", RelHasPart, 0.5, map[string]any{"optional": true})
	e("fm.window", "fm.zoom-level", RelHasPart, 0.4, map[string]any{"optional": true})

	addc("fm.menu-bar", "file manager menu bar", "the menu bar of a file manager: File, Edit, View, Go, Bookmarks, Help", KindDesktop)
	e("fm.menu-bar", "ui.menu-bar", RelIsA, 0.95, nil)
	part("fm.window", "fm.menu-bar", "rel.top", 0.75)
	addc("fm.toolbar", "file manager toolbar", "the row of buttons under the menu bar: back, forward, up, home, refresh, the location bar, search, view mode, sort", KindDesktop)
	e("fm.toolbar", "desktop.toolbar", RelIsA, 0.95, nil)
	part("fm.window", "fm.toolbar", "rel.top", 0.9)
	for _, b := range []struct{ id, name, desc, alias string }{
		{"fm.back-button", "back button", "go back to the folder shown before", "back button of the file manager,go back arrow"},
		{"fm.forward-button", "forward button", "go forward again after going back", "forward button of the file manager,go forward arrow"},
		{"fm.up-button", "up button", "go to the parent folder", "up button,parent folder button,go up arrow"},
		{"fm.home-button", "home button", "go to the home folder", "home button of the file manager"},
		{"fm.refresh-button", "refresh button", "read the folder again from disk", "refresh button of the file manager,reload folder button"},
	} {
		addc(b.id, b.name, "a file manager toolbar button: "+b.desc, KindDesktop, aliases(b.alias))
		e(b.id, "desktop.button", RelIsA, 0.95, nil)
		afford(b.id, "act.click", 0.95)
		e("fm.toolbar", b.id, RelHasPart, 0.9, map[string]any{"optional": true})
	}

	addc("fm.location-toggle", "location bar toggle", "the button (or Ctrl+L) that switches between the breadcrumb path bar and a field where a path is typed", KindDesktop,
		aliases("location bar toggle", "edit location button", "location selector"))
	e("fm.location-toggle", "desktop.button", RelIsA, 0.85, nil)
	afford("fm.location-toggle", "act.click", 0.9)
	e("fm.location-toggle", "act.key", RelMeans, 0.9, map[string]any{"key": "ctrl+l", "scope": "desktop.file-manager", "note": "Ctrl+L opens the location entry"})
	e("fm.location-toggle", "fm.location-entry", RelExpect, 0.85, map[string]any{"after": []string{"act.key", "act.click"}, "minMs": 50, "maxMs": 1500})

	addc("fm.path-segment", "path segment", "one breadcrumb of the path bar: the folder it names; clicking it opens that folder", KindDesktop,
		aliases("breadcrumb", "path crumb", "folder crumb"))
	e("fm.path-segment", CLabel, RelIsA, 0.9, nil)
	afford("fm.path-segment", "act.click", 0.95)
	e("fm.path-segment", "folder", RelRepresents, 0.9, nil)
	e("fm.path-bar", "fm.path-segment", RelHasPart, 0.9, map[string]any{"optional": true, "count": -1})
	e("fm.path-bar", "desktop.address-bar", RelIsA, 0.9, nil)
	e("fm.path-bar", "fm.breadcrumb-dropdown", RelHasPart, 0.5, map[string]any{"optional": true})
	e("fm.breadcrumb-dropdown", "desktop.dropdown", RelIsA, 0.85, nil)
	afford("fm.breadcrumb-dropdown", "act.click", 0.9)
	e("fm.path-bar", "folder", RelShows, 0.9, nil)
	afford("fm.path-bar", "act.click", 0.85)

	addc("fm.sidebar", "file manager sidebar", "the pane at the left of a file manager that lists the places: Home, Documents, Downloads, Trash, drives", KindDesktop,
		aliases("file manager sidebar", "sidebar of the file manager"))
	e("fm.sidebar", "desktop.sidebar", RelIsA, 0.95, nil)
	afford("fm.sidebar", "act.click", 0.9)
	e("fm.sidebar", "folder", RelShows, 0.85, nil)
	addc("fm.tab-bar", "file manager tab bar", "the row of tabs at the top of a file manager that has tabs, one per open folder", KindDesktop,
		aliases("file manager tab bar", "folder tabs"))
	e("fm.tab-bar", "desktop.toolbar", RelIsA, 0.85, nil)

	addc("fm.places-section", "places section", "a titled group of the sidebar: Places, Bookmarks, Devices, Network", KindDesktop,
		aliases("sidebar section", "places group"))
	e("fm.places-section", CLabel, RelIsA, 0.85, nil)
	e("fm.places", "fm.places-section", RelHasPart, 0.6, map[string]any{"optional": true, "count": -1})
	e("fm.places", "desktop.sidebar", RelIsA, 0.9, nil)
	e("fm.places", "fm.sidebar", RelIsA, 0.95, nil)
	part("fm.window", "fm.sidebar", "rel.left", 0.8)

	// The places the sidebar lists, in the order they usually appear.
	places := []struct{ id, name, alias string }{
		{"fm.home-folder", "Home", "home,home folder,my home"},
		{"fm.recent-files", "Recent", "recent,recent files,recently used"},
		{"fm.documents", "Documents", "documents"},
		{"fm.downloads", "Downloads", "downloads"},
		{"fm.music", "Music", "music folder"},
		{"fm.pictures", "Pictures", "pictures folder"},
		{"fm.videos", "Videos", "videos folder"},
		{"fm.trash", "Trash", "trash,trash bin,rubbish bin,recycle bin"},
		{"fm.mounts", "Mounted drives", "mounts,mounted drives,devices,removable drives"},
		{"fm.network-places", "Network", "network places,network,other locations,network shares"},
		{"fm.bookmarks", "Bookmarks", "bookmarks,bookmarked folders,shortcuts"},
	}
	for i, pl := range places {
		c := addc(pl.id, pl.name, "a place listed in the file manager's sidebar: "+pl.name, KindDesktop)
		_ = c
		e(pl.id, "folder", RelIsA, 0.85, nil)
		afford(pl.id, "act.click", 0.95)
		e("fm.sidebar", pl.id, RelHasPart, 0.6, map[string]any{"optional": true})
		// reading order down the sidebar
		if i > 0 {
			e(pl.id, "rel.below", RelLocated, 0.6, map[string]any{"of": places[i-1].id})
		}
	}
	e("fm.trash", "place.trash", RelIsA, 0.95, nil)
	e("fm.trash", "act.delete", RelAffords, 0.8, nil)

	addc("fm.file-area", "file area", "the main area of a file manager where the folder's files are shown", KindDesktop, aliases("file area", "file view area"))
	e("fm.file-area", "desktop.window-content", RelIsA, 0.95, nil)
	part("fm.window", "fm.file-area", "rel.center", 0.95)
	e("fm.file-area", "file", RelShows, 0.95, nil)
	e("fm.file-area", "folder", RelShows, 0.9, nil)
	afford("fm.file-area", "act.right-click", 0.95)
	afford("fm.file-area", "act.click", 0.85)
	afford("fm.file-area", "act.drag", 0.8)
	afford("fm.file-area", "act.select-all", 0.85)
	e("fm.file-area", "desktop.context-menu", RelExpect, 0.85, map[string]any{"after": []string{"act.right-click"}, "minMs": 80, "maxMs": 1500, "spatial": "rel.near"})
	// The views of the file area.
	for _, v := range []struct{ id, name, alias string }{
		{"fm.details-view", "details view", "detailed list view,details view,list view"},
		{"fm.file-grid", "icon view", "icon view,grid view,icons view"},
		{"fm.compact-view", "compact view", "compact view"},
		{"fm.item-view", "item view", "item view"},
	} {
		addc(v.id, v.name, "a way the file area shows the folder: "+v.name, KindDesktop, aliases(v.alias))
		e(v.id, "desktop.list", RelIsA, 0.85, nil)
		e("fm.file-area", v.id, RelHasPart, 0.5, map[string]any{"optional": true})
	}
	e("fm.details-view", "fm.column-header", RelHasPart, 0.9, map[string]any{"optional": true})
	e("fm.details-view", "fm.file-row", RelHasPart, 0.9, map[string]any{"optional": true, "count": -1})
	e("fm.file-grid", "fm.file-row", RelHasPart, 0.7, map[string]any{"optional": true, "count": -1})
	e("fm.file-grid", "fm.folder-icon", RelHasPart, 0.6, map[string]any{"optional": true, "count": -1})
	e("fm.file-pane", "fm.file-area", RelIsA, 0.9, nil)
	e("fm.folder-view", "fm.file-area", RelIsA, 0.9, nil)
	e("fm.content-pane", "fm.file-area", RelIsA, 0.9, nil)
	loc("fm.file-area", "rel.center", "fm.window", 0.9)
	loc("fm.sidebar", "rel.left", "fm.window", 0.8)
	loc("fm.status-bar", "rel.bottom", "fm.window", 0.9)
	loc("fm.menu-bar", "rel.top", "fm.window", 0.9)
	loc("fm.toolbar", "rel.top", "fm.window", 0.85)
	loc("fm.path-bar", "rel.top", "fm.window", 0.85)
	loc("fm.search-field", "rel.top-right", "fm.window", 0.4)

	// Columns of the details view.
	for _, col := range []struct{ id, name, alias string }{
		{"fm.column-name", "Name column", "name column"},
		{"fm.column-size", "Size column", "size column"},
		{"fm.column-type", "Type column", "type column"},
		{"fm.column-modified", "Modified column", "modified column,date column"},
	} {
		addc(col.id, col.name, "a column of the file manager's details view: "+col.name, KindDesktop, aliases(col.alias))
		e(col.id, "fm.column-header", RelIsA, 0.9, nil)
		e("fm.column-header", col.id, RelHasPart, 0.5, map[string]any{"optional": true})
		afford(col.id, "act.click", 0.9)
		e(col.id, "fm.sort-by-name", RelCauses, 0.5, nil)
	}
	e("fm.column-header", "desktop.label", RelIsA, 0.9, nil)
	e("fm.column-header", "act.click", RelAffords, 0.9, nil)
	e("fm.column-header", "fm.sort-order", RelCauses, 0.85, nil)
	e("fm.sort-order", "act.click", RelAffords, 0.85, nil)
	for _, sb := range []struct{ id, name, alias string }{
		{"fm.sort-by-name", "sort by name", "sort by name,sort name"},
		{"fm.sort-by-size", "sort by size", "sort by size"},
		{"fm.sort-by-date", "sort by date", "sort by date,sort by modification date"},
	} {
		addc(sb.id, sb.name, "a sorting of the file manager's list: "+sb.name, KindDesktop, aliases(sb.alias))
		e(sb.id, "fm.sort-order", RelIsA, 0.8, nil)
		e(sb.id, "desktop.menu-entry", RelIsA, 0.7, nil)
	}
	e("fm.ascending", "fm.sort-order", RelIsA, 0.85, nil)
	e("fm.descending", "fm.sort-order", RelIsA, 0.85, nil)
	e("fm.sort-menu", "desktop.dropdown", RelIsA, 0.9, nil)
	afford("fm.sort-menu", "act.click", 0.9)
	e("fm.sort-menu", "fm.sort-by-name", RelHasPart, 0.4, map[string]any{"optional": true})
	e("fm.sort-menu", "fm.sort-by-size", RelHasPart, 0.4, map[string]any{"optional": true})
	e("fm.sort-menu", "fm.sort-by-date", RelHasPart, 0.4, map[string]any{"optional": true})
	e("fm.sort-menu", "fm.ascending", RelHasPart, 0.4, map[string]any{"optional": true})
	e("fm.sort-menu", "fm.descending", RelHasPart, 0.4, map[string]any{"optional": true})

	// The view-mode control: icon / list / compact / tree.
	e("fm.view-mode", "desktop.button", RelIsA, 0.9, nil)
	afford("fm.view-mode", "act.click", 0.9)
	e("fm.view-mode", "fm.details-view", RelCauses, 0.8, nil)
	e("fm.view-mode", "fm.file-grid", RelCauses, 0.8, nil)
	e("fm.view-mode", "fm.compact-view", RelCauses, 0.5, nil)
	e("fm.view-toggle", "fm.view-mode", RelIsA, 0.9, nil)
	e("fm.view-menu", "desktop.menu", RelIsA, 0.85, nil)
	e("fm.view-mode", "fm.view-menu", RelExpect, 0.75, map[string]any{"after": []string{"act.click"}, "minMs": 80, "maxMs": 1500, "spatial": "rel.near"})
	e("fm.zoom-level", "desktop.slider", RelIsA, 0.85, nil)
	afford("fm.zoom-level", "act.drag", 0.85)
	e("fm.zoom-level", "fm.folder-icon", RelCauses, 0.5, nil)
	e("fm.zoom-level", "fm.icon-caption", RelCauses, 0.5, nil)

	// The status bar: how many items are shown and how much space is free.
	e("fm.status-bar", "desktop.status-bar", RelIsA, 0.95, nil)
	e("fm.status-bar", "text", RelShows, 0.85, nil)
	e("fm.status-bar", "fm.disk-usage", RelShows, 0.7, nil)
	e("fm.disk-usage", "file-system", RelRequires, 0.9, map[string]any{"optional": true})

	// Hidden files: a toggle, a shortcut, and what a hidden file is.
	e("fm.hidden-files-toggle", "ui.toggle-button", RelIsA, 0.9, nil)
	afford("fm.hidden-files-toggle", "act.click", 0.9)
	e("fm.hidden-files-toggle", "fm.hidden-file", RelCauses, 0.85, nil)
	e("fm.show-hidden-files", "fm.hidden-files-toggle", RelIsA, 0.85, nil)
	e("fm.show-hidden-files", "act.key", RelMeans, 0.85, map[string]any{"key": "ctrl+h", "scope": "desktop.file-manager", "note": "Ctrl+H shows or hides hidden files"})
	e("fm.hidden-file", "file", RelIsA, 0.95, nil)
	e("fm.hidden-folder", "folder", RelIsA, 0.95, nil)
	e("fm.hidden-file", "file.config", RelIsA, 0.5, nil)

	// Selection: a click, Ctrl+click, drag a rectangle, select all, invert.
	e("fm.selection", "state.selected", RelIsA, 0.9, nil)
	e("fm.selection", "fm.file-row", RelHasPart, 0.8, map[string]any{"optional": true, "count": -1})
	e("fm.rubber-band", "fm.selection", RelCauses, 0.85, nil)
	e("fm.rubber-band", "act.drag", RelAffords, 0.7, nil)
	e("fm.invert-selection", "fm.selection", RelCauses, 0.9, nil)
	e("fm.select-by-pattern", "fm.selection", RelCauses, 0.9, nil)
	e("fm.invert-selection", "act.key", RelMeans, 0.6, map[string]any{"key": "ctrl+i", "scope": "desktop.file-manager"})

	// Drag and drop inside the file manager: a file row carried to a folder.
	e("fm.file-row", "act.drag", RelAffords, 0.85, nil)
	e("fm.file-row", "act.drag", RelMeans, 0.85, map[string]any{"scope": "file", "note": "a file is moved or copied by dragging it onto a folder"})
	e("fm.drop-target", "folder", RelIsA, 0.85, nil)
	e("fm.drop-target", "fm.move-here", RelCauses, 0.8, nil)
	e("fm.drop-target", "fm.copy-here", RelCauses, 0.6, nil)
	e("folder", "fm.drop-target", RelIsA, 0.6, nil)

	// ==========================================================================
	// 2. What the file manager is for: the things people do with it
	// ==========================================================================

	// The functions, most common first (their Prior is how often they are
	// what a person opened the file manager to do).
	type fnDef struct {
		id, name, alias, desc string
		prior, freq           float64
		means                 []struct {
			prim, scope, key, target, note string
			p                              float64
		}
	}
	fns := []fnDef{
		{"fn.browse-files", "browsing folders", "browse files,browse folders,navigate files,open a folder,go to folder,go to a folder", "going from folder to folder and seeing what is in them", 0.95, 1.0, []struct {
			prim, scope, key, target, note string
			p                              float64
		}{
			{"act.double-click", "folder", "", "", "a folder is opened by double-clicking it", 0.9},
			{"act.key", "desktop.file-manager", "alt+left", "", "Alt+Left goes back", 0.8},
			{"act.key", "desktop.file-manager", "alt+right", "", "Alt+Right goes forward", 0.75},
			{"act.key", "desktop.file-manager", "alt+up", "", "Alt+Up goes to the parent folder", 0.75},
			{"act.key", "desktop.file-manager", "alt+home", "", "Alt+Home goes to the home folder", 0.7},
			{"act.type", "desktop.file-manager", "ctrl+l", "fm.location-entry", "Ctrl+L, type the path, Enter", 0.8},
		}},
		{"fn.open-file", "opening files", "open file,open files,open document,view file", "opening a file in the program made for its type", 0.9, 0.95, []struct {
			prim, scope, key, target, note string
			p                              float64
		}{
			{"act.double-click", "file", "", "fm.file-row", "a file is opened by double-clicking it", 0.95},
			{"act.key", "file", "return", "", "Enter opens the selected file", 0.7},
		}},
		{"fn.create-folder", "creating folders", "create folder,new folder,make a folder,add folder,create a directory,mkdir", "making a new folder in the folder shown", 0.85, 0.9, []struct {
			prim, scope, key, target, note string
			p                              float64
		}{
			{"act.key", "desktop.file-manager", "ctrl+shift+n", "", "Ctrl+Shift+N opens the new-folder name field", 0.75},
			{"act.click", "desktop.file-manager", "", "fm.new-folder-button", "the New Folder button", 0.7},
		}},
		{"fn.rename-file", "renaming files", "rename,rename file,change name,give another name", "giving a file or folder another name in place", 0.75, 0.85, []struct {
			prim, scope, key, target, note string
			p                              float64
		}{
			{"act.key", "file", "f2", "", "F2 renames the selected item in place", 0.9},
		}},
		{"fn.delete-file", "deleting files", "delete,delete file,remove file,move to trash,throw away", "moving a file to the trash (or deleting it for good)", 0.75, 0.8, []struct {
			prim, scope, key, target, note string
			p                              float64
		}{
			{"act.key", "file", "delete", "", "Delete moves the selection to the trash", 0.9},
		}},
		{"fn.copy-file", "copying files", "copy,copy file,copy files,duplicate", "putting a copy of a file on the clipboard", 0.7, 0.8, []struct {
			prim, scope, key, target, note string
			p                              float64
		}{
			{"act.key", "file", "ctrl+c", "", "Ctrl+C copies the selection", 0.9},
		}},
		{"fn.move-file", "moving files", "move file,move files,cut and paste,relocate file", "moving a file to another folder", 0.65, 0.75, []struct {
			prim, scope, key, target, note string
			p                              float64
		}{
			{"act.key", "file", "ctrl+x", "", "Ctrl+X cuts the selection, Ctrl+V pastes it elsewhere", 0.85},
		}},
		{"fn.paste-file", "pasting files", "paste paste file,paste here", "putting what was copied or cut into the folder shown", 0.65, 0.7, []struct {
			prim, scope, key, target, note string
			p                              float64
		}{
			{"act.key", "desktop.file-manager", "ctrl+v", "", "Ctrl+V pastes into the folder shown", 0.9},
		}},
		{"fn.search-files", "searching files", "search files,find file,find files,search in folder,look for a file", "finding a file by its name inside the folder (or below it)", 0.7, 0.75, []struct {
			prim, scope, key, target, note string
			p                              float64
		}{
			{"act.key", "desktop.file-manager", "ctrl+f", "", "Ctrl+F opens the search field", 0.85},
			{"act.click", "desktop.file-manager", "", "fm.search-button", "the magnifier button opens search", 0.8},
		}},
		{"fn.sort-files", "sorting files", "sort,sort files,sort by name,sort by size,sort by date,order files", "ordering the list by name, size, type or date", 0.6, 0.65, []struct {
			prim, scope, key, target, note string
			p                              float64
		}{
			{"act.click", "desktop.file-manager", "", "fm.column-header", "click a column header to sort by it", 0.9},
		}},
		{"fn.change-view", "changing the view", "change view,view mode,icon view,list view,details view,grid view", "showing the folder as icons, a detailed list or compact", 0.55, 0.6, []struct {
			prim, scope, key, target, note string
			p                              float64
		}{
			{"act.click", "desktop.file-manager", "", "fm.view-mode", "the view-mode button", 0.85},
		}},
		{"fn.toggle-hidden", "showing hidden files", "show hidden files,hidden files,show dotfiles,dotfiles", "showing the files and folders whose name starts with a dot", 0.5, 0.55, []struct {
			prim, scope, key, target, note string
			p                              float64
		}{
			{"act.key", "desktop.file-manager", "ctrl+h", "", "Ctrl+H shows or hides hidden files", 0.9},
			{"act.click", "desktop.file-manager", "", "fm.hidden-files-toggle", "the hidden-files toggle", 0.75},
		}},
		{"fn.open-in-terminal", "opening a terminal in a folder", "open terminal here,open in terminal,terminal in folder", "opening a terminal whose working directory is the folder shown", 0.45, 0.5, []struct {
			prim, scope, key, target, note string
			p                              float64
		}{
			{"act.click", "desktop.file-manager", "", "fm.open-in-terminal", "the context menu's Open in Terminal", 0.85},
		}},
		{"fn.show-properties", "showing file properties", "properties,file properties,permissions,owner,size of file", "showing a file's size, type, permissions, owner and dates", 0.45, 0.5, []struct {
			prim, scope, key, target, note string
			p                              float64
		}{
			{"act.key", "file", "alt+return", "", "Alt+Return opens the properties dialog", 0.85},
		}},
		{"fn.copy-path", "copying a path", "copy path,copy location,copy file path", "copying the path of the folder or file", 0.4, 0.45, []struct {
			prim, scope, key, target, note string
			p                              float64
		}{
			{"act.click", "desktop.file-manager", "", "fm.copy-path", "the context menu's Copy Path", 0.85},
		}},
		{"fn.compress-files", "compressing files", "compress,zip,make archive,create archive", "packing files into an archive", 0.35, 0.4, []struct {
			prim, scope, key, target, note string
			p                              float64
		}{
			{"act.click", "desktop.file-manager", "", "fm.compress", "the context menu's Compress", 0.85},
		}},
		{"fn.extract-archive", "extracting archives", "extract,unzip,extract here,unpack", "unpacking an archive into the folder", 0.35, 0.4, []struct {
			prim, scope, key, target, note string
			p                              float64
		}{
			{"act.click", "desktop.file-manager", "", "fm.extract-here", "the context menu's Extract Here", 0.85},
		}},
		{"fn.bookmark-folder", "bookmarking folders", "bookmark folder,add bookmark,bookmark this folder,save folder", "adding the folder shown to the sidebar's bookmarks", 0.3, 0.35, []struct {
			prim, scope, key, target, note string
			p                              float64
		}{
			{"act.key", "desktop.file-manager", "ctrl+d", "", "Ctrl+D bookmarks the folder shown", 0.85},
		}},
		{"fn.empty-trash", "emptying the trash", "empty trash,empty the trash,delete all trash,clear trash", "deleting everything that is in the trash", 0.3, 0.35, []struct {
			prim, scope, key, target, note string
			p                              float64
		}{
			{"act.click", "desktop.file-manager", "", "fm.empty-trash-confirmation", "Empty Trash asks for confirmation first", 0.8},
		}},
		{"fn.mount-drive", "mounting drives", "mount,mount drive,mount usb,open drive", "making a drive's file system available at a mount point", 0.35, 0.4, []struct {
			prim, scope, key, target, note string
			p                              float64
		}{
			{"act.click", "desktop.file-manager", "", "fm.mounts", "the sidebar's Mounted drives / Devices", 0.8},
		}},
		{"fn.unmount-drive", "unmounting drives", "unmount,eject,safely remove,safely remove drive", "taking a drive out of use before it is unplugged", 0.3, 0.35, []struct {
			prim, scope, key, target, note string
			p                              float64
		}{
			{"act.click", "desktop.file-manager", "", "fm.mounts", "the eject button next to the drive in the sidebar", 0.8},
		}},
		{"fn.open-with", "opening with another program", "open with,open with another program,open with other application,choose application", "opening a file in a program chosen by name", 0.4, 0.45, []struct {
			prim, scope, key, target, note string
			p                              float64
		}{
			{"act.click", "file", "", "fm.open-with", "the context menu's Open With", 0.85},
		}},
		{"fn.preview-file", "previewing files", "preview,preview file,quick look,look at file", "seeing a file's content beside the list without opening it", 0.3, 0.35, []struct {
			prim, scope, key, target, note string
			p                              float64
		}{
			{"act.click", "desktop.file-manager", "", "fm.preview", "the preview pane", 0.8},
		}},
		{"fn.select-files", "selecting files", "select files,select multiple,select all,select by pattern", "marking files for the next action", 0.4, 0.45, []struct {
			prim, scope, key, target, note string
			p                              float64
		}{
			{"act.key", "desktop.file-manager", "ctrl+a", "", "Ctrl+A selects everything in the folder", 0.9},
		}},
		{"fn.new-tab", "opening another tab", "new tab,open new tab,another folder in a tab", "opening another folder in a new tab of the file manager", 0.3, 0.35, []struct {
			prim, scope, key, target, note string
			p                              float64
		}{
			{"act.key", "desktop.file-manager", "ctrl+t", "", "Ctrl+T opens another tab (Nautilus, Dolphin, Nemo, Caja, PCManFM — Thunar has no tabs)", 0.8},
		}},
		{"fn.change-permissions", "changing permissions", "permissions,chmod,make executable,change permissions,file permissions", "changing who may read, write or run a file", 0.25, 0.3, []struct {
			prim, scope, key, target, note string
			p                              float64
		}{
			{"act.click", "file", "", "fm.permissions-tab", "the Properties dialog's Permissions tab", 0.8},
		}},
		{"fn.restore-from-trash", "restoring from the trash", "restore,restore file,restore from trash,undelete,put back", "putting a file from the trash back where it was", 0.25, 0.3, []struct {
			prim, scope, key, target, note string
			p                              float64
		}{
			{"act.click", "desktop.file-manager", "", "fm.restore", "the trashed file's context menu: Restore", 0.85},
		}},
	}
	for _, f := range fns {
		addc(f.id, f.name, "a thing a person does with a file manager: "+f.desc, KindAbstract,
			aliases(f.alias), attr("frequency", f.freq))
		e(f.id, "fn.organize-files", RelIsA, 0.95, nil)
		e("desktop.file-manager", f.id, RelCan, f.freq, nil)
		e("desktop.file-manager", f.id, RelDesignedFor, 0.5, nil)
		for _, w := range f.means {
			meta := map[string]any{}
			if w.key != "" {
				meta["key"] = w.key
			}
			if w.target != "" {
				meta["target"] = w.target
			}
			if w.note != "" {
				meta["note"] = w.note
			}
			// The ways that open a dialog say which dialog they expect: it
			// is never an interruption to dismiss (interrupt.go), and the way
			// goes on to fill it in and confirm it.
			switch {
			case f.id == "fn.rename-file":
				meta["expect"], meta["expectGroup"] = "fm.rename-dialog", "dialog"
			case f.id == "fn.delete-file":
				meta["expect"], meta["expectGroup"] = "fm.delete-confirmation", "dialog"
			case f.id == "fn.create-folder":
				meta["expect"], meta["expectGroup"] = "fm.create-folder-dialog", "dialog"
			}
			means(f.id, w.prim, w.p, w.scope, meta)
		}
	}

	// The commonest functions of a file manager, named the way a person says them.
	e("fn.organize-files", "fn.browse-files", RelHasPart, 0.95, map[string]any{"note": "the commonest thing a file manager is for"})
	e("fn.organize-files", "fn.open-file", RelHasPart, 0.9, nil)
	e("fn.organize-files", "fn.create-folder", RelHasPart, 0.8, nil)
	e("fn.organize-files", "fn.rename-file", RelHasPart, 0.75, nil)
	e("fn.organize-files", "fn.delete-file", RelHasPart, 0.75, nil)
	e("fn.organize-files", "fn.copy-file", RelHasPart, 0.7, nil)
	e("fn.organize-files", "fn.move-file", RelHasPart, 0.65, nil)
	e("fn.organize-files", "fn.search-files", RelHasPart, 0.65, nil)
	e("fn.navigate-folders", "fn.browse-files", RelHasPart, 0.9, nil)

	// ==========================================================================
	// 3. Context menu entries, dialogs and what each action brings about
	// ==========================================================================

	entries := []struct {
		id, name, alias, desc string
	}{
		{"fm.entry.open", "Open", "open entry", "opens the file with the program made for its type"},
		{"fm.entry.open-with", "Open With", "open with entry,open with other application entry", "picks the program to open the file with"},
		{"fm.entry.cut", "Cut", "cut entry", "takes the selection for moving"},
		{"fm.entry.copy", "Copy", "copy entry", "puts a copy of the selection on the clipboard"},
		{"fm.entry.paste", "Paste", "paste entry", "puts what is on the clipboard into the folder"},
		{"fm.entry.delete", "Move to Trash", "move to trash entry,delete entry,trash entry", "moves the selection to the trash"},
		{"fm.entry.delete-permanently", "Delete Permanently", "delete permanently entry,shift delete entry", "deletes the selection for good"},
		{"fm.entry.rename", "Rename", "rename entry", "renames the selection in place"},
		{"fm.entry.properties", "Properties", "properties entry", "opens the properties dialog of the file"},
		{"fm.entry.new-folder", "New Folder", "new folder entry,create new folder entry", "creates a folder in the folder shown"},
		{"fm.entry.new-file", "New Empty File", "new file entry,empty file entry,create file entry", "creates an empty file in the folder shown"},
		{"fm.entry.compress", "Compress", "compress entry,create archive entry", "packs the selection into an archive"},
		{"fm.entry.extract", "Extract Here", "extract here entry,extract to entry", "unpacks an archive into the folder shown"},
		{"fm.entry.copy-path", "Copy Path", "copy path entry,copy location entry", "puts the file's path on the clipboard"},
		{"fm.entry.open-in-terminal", "Open in Terminal", "open in terminal entry", "opens a terminal in the folder shown"},
		{"fm.entry.open-containing-folder", "Open Containing Folder", "open containing folder entry", "opens the folder that holds the file"},
		{"fm.entry.send-to", "Send To", "send to entry", "offers destinations (a drive, an archive, mail)"},
		{"fm.entry.open-as-root", "Open as Root", "open as root entry,open as administrator entry", "opens the folder in a file manager with root rights"},
		{"fm.entry.paste-into-folder", "Paste Into Folder", "paste into folder entry", "pastes the clipboard into the folder"},
		{"fm.entry.empty-trash", "Empty Trash", "empty trash entry", "deletes everything in the trash (asks first)"},
		{"fm.entry.restore", "Restore", "restore entry,put back entry", "puts a trashed file back where it was"},
	}
	for _, en := range entries {
		addc(en.id, en.name, "an entry of the file manager's context menu: "+en.desc, KindDesktop, passive(), aliases(en.alias))
		e(en.id, "desktop.menu-entry", RelIsA, 0.9, nil)
		e(en.id, "desktop.context-menu", RelLocated, 0.8, map[string]any{"of": "desktop.context-menu"})
		e("desktop.context-menu", en.id, RelHasPart, 0.35, map[string]any{"optional": true})
	}
	// What each entry does.
	e("fm.entry.open", "act.open", RelCauses, 0.95, nil)
	e("fm.entry.open-with", "fm.open-with", RelCauses, 0.95, nil)
	e("fm.entry.cut", "act.cut", RelCauses, 0.95, nil)
	e("fm.entry.copy", "act.copy", RelCauses, 0.95, nil)
	e("fm.entry.paste", "act.paste", RelCauses, 0.95, nil)
	e("fm.entry.delete", "act.delete", RelCauses, 0.95, nil)
	e("fm.entry.delete-permanently", "act.delete", RelCauses, 0.95, nil)
	e("fm.entry.rename", "act.rename", RelCauses, 0.95, nil)
	e("fm.entry.properties", "act.properties", RelCauses, 0.95, nil)
	e("fm.entry.new-folder", "act.create", RelCauses, 0.95, nil)
	e("fm.entry.new-file", "act.create", RelCauses, 0.9, nil)
	e("fm.entry.compress", "fm.compress", RelCauses, 0.95, nil)
	e("fm.entry.extract", "fm.extract-here", RelCauses, 0.95, nil)
	e("fm.entry.copy-path", "fm.copy-path", RelCauses, 0.95, nil)
	e("fm.entry.open-in-terminal", "fm.open-in-terminal", RelCauses, 0.95, nil)
	e("fm.entry.open-containing-folder", "fm.open-containing-folder", RelCauses, 0.95, nil)
	e("fm.entry.send-to", "fm.send-to", RelCauses, 0.9, nil)
	e("fm.entry.open-as-root", "fm.open-as-root", RelCauses, 0.9, nil)
	e("fm.entry.empty-trash", "fm.empty-trash-confirmation", RelCauses, 0.9, nil)
	e("fm.entry.restore", "fm.restore", RelCauses, 0.95, nil)
	// The dialogs the entries open.
	e("fm.entry.new-folder", "fm.create-folder-dialog", RelCauses, 0.5, map[string]any{"note": "some file managers ask for the name in a dialog; others type it in place"})
	e("fm.entry.rename", "fm.inline-rename", RelCauses, 0.8, nil)
	e("fm.entry.properties", "fm.properties-dialog", RelCauses, 0.95, nil)
	e("fm.entry.empty-trash", "fm.empty-trash-confirmation", RelCauses, 0.9, nil)
	e("fm.create-folder-dialog", "desktop.dialog", RelIsA, 0.95, nil)
	// The rename dialog (Thunar asks for the new name in a dialog titled
	// Rename "name") and the delete confirmation (Thunar: Attention — Are you
	// sure that you want to delete "name"?). Unlike the inline rename field,
	// these are windows of their own: the window manager lists them as
	// dialogs and they take the keyboard focus.
	addc("fm.rename-dialog", "rename dialog", "the file manager's dialog asking for a new name: Thunar's Rename \"name\" window with an entry holding the old name and Rename / Cancel buttons", KindDesktop,
		aliases("rename dialog", "rename file dialog", "rename folder dialog"))
	e("fm.rename-dialog", "desktop.dialog", RelIsA, 0.95, nil)
	e("fm.rename-dialog", "fm.rename-field", RelHasPart, 0.9, map[string]any{"optional": true})
	e("fm.rename-dialog", "desktop.entry.ok", RelHasPart, 0.8, map[string]any{"optional": true})
	e("fm.rename-dialog", "desktop.entry.cancel", RelHasPart, 0.8, map[string]any{"optional": true})
	e("act.rename", "fm.rename-dialog", RelCauses, 0.7, nil)
	e("fm.entry.rename", "fm.rename-dialog", RelCauses, 0.5, map[string]any{"note": "some file managers rename in place (inline), others in a dialog"})
	addc("fm.delete-confirmation", "delete confirmation", "the file manager's dialog asking to confirm deleting a file: Thunar's Attention window (Are you sure that you want to permanently delete \"name\"?) with Cancel and Delete buttons", KindDesktop,
		aliases("delete confirmation", "delete dialog", "confirm delete", "trash confirmation"))
	e("fm.delete-confirmation", "desktop.dialog", RelIsA, 0.95, nil)
	e("fm.delete-confirmation", "desktop.entry.ok", RelHasPart, 0.8, map[string]any{"optional": true})
	e("fm.delete-confirmation", "desktop.entry.cancel", RelHasPart, 0.8, map[string]any{"optional": true})
	e("act.delete", "fm.delete-confirmation", RelCauses, 0.6, nil)
	e("fm.entry.delete", "fm.delete-confirmation", RelCauses, 0.6, nil)
	e("fm.entry.delete-permanently", "fm.delete-confirmation", RelCauses, 0.7, nil)
	e("fm.properties-dialog", "desktop.dialog", RelIsA, 0.95, nil)
	e("fm.empty-trash-confirmation", "desktop.dialog", RelIsA, 0.95, nil)
	e("fm.name-conflict", "desktop.dialog", RelIsA, 0.9, nil)
	e("fm.replace-dialog", "desktop.dialog", RelIsA, 0.9, nil)
	e("fm.merge-dialog", "desktop.dialog", RelIsA, 0.85, nil)
	e("fm.skip-dialog", "desktop.dialog", RelIsA, 0.8, nil)
	e("fm.open-location-dialog", "desktop.dialog", RelIsA, 0.9, nil)
	e("fm.properties-dialog", "fm.general-tab", RelHasPart, 0.8, map[string]any{"optional": true})
	e("fm.properties-dialog", "fm.permissions-tab", RelHasPart, 0.8, map[string]any{"optional": true})
	e("fm.properties-dialog", "fm.open-with-tab", RelHasPart, 0.6, map[string]any{"optional": true})
	e("fm.properties-dialog", "fm.share-tab", RelHasPart, 0.4, map[string]any{"optional": true})
	e("fm.file-properties", "file", RelIsA, 0.85, nil)
	e("fm.file-properties", "fm.properties-dialog", RelShows, 0.9, nil)
	e("fm.permissions", "file", RelRequires, 0.8, map[string]any{"optional": true})
	e("fm.owner", "file", RelRequires, 0.8, map[string]any{"optional": true})
	e("fm.file-size", "number", RelIsA, 0.8, nil)
	e("fm.file-size", "file", RelRequires, 0.8, map[string]any{"optional": true})
	e("fm.modification-date", "time.date", RelIsA, 0.8, nil)
	e("fm.file-type", "file", RelRequires, 0.8, map[string]any{"optional": true})
	e("fm.file-extension", "file", RelRequires, 0.85, map[string]any{"optional": true})
	e("fm.file-extension", "fm.file-type", RelCauses, 0.9, nil)
	e("fm.file-name", "file", RelRequires, 0.9, map[string]any{"optional": true})
	e("fm.file-icon", "file", RelRequires, 0.8, map[string]any{"optional": true})
	e("fm.folder-icon", "folder", RelRequires, 0.85, map[string]any{"optional": true})
	e("fm.icon-caption", "fm.file-name", RelShows, 0.9, nil)
	e("fm.symbolic-link", "file", RelIsA, 0.95, nil)
	e("fm.symbolic-link", "fm.symbolic-link-arrow", RelHasPart, 0.7, map[string]any{"optional": true})
	e("fm.read-only-file", "file", RelIsA, 0.9, nil)
	e("fm.executable-bit", "fm.permissions", RelHasPart, 0.8, map[string]any{"optional": true})
	e("fm.read-write-execute", "fm.permissions", RelIsA, 0.85, nil)
	e("fm.owner-group-others", "fm.permissions", RelIsA, 0.85, nil)

	// ==========================================================================
	// 4. Files, folders and the file system they live in
	// ==========================================================================

	// A file belongs to a folder, a folder to its parent, and everything to a
	// file system on a device, reachable through a path.
	e("folder", "file", RelShows, 0.9, nil)
	e("folder", "folder", RelShows, 0.8, nil)
	e("folder", "fm.parent-folder", RelHasPart, 0.5, map[string]any{"optional": true})
	// (A file sits in a folder: that is the folder's has-part above, not a
	// requirement added to "file" — a requirement that is never confirmed
	// would cost every file recognition.)
	e("file", "fm.file-name", RelHasPart, 0.95, map[string]any{"optional": true})
	e("file", "fm.file-size", RelHasPart, 0.9, map[string]any{"optional": true})
	e("file", "fm.file-type", RelHasPart, 0.9, map[string]any{"optional": true})
	e("file", "fm.modification-date", RelHasPart, 0.8, map[string]any{"optional": true})
	e("file", "fm.permissions", RelHasPart, 0.8, map[string]any{"optional": true})
	e("file", "fm.owner", RelHasPart, 0.7, map[string]any{"optional": true})
	e("file", "file-system", RelUses, 0.95, nil)
	e("folder", "file-system", RelUses, 0.95, nil)
	e("file", "fm.file-icon", RelShows, 0.85, nil)

	// The file system concepts. The Linux vocabulary already names the
	// devices, the mount verbs and the top-level directories (os.*, dir.*,
	// act.mount/act.unmount): this section connects the file manager to those
	// rather than naming them a second time.
	addc("fs.path", "file path", "the name of a place in the file system: slash-separated folders from the root (or from home)", KindAbstract,
		aliases("file path", "file system path"))
	e("fs.path", "information", RelIsA, 0.9, nil)
	e("fs.path", "fs.absolute-path", RelHasPart, 0.7, map[string]any{"optional": true})
	e("fs.path", "fs.relative-path", RelHasPart, 0.3, map[string]any{"optional": true})
	e("fs.path", "dir.root", RelRequires, 0.8, map[string]any{"optional": true})
	e("fs.path", "file", RelRepresents, 0.85, nil)
	e("fs.path", "folder", RelRepresents, 0.85, nil)
	e("fs.path", "fm.path-bar", RelShows, 0.9, nil)
	e("fs.path", "fm.location-entry", RelShows, 0.9, nil)
	e("fs.path", "net.url", RelIsA, 0.5, nil)
	addc("fs.absolute-path", "absolute path", "a path that starts at the root: /home/user/notes", KindAbstract, aliases("absolute path", "full path"))
	e("fs.absolute-path", "fs.path", RelIsA, 0.95, nil)
	e("fs.absolute-path", "dir.root", RelRequires, 0.9, map[string]any{"optional": true})
	addc("fs.relative-path", "relative path", "a path read from the folder shown: ./notes or ../photos", KindAbstract, aliases("relative path"))
	e("fs.relative-path", "fs.path", RelIsA, 0.95, nil)

	// The top-level directories the file manager browses, and where they are.
	for _, d := range []string{"dir.root", "dir.home", "dir.etc", "dir.usr", "dir.opt", "dir.tmp", "dir.var", "dir.proc", "dir.dev", "dir.media", "dir.mnt"} {
		e(d, "folder", RelIsA, 0.9, nil)
		e(d, "fs.path", RelCauses, 0.5, nil)
		e("file-system", d, RelHasPart, 0.3, map[string]any{"optional": true, "count": -1})
	}
	e("dir.root", "fm.root-folder", RelRepresents, 0.9, nil)
	e("dir.home", "fm.home-folder", RelRepresents, 0.9, nil)

	// Devices, partitions, file systems, mounts: a partition of a block device
	// is formatted with a file system, mounted at a mount point, listed in the
	// mount table, and its files are reached through a path.
	addc("fs.mount-point", "mount point", "the folder where a file system is attached to the tree (/mnt/usb, /media/name)", KindAbstract,
		aliases("mount point", "mountpoint", "mount directory"))
	e("fs.mount-point", "folder", RelIsA, 0.95, nil)
	e("fs.mount-point", "fs.mount-table", RelLocated, 0.6, map[string]any{"of": "fs.mount-table"})
	e("fs.mount-point", "file-system", RelShows, 0.95, nil)
	e("dir.media", "fs.mount-point", RelIsA, 0.7, nil)
	e("dir.mnt", "fs.mount-point", RelIsA, 0.8, nil)
	e("act.mount", "fs.mount-point", RelCauses, 0.95, nil)
	e("act.mount", "os.block-device", RelRequires, 0.9, map[string]any{"optional": true})
	e("act.mount", "os.partition", RelRequires, 0.8, map[string]any{"optional": true})
	e("act.unmount", "fs.mount-point", RelCauses, 0.9, nil)
	e("act.unmount", "hw.usb", RelRequires, 0.5, map[string]any{"optional": true})
	addc("fs.mount-table", "mount table", "the kernel's list of what is mounted where (/proc/mounts, the output of mount)", KindAbstract,
		aliases("mount table", "mount list", "mounted file systems"))
	e("fs.mount-table", "information", RelIsA, 0.9, nil)
	e("os.fstab", "fs.mount-table", RelRepresents, 0.8, nil)
	e("os.fstab", "file.config", RelIsA, 0.95, nil)

	e("os.partition", "os.block-device", RelIsA, 0.9, nil)
	e("os.block-device", "os.partition", RelHasPart, 0.8, map[string]any{"optional": true, "count": -1})
	e("os.inode", "file", RelRepresents, 0.9, nil)
	e("os.inode", "os.permission", RelHasPart, 0.8, map[string]any{"optional": true})
	e("os.inode", "fm.file-size", RelHasPart, 0.8, map[string]any{"optional": true})
	e("os.inode", "os.owner", RelHasPart, 0.8, map[string]any{"optional": true})
	e("os.inode", "fm.modification-date", RelHasPart, 0.8, map[string]any{"optional": true})
	e("os.disk", "fs.free-space", RelShows, 0.8, nil)
	e("fm.disk-usage", "os.disk", RelHasPart, 0.6, map[string]any{"optional": true})

	addc("fs.symlink-target", "symlink target", "the file a symbolic link points to", KindAbstract, aliases("symlink target", "link target"))
	e("fs.symlink-target", "file", RelIsA, 0.85, nil)
	e("fm.symbolic-link", "fs.symlink-target", RelRequires, 0.8, map[string]any{"optional": true})
	addc("fs.hardlink", "hard link", "another name for the same inode", KindAbstract, aliases("hard link", "hardlink"))
	e("fs.hardlink", "os.inode", RelRequires, 0.9, map[string]any{"optional": true})
	addc("fs.trash-directory", "trash directory", "where deleted files wait: ~/.local/share/Trash", KindAbstract, aliases("trash directory", "trash folder"))
	e("fs.trash-directory", "folder", RelIsA, 0.9, nil)
	e("fs.trash-directory", "fm.trash", RelRepresents, 0.9, nil)
	e("fs.trash-directory", "dir.home", RelLocated, 0.8, map[string]any{"of": "dir.home"})
	addc("fs.free-space", "free space", "how much room is left on a file system", KindAbstract, aliases("free space", "available space", "disk space left"))
	e("fs.free-space", "number", RelIsA, 0.85, nil)
	e("fs.free-space", "os.block-device", RelLocated, 0.6, map[string]any{"of": "os.block-device"})
	addc("fs.mime-type", "MIME type", "the kind of content a file holds, as the system names it (text/plain, image/png)", KindAbstract,
		aliases("mime type", "content type", "media type"))
	e("fs.mime-type", "information", RelIsA, 0.9, nil)
	e("fs.mime-type", "fm.file-type", RelRepresents, 0.85, nil)
	e("fs.mime-type", "fs.default-application", RelRequires, 0.8, map[string]any{"optional": true})
	addc("fs.default-application", "default application", "the program the system opens a MIME type with (xdg-open)", KindAbstract,
		aliases("default application", "default app", "default program", "associated application"))
	e("fs.default-application", "program", RelIsA, 0.85, nil)
	e("fs.default-application", "fs.mime-type", RelRequires, 0.85, map[string]any{"optional": true})
	e("fn.open-file", "fs.default-application", RelUses, 0.9, nil)
	addc("fs.desktop-entry", "desktop entry", "a .desktop file that tells the desktop a program's name, icon and command", KindAbstract,
		aliases("desktop entry file", ".desktop file", "application launcher file"))
	e("fs.desktop-entry", "file.desktop", RelIsA, 0.95, nil)
	e("fs.desktop-entry", "program", RelRepresents, 0.85, nil)
	addc("fs.removable-media", "removable media", "a USB stick, an SD card, an external drive or an optical disc", KindAbstract,
		aliases("removable media", "external drive", "sd card"))
	e("fs.removable-media", "os.block-device", RelIsA, 0.9, nil)
	e("fs.removable-media", "act.mount", RelRequires, 0.85, map[string]any{"optional": true})
	e("fs.removable-media", "fm.mounts", RelRepresents, 0.85, nil)
	addc("fs.network-share", "network share", "a folder on another computer reached over the network (SMB, NFS, SFTP)", KindAbstract,
		aliases("network share", "network drive", "smb share", "nfs share"))
	e("fs.network-share", "folder", RelIsA, 0.85, nil)
	e("fs.network-share", "fm.network-places", RelRepresents, 0.85, nil)
	e("fs.network-share", "net.connection", RelRequires, 0.9, map[string]any{"optional": true})

	// The file systems themselves (what a partition is formatted with).
	for _, fst := range []struct{ id, name, alias, desc string }{
		{"fs.ext4", "ext4", "ext4,ext3,ext2,fourth extended filesystem", "the common Linux file system"},
		{"fs.btrfs", "btrfs", "btrfs,b-tree file system", "a Linux file system with snapshots and subvolumes"},
		{"fs.xfs", "xfs", "xfs", "a fast Linux file system for large volumes"},
		{"fs.fat", "FAT32", "fat32,fat,vfat,msdos", "the simple file system of USB sticks and memory cards"},
		{"fs.exfat", "exFAT", "exfat", "a file system for USB sticks that holds files over 4 GB"},
		{"fs.ntfs", "NTFS", "ntfs", "the Windows file system"},
		{"fs.iso9660", "ISO 9660", "iso9660,iso file system,cd file system", "the file system of a CD or DVD image"},
		{"fs.tmpfs", "tmpfs", "tmpfs,ram disk,ramdisk", "a file system in memory"},
		{"fs.overlayfs", "overlayfs", "overlayfs,overlay,union file system", "layers of file systems joined into one (containers)"},
		{"fs.fuse", "FUSE", "fuse,filesystem in userspace", "a file system implemented by a program"},
	} {
		addc(fst.id, fst.name, "a file system: "+fst.desc, KindAbstract, aliases(fst.alias))
		e(fst.id, "information", RelIsA, 0.8, nil)
		e(fst.id, "os.partition", RelLocated, 0.7, map[string]any{"of": "os.partition"})
		e(fst.id, "fs.mount-point", RelCauses, 0.6, nil)
		e("file-system", fst.id, RelHasPart, 0.3, map[string]any{"optional": true})
	}

	// ==========================================================================
	// 5. The file managers of the common desktops and what they have of their own
	// ==========================================================================

	type fmApp struct {
		id, name, alias, desc                                          string
		hasTabs, hasSplit, hasTreeView, hasTerminalPane, hasBulkRename bool
		notes                                                          []string
	}
	apps := []fmApp{
		{"app.thunar", "Thunar", "thunar,xfce file manager", "Xfce's file manager: light, no tabs, path bar or location entry (Ctrl+L), Bulk Rename, Open in Terminal", false, false, false, false, true,
			[]string{"no tabs", "path bar toggle ctrl+l", "open in terminal", "bulk rename", "custom actions", "no toolbar icons by default"}},
		{"app.nautilus", "Nautilus", "nautilus,gnome files,files,gnome file manager", "GNOME Files: path bar with Ctrl+L, tabs, starred and other locations, grid or list view", true, false, false, false, false,
			[]string{"tabs", "starred", "other locations", "grid view", "list view", "connect to server"}},
		{"app.dolphin", "Dolphin", "dolphin,kde file manager", "KDE's file manager: split view (F3), terminal panel (F4), filter bar, places and information panels", true, true, false, true, false,
			[]string{"split view", "terminal panel", "filter bar", "information panel", "places panel"}},
		{"app.nemo", "Nemo", "nemo,cinnamon file manager", "Cinnamon's file manager: tabs, tree view (F8), Open as Root, Open in Terminal", true, false, true, false, false,
			[]string{"tabs", "tree view", "open as root", "open in terminal"}},
		{"app.caja", "Caja", "caja,mate file manager", "MATE's file manager: tabs, tree view, Open as Administrator", true, false, true, false, false,
			[]string{"tabs", "tree view", "open as administrator"}},
		{"app.pcmanfm", "PCManFM", "pcmanfm,lxde file manager,lxqt file manager", "LXDE/LXQt's file manager: tabs, light, path bar and location entry", true, false, false, false, false,
			[]string{"tabs", "path bar", "location entry"}},
	}
	addAlias := func(id string, more ...string) {
		c, ok := g.Get(id)
		if !ok {
			return
		}
		for _, a := range more {
			a = strings.ToLower(strings.TrimSpace(a))
			if a != "" && !containsString(c.Aliases, a) {
				c.Aliases = append(c.Aliases, a)
			}
		}
	}
	for _, a := range apps {
		addc(a.id, a.name, a.desc, KindSoftware)
		addAlias(a.id, strings.Split(a.alias, ",")...)
		// (Not an is-a and not "shows" of desktop.file-manager: a request naming
		// the job ("open the files", "rename the file") must stay the job, not
		// be handed to whichever program is installed; the app is a file
		// manager by a statement and runs its own command.)
		e(a.id, "desktop.file-manager", RelIs, 0.95, nil)
		e(a.id, "program", RelIsA, 0.95, nil)
		e(a.id, "fm.window", RelShows, 0.9, nil)
		e("desktop.file-manager", a.id, RelRepresents, 0.7, nil)
		if !a.hasTabs {
			e(a.id, "fm.tab", RelExcludes, 0.7, nil)
		} else {
			addc("fm.tab", "file manager tab", "one folder open in a tab of a file manager that has tabs", KindDesktop, aliases("file manager tab", "folder tab"))
			e("fm.tab", "desktop.tab", RelIsA, 0.95, nil)
			e("fm.tab", "folder", RelShows, 0.9, nil)
			e("fm.tab-bar", "fm.tab", RelHasPart, 0.9, map[string]any{"optional": true, "count": -1})
			e(a.id, "fm.tab", RelShows, 0.85, nil)
		}
		if a.hasSplit {
			e(a.id, "fm.dual-pane", RelShows, 0.9, nil)
			e(a.id, "fm.extra-pane", RelShows, 0.8, nil)
		}
		if a.hasTreeView {
			e(a.id, "ui.tree-view", RelShows, 0.8, nil)
			e(a.id, "fm.folder-view", RelShows, 0.85, nil)
		}
		if a.hasTerminalPane {
			e(a.id, "fm.open-in-terminal", RelShows, 0.85, nil)
		}
		if a.hasBulkRename {
			e(a.id, "fm.bulk-rename", RelShows, 0.9, nil)
		}
	}

	// Thunar's own concepts (the file manager the Xfce desktop ships).
	addc("fm.bulk-rename", "Bulk Rename", "Thunar's dialog that renames many files at once by a pattern", KindDesktop,
		aliases("bulk rename", "batch rename", "rename many files"))
	e("fm.bulk-rename", "desktop.dialog", RelIsA, 0.9, nil)
	e("fm.bulk-rename", "act.rename", RelCauses, 0.9, nil)
	addc("fm.custom-actions", "custom actions", "Thunar's user-defined right-click commands (Configure Custom Actions)", KindDesktop,
		aliases("custom actions", "configure custom actions"))
	e("fm.custom-actions", "desktop.menu-entry", RelIsA, 0.8, nil)
	e("fm.custom-actions", "command", RelShows, 0.9, nil)
	e("fm.open-in-terminal", "fm.custom-actions", RelIsA, 0.7, nil)
	addc("fm.preferences", "file manager preferences", "the file manager's preferences dialog: view, behaviour, advanced options", KindDesktop,
		aliases("file manager preferences", "preferences of the file manager", "thunar preferences"))
	e("fm.preferences", "desktop.dialog", RelIsA, 0.9, nil)
	e("app.thunar", "fm.preferences", RelShows, 0.9, nil)

	e("app.thunar", "fm.window", RelShows, 0.95, nil)
	e("app.thunar", "fm.bulk-rename", RelShows, 0.95, nil)
	e("app.thunar", "fm.custom-actions", RelShows, 0.9, nil)
	e("app.thunar", "fm.open-in-terminal", RelShows, 0.95, nil)
	e("app.thunar", "fm.path-bar", RelShows, 0.9, nil)
	e("app.thunar", "fm.location-entry", RelShows, 0.9, nil)
	e("app.thunar", "fm.details-view", RelShows, 0.9, nil)
	e("app.thunar", "fm.file-grid", RelShows, 0.9, nil)
	e("app.thunar", "fm.compact-view", RelShows, 0.9, nil)
	e("app.thunar", "fm.sidebar", RelShows, 0.9, nil)
	e("app.thunar", "fm.hidden-files-toggle", RelShows, 0.85, nil)
	e("app.thunar", "fm.zoom-level", RelShows, 0.85, nil)
	e("app.nautilus", "fm.tab-bar", RelShows, 0.9, nil)
	e("app.nautilus", "fm.file-grid", RelShows, 0.9, nil)
	e("app.nautilus", "fm.details-view", RelShows, 0.9, nil)
	e("app.dolphin", "fm.tab-bar", RelShows, 0.85, nil)
	e("app.dolphin", "fm.filter-bar", RelShows, 0.9, nil)
	e("app.dolphin", "fm.preview", RelShows, 0.85, nil)
	e("app.nemo", "fm.tab-bar", RelShows, 0.85, nil)
	e("app.caja", "fm.tab-bar", RelShows, 0.85, nil)
	e("app.pcmanfm", "fm.tab-bar", RelShows, 0.8, nil)

	// ==========================================================================
	// 6. How a file manager is used: outcomes the engine can verify
	// ==========================================================================

	// Opening a folder: the location shown changes, the list shows what is in it.
	e("fm.location", "folder", RelRepresents, 0.9, nil)
	e("fm.location", "fm.path-bar", RelShows, 0.9, nil)
	e("fm.file-area", "fm.location", RelShows, 0.9, nil)
	e("folder", "fm.location", RelCauses, 0.8, nil)
	e("fm.file-row", "folder", RelLocated, 0.6, map[string]any{"of": "fm.file-area"})

	// Creating, renaming, deleting: what each brings about to verify.
	e("fm.create-folder-dialog", "fm.folder-name-field", RelHasPart, 0.9, map[string]any{"optional": true})
	e("fm.folder-name-field", "desktop.text-field", RelIsA, 0.95, nil)
	afford("fm.folder-name-field", "act.type", 0.95)
	e("fm.create-folder-dialog", "desktop.entry.ok", RelHasPart, 0.8, map[string]any{"optional": true})
	e("fm.create-folder-dialog", "desktop.entry.cancel", RelHasPart, 0.8, map[string]any{"optional": true})
	e("fm.inline-rename", "fm.rename-field", RelHasPart, 0.9, map[string]any{"optional": true})
	e("fm.rename-field", "desktop.text-field", RelIsA, 0.95, nil)
	afford("fm.rename-field", "act.type", 0.95)
	e("fm.rename-field", "change", RelExpect, 0.8, map[string]any{"after": []string{"act.type"}, "spatial": "content-changed", "minMs": 50, "maxMs": 1500})
	e("fm.name-conflict", "fm.replace-dialog", RelIsA, 0.85, nil)

	// Folders show their files: the file list changes when the folder changes.
	e("fm.file-list", "change", RelExpect, 0.8, map[string]any{"after": []string{"act.click", "act.type", "act.key"}, "spatial": "content-changed", "minMs": 80, "maxMs": 2500})
	e("fm.file-grid", "change", RelExpect, 0.75, map[string]any{"after": []string{"act.click", "act.type", "act.key"}, "spatial": "content-changed", "minMs": 80, "maxMs": 2500})

	// The file manager's own command and its aliases to the program.
	e("desktop.file-manager", "fm.window", RelExpect, 0.85, map[string]any{"after": []string{"act.open"}, "minMs": 300, "maxMs": 5000})
	e("file", "fm.file-name", RelShows, 0.85, nil)

	// Ways that open a dialog expect that dialog: F2 opens the rename dialog,
	// Delete asks for confirmation, the new-folder key/button asks for the
	// name. It is expected — never an interruption to dismiss — and the way
	// fills it in, confirms it and verifies the result.
	expectMeans := func(goal, to, dlg string, only func(*Edge) bool) {
		for _, ed := range g.Out(goal, RelMeans) {
			if ed.To != to || (only != nil && !only(ed)) {
				continue
			}
			if ed.Meta == nil {
				ed.Meta = map[string]any{}
			}
			ed.Meta["expect"] = dlg
			ed.Meta["expectGroup"] = "dialog"
		}
	}
	keyIs := func(k string) func(*Edge) bool {
		return func(ed *Edge) bool { return strings.TrimPrefix(ed.MetaString("key"), "+") == k }
	}
	expectMeans("act.rename", "act.key", "fm.rename-dialog", keyIs("f2"))
	expectMeans("act.delete", "act.key", "fm.delete-confirmation", keyIs("delete"))
	expectMeans("act.create", "act.type", "fm.create-folder-dialog", keyIs("ctrl+shift+n"))
	expectMeans("act.create", "act.key", "fm.create-folder-dialog", keyIs("ctrl+shift+n"))
	expectMeans("act.create", "act.click", "fm.create-folder-dialog", func(ed *Edge) bool { return ed.MetaString("target") == "fm.new-folder-button" })
}
