package conceptspace

import "testing"

// An open menu hanging from the panel's Applications button covers the button
// in its bounding box. "open a terminal" with the menu open searched the menu
// for an entry named terminal and clicked the Applications button itself (a
// label the letters prober read there), which opened the menu again — reported
// as "the terminal submenu opened". A menu entry lies inside the menu; the
// panel button above it does not.
func TestInsideMenuIgnoresPanelButtonAboveTheMenu(t *testing.T) {
	menu := Rect{X0: 12, Y0: 12, X1: 805, Y1: 541}
	button := Rect{X0: 19, Y0: 4, X1: 112, Y1: 22} // on the 27px panel, above the menu
	if insideMenu([]Rect{menu}, button) {
		t.Fatal("the applications panel button was taken for an entry of the menu below it")
	}
	entry := Rect{X0: 40, Y0: 80, X1: 300, Y1: 104}
	if !insideMenu([]Rect{menu}, entry) {
		t.Fatal("a menu entry inside the menu was not recognized as one")
	}
	if !insideMenu([]Rect{menu}, Rect{X0: 13, Y0: 13, X1: 200, Y1: 40}) {
		t.Fatal("an entry at the menu's edge was not recognized as one")
	}
}
