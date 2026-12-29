package conceptspace

// seedLayers adds the vocabulary of stacked desktop surfaces: layers, complete
// and partial occlusion, visible fragments of a split object, overlays such as
// window menus and context menus, and browser-tab content replacement.
//
// The concepts are hidden from the terse on-screen summary (they are aspects of
// other things, not separate things to name), but they are taskable and
// recognized by the layer prober when requested.
func seedLayers(g *Graph) {
	add := func(id, name, desc string, aliases []string, probers []string) *Concept {
		c := &Concept{
			ID: id, Name: name, Description: desc, Kind: KindDesktop,
			Aliases: aliases, Prior: 0.5, FalsePositive: 0.3,
			Taskable: true, Hidden: true, Passive: true, Probers: probers,
		}
		return g.AddConcept(c)
	}
	e := g.AddEdge

	add("ui.layer", "layer",
		"one surface of the screen stack; which layer is in front decides what can be seen and clicked",
		[]string{"layer", "layers", "stack layer", "layer stack", "z-order layer", "surface layer"},
		[]string{"pixel.layers"})
	e("ui.layer", "information", RelIsA, 0.8, nil)
	e("ui.layer", "ui.stacking", RelHasPart, 0.9, map[string]any{"optional": true, "note": "the stacking order is the ordered list of layers"})

	add("ui.occluded", "occluded",
		"something else lies over it, wholly or in part, so it cannot be fully seen",
		[]string{"occluded", "covered by a layer", "hidden behind a window", "partly covered", "obscured by another layer"},
		[]string{"pixel.layers"})
	e("ui.occluded", "covered", RelIsA, 0.95, nil)
	e("ui.occluded", "occlusion", RelRequires, 0.9, map[string]any{"optional": true})

	add("ui.fully-occluded", "fully occluded",
		"another opaque layer covers the whole thing, so none of it is visible",
		[]string{"fully occluded", "completely covered", "totally hidden", "fully hidden", "completely obscured"},
		[]string{"pixel.layers"})
	e("ui.fully-occluded", "ui.occluded", RelIsA, 0.98, nil)

	add("ui.visible-fragment", "visible fragment",
		"one connected visible part of an object whose middle is covered by another layer",
		[]string{"visible fragment", "visible part", "visible piece", "exposed fragment", "remaining part", "split fragment"},
		[]string{"pixel.layers"})
	e("ui.visible-fragment", "visible", RelRequires, 0.95, map[string]any{"optional": true})
	e("ui.visible-fragment", "ui.layer", RelRequires, 0.8, map[string]any{"optional": true})
	e("ui.occluded", "ui.visible-fragment", RelHasPart, 0.85, map[string]any{"optional": true, "count": -1, "note": "a split occluded object is seen as two or more fragments"})

	add("ui.overlay", "overlay",
		"a surface drawn over another one: a menu over a window, a context menu over the desktop",
		[]string{"overlay", "overlaid panel", "surface over", "floating layer", "popup layer"},
		[]string{"pixel.layers"})
	e("ui.overlay", "ui.layer", RelIsA, 0.95, nil)
	e("ui.overlay", "occlusion", RelCauses, 0.85, map[string]any{"optional": true})

	add("ui.window-menu", "window menu",
		"a menu opened from a window's menu bar or title area; it lies over the window's working area",
		[]string{"window menu", "application menu", "menu bar dropdown", "dropdown menu of a window", "window dropdown"},
		[]string{"pixel.layers"})
	e("ui.window-menu", CMenu, RelIsA, 0.95, nil)
	e("ui.window-menu", "ui.overlay", RelIsA, 0.9, nil)
	e("desktop.window", "ui.window-menu", RelHasPart, 0.55, map[string]any{"optional": true})
	e("ui.window-menu", "desktop.window-content", RelCovers, 0.8, map[string]any{"optional": true, "note": "an open window menu covers part of the working area"})

	add("ui.tab-content", "tab content",
		"the working area of a window after a tab or page was selected; the chrome stays and almost all of the content changes",
		[]string{"tab content", "page content", "selected tab content", "replacement content", "content area after switching tabs"},
		[]string{"pixel.layers"})
	e("ui.tab-content", "desktop.window-content", RelIsA, 0.95, nil)
	e("desktop.tab", "ui.tab-content", RelCauses, 0.85, map[string]any{"optional": true, "note": "selecting a tab replaces the content the window shows"})
	e("ui.tab-content", "desktop.window-content", RelCovers, 0.9, map[string]any{"optional": true, "note": "the new tab content covers the previous content in the same working area"})

	// Menus and popups cover what lies below them.
	e(CMenu, "desktop.window-content", RelCovers, 0.7, map[string]any{"optional": true, "note": "a menu opened over a window covers its working area"})
	e("desktop.context-menu", CIcon, RelCovers, 0.65, map[string]any{"optional": true, "note": "a context menu can cover desktop icons"})
	e("desktop.context-menu", "desktop.window-content", RelCovers, 0.55, map[string]any{"optional": true})
	e("desktop.dialog", "ui.occluded", RelHasState, 0.5, map[string]any{"optional": true})
	e(CWindow, "ui.occluded", RelHasState, 0.6, map[string]any{"optional": true})
	e("ui.stacking", "ui.layer", RelHasPart, 0.95, map[string]any{"optional": true, "count": -1})

	// The layer prober also answers for window content, because a tab switch
	// is recognized by comparing the working area while the chrome stays.
	if c, ok := g.Get("desktop.window-content"); ok && !containsString(c.Probers, "pixel.layers") {
		c.Probers = append(c.Probers, "pixel.layers")
	}
	if c, ok := g.Get("ui.stacking"); ok && !containsString(c.Probers, "pixel.layers") {
		c.Probers = append(c.Probers, "pixel.layers")
	}
}
