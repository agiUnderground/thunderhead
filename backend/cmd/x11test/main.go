// x11test prints the window-manager snapshot the engine reads (debugging).
//
//	go run ./cmd/x11test -xdisplay :2
package main

import (
	"flag"
	"fmt"
	"os"
	"strings"
	"time"

	"useless-agent/internal/config"
	conceptspace "useless-agent/internal/execution-engine/concept-space/v1"
	"useless-agent/internal/xconn"

	"github.com/BurntSushi/xgb"
	"github.com/BurntSushi/xgb/xproto"
)

func main() {
	xd := flag.String("xdisplay", ":2", "X display")
	flag.Parse()
	_ = os.Setenv("DISPLAY", *xd)
	*config.Display = *xd
	// Detail: why a window is skipped.
	conn, _ := xconn.Shared(*xd)
	setup := xproto.Setup(conn)
	screen := setup.DefaultScreen(conn)
	tree, _ := xproto.QueryTree(conn, screen.Root).Reply()
	for _, win := range tree.Children {
		attrs, err := xproto.GetWindowAttributes(conn, win).Reply()
		if err != nil {
			fmt.Printf("  0x%x: attributes: %v\n", win, err)
			continue
		}
		geom, gerr := xproto.GetGeometry(conn, xproto.Drawable(win)).Reply()
		tr, terr := xproto.TranslateCoordinates(conn, win, screen.Root, 0, 0).Reply()
		name, nerr := xproto.GetAtomName(conn, xproto.Atom(0)).Reply()
		_ = name
		_ = nerr
		fmt.Printf("  0x%x: map=%d iconic=%v geom=%v/%v translate=%v/%v\n", win, attrs.MapState, false, geom, gerr, tr, terr)
	}
	for i := 0; i < 2; i++ {
		snap, err := conceptspace.X11Snapshot(*xd)
		if err != nil {
			fmt.Println("snapshot:", err)
			return
		}
		n := strings.Count(snap, `"id"`)
		fmt.Printf("snapshot %d: %d windows, popup listed: %v\n", i, n, strings.Contains(snap, "185"))
		if i == 0 {
			// open the applications menu like the engine does, then snapshot again
			_ = os.Setenv("DISPLAY", *xd)
		}
		time.Sleep(300 * time.Millisecond)
	}
	// A fresh, unshared connection: does it see what the shared one misses?
	freshConn, _ := xgb.NewConn()
	freshScreen := xproto.Setup(freshConn).DefaultScreen(freshConn)
	freshTree, _ := xproto.QueryTree(freshConn, freshScreen.Root).Reply()
	fresh := 0
	for _, win := range freshTree.Children {
		if attrs, err := xproto.GetWindowAttributes(freshConn, win).Reply(); err == nil && attrs.MapState == xproto.MapStateViewable {
			fresh++
		}
	}
	fmt.Printf("fresh connection: %d root children, %d viewable\n", len(freshTree.Children), fresh)
	freshConn.Close()
}
