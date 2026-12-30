package mouse

import (
	"net/http/httptest"
	"strings"
	"testing"
)

func TestMouseButton(t *testing.T) {
	cases := map[string]string{
		"":        "left",
		"left":    "left",
		"right":   "right",
		"center":  "left",
		"garbage": "left",
	}
	for in, want := range cases {
		if got := mouseButton(in); got != want {
			t.Errorf("mouseButton(%q) = %q, want %q", in, got, want)
		}
	}
}

func TestWriteOKIsNotCached(t *testing.T) {
	rec := httptest.NewRecorder()
	writeOK(rec)
	res := rec.Result()
	defer res.Body.Close()
	if res.StatusCode != 200 {
		t.Fatalf("status = %d, want 200", res.StatusCode)
	}
	if got := res.Header.Get("Cache-Control"); got != "no-store" {
		t.Errorf("Cache-Control = %q, want no-store", got)
	}
	if got := res.Header.Get("Content-Type"); !strings.HasPrefix(got, "application/json") {
		t.Errorf("Content-Type = %q, want application/json", got)
	}
}
