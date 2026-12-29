package video

import (
	"context"
	"encoding/json"
	"image"
	"log"
	"net/http"
	"strconv"
	"time"

	"github.com/gorilla/websocket"
	conceptspace "useless-agent/internal/execution-engine/concept-space/v1"
	"useless-agent/internal/screenshot"
)

const (
	defaultFPS = 5
	minFPS     = 1
	maxFPS     = 30

	writeTimeout = 5 * time.Second
)

var upgrader = websocket.Upgrader{
	ReadBufferSize:   1024,
	WriteBufferSize:  1024,
	CheckOrigin:      func(r *http.Request) bool { return true },
	HandshakeTimeout: 10 * time.Second,
}

// controlMessage is a text message sent by the client over the delta stream.
type controlMessage struct {
	Type string `json:"type"`
	FPS  int    `json:"fps"`
}

func clampFPS(fps int) int {
	if fps < minFPS {
		return minFPS
	}
	if fps > maxFPS {
		return maxFPS
	}
	return fps
}

// engineFrameMaxAge is how old the latest observation may be before the
// engine-view stream runs a new full observation — the same rule as the
// polled /concept-space/frame?live=1 endpoint (never more often than 120 ms).
func engineFrameMaxAge(fps int) time.Duration {
	age := time.Duration(1000/fps) * time.Millisecond
	if age < 120*time.Millisecond {
		age = 120 * time.Millisecond
	}
	return age
}

// engineViewFrame returns the engine's overlay frame (what the engine view
// shows), running a full observation first when the latest one is stale.
func engineViewFrame(ctx context.Context, pixels bool, maxAge time.Duration) (image.Image, error) {
	s, err := conceptspace.Default()
	if err != nil {
		return nil, err
	}
	if f := s.LatestFrame(); f == nil || time.Since(f.At) >= maxAge {
		obsCtx, cancel := context.WithTimeout(ctx, 20*time.Second)
		_ = s.ObserveNow(obsCtx)
		cancel()
	}
	return s.OverlayImage(pixels)
}

// Handler upgrades GET /ws/video into a delta video stream.
//
// The stream captures the screen at ?fps=N (1..30, default 5) and sends only
// the tiles that changed since the previous frame, as binary WebSocket
// messages (see Differ.Encode for the wire format). When nothing changed no
// message is sent. Clients can adjust the rate mid-stream by sending
// {"type":"fps","fps":N} and request a keyframe with {"type":"keyframe"}.
//
// With ?engine=1 the frames are the engine view (the concept space's
// observation with its overlays, refreshed by a full observation when stale)
// instead of the raw host screenshot; ?pixels=1 adds the pixels the probers
// read, as in /concept-space/frame.
func Handler(w http.ResponseWriter, r *http.Request) {
	conn, err := upgrader.Upgrade(w, r, nil)
	if err != nil {
		log.Println("video: upgrade failed:", err)
		return
	}
	defer conn.Close()

	q := r.URL.Query()
	fps := defaultFPS
	if v, err := strconv.Atoi(q.Get("fps")); err == nil {
		fps = clampFPS(v)
	}
	engineView := q.Get("engine") == "1"
	pixels := q.Get("pixels") == "1"

	// The reader only decodes control messages; it also notices the client
	// closing the connection.
	control := make(chan controlMessage, 4)
	closed := make(chan struct{})
	go func() {
		defer close(closed)
		for {
			mt, data, err := conn.ReadMessage()
			if err != nil {
				return
			}
			if mt != websocket.TextMessage {
				continue
			}
			var msg controlMessage
			if err := json.Unmarshal(data, &msg); err != nil {
				continue
			}
			select {
			case control <- msg:
			default:
			}
		}
	}()

	differ := NewDiffer()
	ticker := time.NewTicker(time.Second / time.Duration(fps))
	defer ticker.Stop()
	var lastErrLog time.Time

	for {
		select {
		case <-closed:
			return
		case msg := <-control:
			switch msg.Type {
			case "fps":
				if msg.FPS > 0 {
					fps = clampFPS(msg.FPS)
					ticker.Reset(time.Second / time.Duration(fps))
				}
			case "keyframe":
				differ.Reset()
			}
		case <-ticker.C:
			var (
				img image.Image
				err error
			)
			if engineView {
				img, err = engineViewFrame(r.Context(), pixels, engineFrameMaxAge(fps))
			} else {
				img, err = screenshot.CaptureX11Screenshot()
			}
			if err != nil {
				// A broken display would otherwise log at the stream rate.
				if time.Since(lastErrLog) >= 5*time.Second {
					log.Printf("video: capture failed: %v", err)
					lastErrLog = time.Now()
				}
				continue
			}
			frame, ok := differ.Encode(img)
			if !ok {
				continue
			}
			if err := conn.SetWriteDeadline(time.Now().Add(writeTimeout)); err != nil {
				return
			}
			if err := conn.WriteMessage(websocket.BinaryMessage, frame); err != nil {
				return
			}
		}
	}
}
