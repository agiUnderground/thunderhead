package conceptspace

// seedTerminalPrograms marks the programs that run inside a terminal window
// (a TUI: vim, neovim, nano, htop, btop).
//
// Such a program has no window of its own: the window the window manager
// lists is the terminal's, which keeps the terminal's name ("Terminal - host:
// /dir", class Xfce4-terminal). Opening one therefore goes into a terminal
// (an idle one reused), and it is confirmed by the program's own screen read
// off that terminal — vim's "VIM - Vi IMproved" and its ~ frame, neovim's
// "NVIM v0.11.6" / "Nvim is open source", nano's "GNU nano", htop's header —
// never by a window titled after the program. The seeded "expect a window"
// edge is replaced with one on the terminal's content for the same reason.
//
// Neovim's distribution package is named neovim while its binary is nvim:
// the package manager's way names the package, not the command.
func seedTerminalPrograms(g *Graph) {
	e := g.AddEdge
	for _, id := range []string{"app.vim", "app.neovim", "app.nano", "app.htop", "app.btop"} {
		c, ok := g.Get(id)
		if !ok {
			continue
		}
		if c.Attributes == nil {
			c.Attributes = map[string]any{}
		}
		c.Attributes["terminal"] = true
		if g.IsA(id, "program") {
			// The window that appears is the terminal's, not the program's.
			g.RemoveEdge(id, "desktop.window", RelExpect)
			e(id, "terminal.content", RelExpect, 0.8, map[string]any{
				"after": []string{"act.open"}, "minMs": 300, "maxMs": 8000,
				"note": "the program's screen is shown inside a terminal window (no window of its own)",
			})
		}
	}
	// Neovim's package is neovim; the binary it installs is nvim.
	e("app.neovim", "command", RelDoneBy, 0.3, map[string]any{
		"action": "act.install",
		"cmd":    "{installer} install -y neovim",
		"note":   "Neovim's distribution package is named neovim (its binary is nvim)",
	})
	// htop is its own program (a TUI process viewer), not a GUI system
	// monitor under another name.
	for _, id := range []string{"app.system-monitor"} {
		if c, ok := g.Get(id); ok {
			keep := c.Aliases[:0]
			for _, a := range c.Aliases {
				if a == "htop" || a == "btop" {
					continue
				}
				keep = append(keep, a)
			}
			c.Aliases = keep
		}
	}
}
