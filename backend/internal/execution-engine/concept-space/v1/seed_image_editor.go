package conceptspace

// Image editing knowledge: what an image editor (GIMP) is made of and how
// its everyday jobs are done — a new image (the canvas one draws on) with
// Ctrl+N / File > New, the toolbox and its rectangle select tool (R), and
// dragging a rectangle on the canvas.

// seedImageEditor adds the image editor's concepts and ways to the graph.
func seedImageEditor(g *Graph) {
	add := func(id, name, desc, kind string, opts ...conceptOpt) {
		if _, ok := g.Get(id); ok {
			return
		}
		c := &Concept{ID: id, Name: name, Description: desc, Kind: kind}
		for _, o := range opts {
			o(c)
		}
		g.AddConcept(c)
	}
	e := g.AddEdge

	// The image document an image editor works on: the canvas a new image
	// opens ("create new canvas" is a new image, not a wallpaper setting).
	add("media.image-document", "image document", "an image open in an image editor: the canvas drawing is done on", KindSoftware,
		aliases("image document", "new image", "new canvas", "image canvas", "drawing canvas", "canvas"), taskable(), probes("pixel.letters"))
	add("gimp.toolbox", "toolbox", "the image editor's box of tools", KindDesktop,
		aliases("gimp toolbox", "image editor toolbox", "toolbox", "tools box"), taskable())
	add("gimp.tool.rectangle-select", "rectangle select tool", "the tool that marks a rectangular part of the image", KindDesktop,
		aliases("rectangle select tool", "rectangle selection tool", "rectangular selection tool", "rectangle select", "rect select", "rectangle tool"), taskable())

	// "rectangle" is a geometric form one asks to draw: its own word names it
	// as the object of "draw a rectangle".
	if c, ok := g.Get("geo.rectangle"); ok && !containsString(c.Aliases, "rectangle") {
		c.Aliases = append(c.Aliases, "rectangle", "rect")
	}

	// The drawing action: a shape is drawn in an image editor by picking the
	// shape's tool and dragging it out on the canvas.
	add("act.draw", "draw", "make marks or a shape on a canvas", KindAction,
		aliases("draw", "paint", "sketch"), prior(0.5), fpr(0.5))

	e("media.image-document", "file.image", RelIsA, 0.85, nil)
	e("media.image-document", "desktop.window", RelExpect, 0.75, map[string]any{
		"after": []string{"act.create", "act.open"}, "minMs": 200, "maxMs": 8000,
		"note": "a new image opens as a window of its own (GIMP: Untitled)"})
	e("media.image-document", "act.create", RelAffords, 0.9, nil)
	e("media.image-document", "act.open", RelAffords, 0.85, nil)
	e("media.image-document", "act.draw", RelAffords, 0.85, nil)
	e("desktop.image-viewer", "media.image-document", RelShows, 0.7, nil)

	// GIMP is made for images: its window shows the image document, its
	// toolbox holds the tools, and its own window is titled after the image
	// ("Untitled-1 (imported) - GIMP").
	e("app.gimp", "media.image-document", RelShows, 0.85, nil)
	e("app.gimp", "gimp.toolbox", RelHasPart, 0.9, map[string]any{"note": "GIMP's tools live in its toolbox and in its Tools menu"})
	e("app.gimp", "act.create", RelAffords, 0.85, nil)
	e("app.gimp", "act.select", RelAffords, 0.8, nil)
	e("app.gimp", "act.draw", RelAffords, 0.8, nil)
	e("gimp.toolbox", "gimp.tool.rectangle-select", RelHasPart, 0.85, nil)
	e("gimp.tool.rectangle-select", "act.select", RelAffords, 0.85, nil)
	e("gimp.tool.rectangle-select", "act.click", RelAffords, 0.8, nil)
	e("gimp.tool.rectangle-select", "geo.rectangle", RelRepresents, 0.7, map[string]any{"note": "the tool marks a rectangle"})

	// Ways. A new image is Ctrl+N (File > New) in GIMP; the rectangle select
	// tool is R (or its toolbox button); the rectangle is dragged out on the
	// canvas.
	e("act.create", "act.key", RelMeans, 0.85, map[string]any{
		"scope": "media.image-document", "key": "ctrl+n", "requires": "app.gimp",
		"note": "GIMP: Ctrl+N (File > New) opens a new image — the new canvas"})
	e("act.create", "act.click", RelMeans, 0.7, map[string]any{
		"scope": "media.image-document", "target": "gimp.new-image-menu", "requires": "app.gimp",
		"note": "GIMP: File > New"})
	e("act.select", "act.key", RelMeans, 0.8, map[string]any{
		"scope": "gimp.tool.rectangle-select", "key": "r", "requires": "app.gimp",
		"note": "GIMP: R picks the rectangle select tool"})
	e("act.select", "act.click", RelMeans, 0.7, map[string]any{
		"scope": "gimp.tool.rectangle-select", "target": "gimp.tool.rectangle-select", "requires": "app.gimp"})
	e("act.draw", "act.key", RelMeans, 0.75, map[string]any{
		"scope": "geo.rectangle", "key": "r", "requires": "app.gimp", "tool": "rectangle select tool",
		"note": "GIMP: R is the rectangle select tool; the rectangle is dragged out on the canvas"})
	e("act.draw", "act.drag", RelMeans, 0.8, map[string]any{
		"scope": "geo.rectangle", "requires": "app.gimp",
		"note": "GIMP: drag on the canvas to draw the rectangle"})

	// A menu entry of GIMP's File menu ("New…"), named for the image it makes.
	add("gimp.new-image-menu", "New", "the image editor's File > New entry", KindDesktop,
		aliases("new image menu", "file new", "new entry"), passive())
	e("gimp.new-image-menu", "media.image-document", RelExpect, 0.8, map[string]any{"after": []string{"act.click"}, "minMs": 200, "maxMs": 4000})
	e("gimp.new-image-menu", "act.click", RelAffords, 0.9, nil)
}
