package conceptspace

import "testing"

// The file manager is in the concept space in depth: its window and layout,
// its everyday functions and how each is done, its context menu and dialogs,
// the file system it is connected to, and what Thunar and the other file
// managers have of their own.
func TestFileManagerConcepts(t *testing.T) {
	g := SeedGraph()
	for _, id := range []string{
		"fm.window", "fm.menu-bar", "fm.toolbar", "fm.path-bar", "fm.location-entry",
		"fm.sidebar", "fm.file-area", "fm.file-row", "fm.column-header", "fm.status-bar",
		"fm.search-field", "fm.trash", "fm.home-folder", "fm.downloads", "fm.mounts",
		"fm.entry.open", "fm.entry.copy", "fm.entry.paste", "fm.entry.delete", "fm.entry.rename",
		"fm.entry.properties", "fm.entry.new-folder", "fm.entry.open-in-terminal", "fm.entry.copy-path",
		"fm.entry.compress", "fm.entry.extract", "fm.entry.empty-trash", "fm.entry.restore",
		"fm.bulk-rename", "fm.preferences", "fm.inline-rename", "fm.properties-dialog",
		"fn.browse-files", "fn.open-file", "fn.create-folder", "fn.rename-file", "fn.delete-file",
		"fn.copy-file", "fn.move-file", "fn.paste-file", "fn.search-files", "fn.sort-files",
		"fn.change-view", "fn.toggle-hidden", "fn.open-in-terminal", "fn.show-properties",
		"fn.compress-files", "fn.extract-archive", "fn.bookmark-folder", "fn.empty-trash",
		"fn.mount-drive", "fn.restore-from-trash",
		"fs.path", "fs.mount-point", "fs.mount-table", "os.inode", "os.block-device", "os.partition",
		"fs.ext4", "fs.btrfs", "fs.ntfs", "fs.fat", "fs.mime-type", "fs.default-application",
		"fs.trash-directory", "fs.removable-media", "fs.network-share", "dir.root", "dir.home",
		"app.thunar", "app.nautilus", "app.dolphin", "app.nemo", "app.caja", "app.pcmanfm",
	} {
		if _, ok := g.Get(id); !ok {
			t.Errorf("concept %q missing", id)
		}
	}
	has := func(from, rel, to string) bool {
		for _, e := range g.Out(from, rel) {
			if e.To == to {
				return true
			}
		}
		return false
	}
	for _, w := range []struct{ from, rel, to string }{
		{"fm.window", RelIsA, CWindow},
		{"desktop.file-manager", RelShows, "fm.window"},
		{"fm.window", RelHasPart, "fm.toolbar"},
		{"fm.window", RelHasPart, "fm.path-bar"},
		{"fm.window", RelHasPart, "fm.sidebar"},
		{"fm.window", RelHasPart, "fm.file-area"},
		{"fm.window", RelHasPart, "fm.status-bar"},
		{"fm.toolbar", RelLocated, "rel.top"},
		{"fm.sidebar", RelLocated, "rel.left"},
		{"fm.status-bar", RelLocated, "rel.bottom"},
		{"fm.file-area", RelShows, "file"},
		{"fm.sidebar", RelHasPart, "fm.home-folder"},
		{"fm.sidebar", RelHasPart, "fm.trash"},
		{"fm.home-folder", RelIsA, "folder"},
		{"fm.file-row", RelAffords, "act.double-click"},
		{"fm.column-header", RelCauses, "fm.sort-order"},
		{"fm.entry.new-folder", RelCauses, "act.create"},
		{"fm.entry.rename", RelCauses, "act.rename"},
		{"fm.entry.delete", RelCauses, "act.delete"},
		{"fm.entry.copy", RelCauses, "act.copy"},
		{"fm.entry.properties", RelCauses, "act.properties"},
		{"fm.entry.open-in-terminal", RelCauses, "fm.open-in-terminal"},
		{"fn.create-folder", RelIsA, "fn.organize-files"},
		{"fn.rename-file", RelIsA, "fn.organize-files"},
		{"fn.create-folder", RelMeans, "act.key"},
		{"fn.rename-file", RelMeans, "act.key"},
		{"fn.delete-file", RelMeans, "act.key"},
		{"fn.search-files", RelMeans, "act.key"},
		{"fn.toggle-hidden", RelMeans, "act.key"},
		{"fn.browse-files", RelMeans, "act.double-click"},
		{"fn.open-file", RelMeans, "act.double-click"},
		{"file", RelHasPart, "fm.file-name"},
		{"file", RelHasPart, "fm.file-size"},
		{"file", RelHasPart, "fm.permissions"},
		{"file", RelUses, "file-system"},
		{"folder", RelHasPart, "file"},
		{"os.partition", RelIsA, "os.block-device"},
		{"fs.mount-point", RelIsA, "folder"},
		{"act.mount", RelCauses, "fs.mount-point"},
		{"act.unmount", RelCauses, "fs.mount-point"},
		{"os.block-device", RelHasPart, "os.partition"},
		{"fs.path", RelRequires, "dir.root"},
		{"os.inode", RelRepresents, "file"},
		{"os.inode", RelHasPart, "os.permission"},
		{"fs.trash-directory", RelRepresents, "fm.trash"},
		{"fs.mime-type", RelRepresents, "fm.file-type"},
		{"fs.removable-media", RelIsA, "os.block-device"},
		{"dir.home", RelRepresents, "fm.home-folder"},
		{"fs.mime-type", RelRequires, "fs.default-application"},
		{"app.thunar", RelIs, "desktop.file-manager"},
		{"app.thunar", RelShows, "fm.bulk-rename"},
		{"app.thunar", RelShows, "fm.open-in-terminal"},
		{"app.thunar", RelExcludes, "fm.tab"},
		{"app.dolphin", RelShows, "fm.dual-pane"},
		{"app.nautilus", RelShows, "fm.tab-bar"},
	} {
		if !has(w.from, w.rel, w.to) {
			t.Errorf("missing edge %s -%s-> %s", w.from, w.rel, w.to)
		}
	}
	// The key of a how-to way is carried in the edge's parameters.
	keyOf := func(goal string) string {
		for _, e := range g.Out(goal, RelMeans) {
			if k := e.MetaString("key"); k != "" {
				return k
			}
		}
		return ""
	}
	for goal, key := range map[string]string{
		"fn.create-folder": "ctrl+shift+n", "fn.rename-file": "f2", "fn.delete-file": "delete",
		"fn.search-files": "ctrl+f", "fn.toggle-hidden": "ctrl+h",
	} {
		if got := keyOf(goal); got != key {
			t.Errorf("%s key = %q, want %q", goal, got, key)
		}
	}
	// The commonest functions are the most probable.
	common := []string{"fn.browse-files", "fn.open-file", "fn.create-folder", "fn.rename-file"}
	rare := []string{"fn.change-permissions", "fn.restore-from-trash", "fn.bookmark-folder"}
	for _, c := range common {
		cc, _ := g.Get(c)
		for _, r := range rare {
			rr, _ := g.Get(r)
			if cc.Attributes["frequency"].(float64) <= rr.Attributes["frequency"].(float64) {
				t.Errorf("%s should be commoner than %s", c, r)
			}
		}
	}
	// Requests naming the program or the job resolve as they should.
	for _, c := range []struct{ text, concept, action string }{
		{"open thunar", "app.thunar", "act.open"},
		{"open the trash", "fm.trash", "act.open"},
		{"open the files", "desktop.file-manager", "act.open"},
		{"open file manager", "desktop.file-manager", "act.open"},
	} {
		res := ResolveLocal(g, c.text)
		if res == nil || res.ConceptID != c.concept || res.ActionID != c.action {
			t.Errorf("%q → %+v, want %s/%s", c.text, res, c.concept, c.action)
		}
	}
}
