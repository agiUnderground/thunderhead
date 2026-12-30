package mouse

import (
	"encoding/json"
	"log"
	"net/http"
	"strconv"
	"sync"

	"github.com/go-vgo/robotgo"
)

var mouseMutex sync.Mutex

// Coordinate represents mouse coordinates
type Coordinate struct {
	X int `json:"X"`
	Y int `json:"y"`
}

// GetCursorPosition gets the current cursor position
func GetCursorPosition() (int, int) {
	x, y := robotgo.Location()
	log.Printf("getCursorPosition, current mouse position [%d,%d]", x, y)
	return x, y
}

// GetCursorPositionJSON gets the current cursor position as JSON
func GetCursorPositionJSON() (string, error) {
	x, y := robotgo.Location()
	log.Printf("getCursorPositionJSON, current mouse position [%d,%d]", x, y)

	var cursorCoord Coordinate
	cursorCoord.X = x
	cursorCoord.Y = y
	jsonData, err := json.Marshal(cursorCoord)
	if err != nil {
		log.Println("failed to json.Marshal cursor position.")
		return "", nil
	}
	log.Printf("getCursorPositionJSON, current mouse position json string: %s", string(jsonData))

	return string(jsonData), nil
}

// mouseButton normalizes the button query parameter to the two buttons the
// session view controls (anything else is the left button).
func mouseButton(raw string) string {
	if raw == "right" {
		return "right"
	}
	return "left"
}

// withMouseLock serializes robotgo calls. All requests share robotgo's one X11
// connection; letting a press/release race a move can lose ordering or wedge
// the connection, after which the cursor silently stops responding.
func withMouseLock(fn func() error) error {
	mouseMutex.Lock()
	defer mouseMutex.Unlock()
	return fn()
}

// MouseInputHandler handles mouse input HTTP requests
func MouseInputHandler(w http.ResponseWriter, r *http.Request) {
	x, _ := strconv.Atoi(r.URL.Query().Get("x"))
	y, _ := strconv.Atoi(r.URL.Query().Get("y"))

	if err := withMouseLock(func() error { return robotgo.MoveSmoothRelative(x, y) }); err != nil {
		http.Error(w, err.Error(), http.StatusInternalServerError)
		return
	}
	writeOK(w)
}

// MouseMoveHandler moves the cursor to an absolute position of the screen
// (x, y in screen pixels): what the session view's cursor control sends.
func MouseMoveHandler(w http.ResponseWriter, r *http.Request) {
	x, _ := strconv.Atoi(r.URL.Query().Get("x"))
	y, _ := strconv.Atoi(r.URL.Query().Get("y"))
	if err := withMouseLock(func() error { return robotgo.Move(x, y) }); err != nil {
		http.Error(w, err.Error(), http.StatusInternalServerError)
		return
	}
	writeOK(w)
}

// MouseClickHandler clicks at the current cursor position; button is left
// (default) or right.
func MouseClickHandler(w http.ResponseWriter, r *http.Request) {
	button := mouseButton(r.URL.Query().Get("button"))
	if err := withMouseLock(func() error { return robotgo.Click(button) }); err != nil {
		http.Error(w, err.Error(), http.StatusInternalServerError)
		return
	}
	writeOK(w)
}

// MousePressHandler presses a mouse button at the current cursor position
// (button: left | right; default left). The cursor was already moved there.
func MousePressHandler(w http.ResponseWriter, r *http.Request) {
	button := mouseButton(r.URL.Query().Get("button"))
	if err := withMouseLock(func() error { return robotgo.Toggle(button, "down") }); err != nil {
		http.Error(w, err.Error(), http.StatusInternalServerError)
		return
	}
	writeOK(w)
}

// MouseReleaseHandler releases the pressed mouse button.
func MouseReleaseHandler(w http.ResponseWriter, r *http.Request) {
	button := mouseButton(r.URL.Query().Get("button"))
	if err := withMouseLock(func() error { return robotgo.Toggle(button, "up") }); err != nil {
		http.Error(w, err.Error(), http.StatusInternalServerError)
		return
	}
	writeOK(w)
}

// MouseScrollHandler turns the wheel at a point of the screen: x, y (the
// pointer is moved there first) and dy/dx in wheel notches — dy > 0 scrolls
// down, dx > 0 scrolls right (what the session view's cursor control sends
// from the wheel). The numbers are clamped so a runaway wheel event cannot
// spin the wheel hundreds of clicks.
func MouseScrollHandler(w http.ResponseWriter, r *http.Request) {
	q := r.URL.Query()
	x, y := 0, 0
	moveFirst := false
	if xs, ys := q.Get("x"), q.Get("y"); xs != "" && ys != "" {
		x, _ = strconv.Atoi(xs)
		y, _ = strconv.Atoi(ys)
		moveFirst = true
	}
	clamp := func(n int) int {
		if n > 10 {
			return 10
		}
		if n < -10 {
			return -10
		}
		return n
	}
	dy := clamp(atoiDefault(q.Get("dy"), 0))
	dx := clamp(atoiDefault(q.Get("dx"), 0))

	mouseMutex.Lock()
	defer mouseMutex.Unlock()
	if moveFirst {
		if err := robotgo.Move(x, y); err != nil {
			http.Error(w, err.Error(), http.StatusInternalServerError)
			return
		}
	}
	if dy != 0 {
		// robotgo's Scroll: negative y is the wheel down (X11 button 5).
		if err := robotgo.Scroll(0, -dy); err != nil {
			http.Error(w, err.Error(), http.StatusInternalServerError)
			return
		}
	}
	if dx != 0 {
		// Negative x is the wheel right (X11 button 7).
		if err := robotgo.Scroll(-dx, 0); err != nil {
			http.Error(w, err.Error(), http.StatusInternalServerError)
			return
		}
	}
	writeOK(w)
}

func atoiDefault(s string, def int) int {
	if s == "" {
		return def
	}
	n, err := strconv.Atoi(s)
	if err != nil {
		return def
	}
	return n
}

func writeOK(w http.ResponseWriter) {
	jsonBytes, err := json.Marshal([]map[string]interface{}{{"result": "ok"}})
	if err != nil {
		http.Error(w, "Failed to encode JSON", http.StatusInternalServerError)
		return
	}
	w.Header().Set("Cache-Control", "no-store")
	w.Header().Set("Content-Type", "application/json")
	w.Write(jsonBytes)
}
