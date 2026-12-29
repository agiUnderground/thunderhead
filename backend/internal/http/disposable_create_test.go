package http

import (
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"path/filepath"
	"strings"
	"testing"

	"thunderhead/internal/db"
	"thunderhead/internal/disposable"
)

// TestDisposableCreatePassesNetworkChoice checks the backend passes the
// inventory's network toggle to the controller (and that omitting it means
// networking is allowed — the default).
func TestDisposableCreatePassesNetworkChoice(t *testing.T) {
	if err := db.InitDB(filepath.Join(t.TempDir(), "test.db")); err != nil {
		t.Fatalf("InitDB: %v", err)
	}
	user, err := db.RegisterUser("alice", "secret123")
	if err != nil {
		t.Fatalf("RegisterUser: %v", err)
	}
	sess, err := db.CreateAuthSession(user.ID, db.SessionTTL)
	if err != nil {
		t.Fatalf("CreateAuthSession: %v", err)
	}

	var gotNetwork *bool
	controller := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		var body struct {
			Owner   string `json:"owner"`
			Config  string `json:"config"`
			Image   string `json:"image"`
			Network *bool  `json:"network"`
		}
		if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
			t.Errorf("decode controller request: %v", err)
		}
		gotNetwork = body.Network
		w.WriteHeader(http.StatusOK)
		_, _ = w.Write([]byte(`{"id":"cid-1","name":"thunderhead-disp-abcd","ip":"172.19.0.9","createdAt":1}`))
	}))
	defer controller.Close()
	t.Setenv("CONTROLLER_URL", controller.URL)
	t.Setenv("CONTROLLER_TOKEN", "test-token")
	SetDisposableClient(disposable.FromEnv())
	defer SetDisposableClient(disposable.FromEnv())

	post := func(body string) *httptest.ResponseRecorder {
		req := httptest.NewRequest(http.MethodPost, "/api/inventory/disposable", strings.NewReader(body))
		req.Header.Set("Authorization", "Bearer "+sess.Token)
		req.Header.Set("Content-Type", "application/json")
		rec := httptest.NewRecorder()
		DisposableCreateHandler(rec, req)
		return rec
	}

	// Off: the controller is told networking is not allowed.
	rec := post(`{"desktop":"xfce","network":false}`)
	if rec.Code != http.StatusCreated {
		t.Fatalf("status=%d body=%s", rec.Code, rec.Body.String())
	}
	if gotNetwork == nil || *gotNetwork != false {
		t.Fatalf("controller network = %v, want false", gotNetwork)
	}
	var created db.InventoryServer
	if err := json.Unmarshal(rec.Body.Bytes(), &created); err != nil {
		t.Fatalf("response: %v", err)
	}
	if created.IP != "172.19.0.9" || !strings.Contains(created.Description, "no internet") {
		t.Fatalf("row = %+v", created)
	}

	// Omitted: networking is allowed (the default).
	rec = post(`{"desktop":"kde"}`)
	if rec.Code != http.StatusCreated {
		t.Fatalf("status=%d body=%s", rec.Code, rec.Body.String())
	}
	if gotNetwork == nil || *gotNetwork != true {
		t.Fatalf("controller network = %v, want true (default)", gotNetwork)
	}

	// Explicit on stays on.
	rec = post(`{"desktop":"xfce","network":true}`)
	if rec.Code != http.StatusCreated {
		t.Fatalf("status=%d body=%s", rec.Code, rec.Body.String())
	}
	if gotNetwork == nil || *gotNetwork != true {
		t.Fatalf("controller network = %v, want true", gotNetwork)
	}
}
