package main

import (
	"fmt"
	"os"
	"strings"
	"testing"
)

// The KDE Dockerfile is a format string filled with fmt.Sprintf: every literal
// % in it must be escaped, or the image fails after the long apt step. It also
// relies on the app image's start.sh for the KDE session (DESKTOP=kde), so the
// recipe must not write its own start script and must run that one.
func TestKdeDockerfile(t *testing.T) {
	d := fmt.Sprintf(kdeDockerfile, "thunderhead-backend:latest")
	if strings.Contains(d, "%!") || strings.Contains(d, "MISSING") {
		t.Fatalf("the template has an unescaped verb:\n%s", d)
	}
	if !strings.HasPrefix(d, "FROM thunderhead-backend:latest\n") {
		t.Fatalf("the base image is not filled in:\n%s", d)
	}
	// Without the X11 session and its window manager the image only has the
	// Wayland session, which cannot run under Xvfb (seen: plasmashell up, no
	// kwin, no panel).
	for _, want := range []string{
		"plasma-session-x11", "kwin-x11",
		"ENV DESKTOP=kde",
		`ENTRYPOINT ["/app/start.sh"]`,
	} {
		if !strings.Contains(d, want) {
			t.Fatalf("the template lacks %q:\n%s", want, d)
		}
	}
	if strings.Contains(d, "RUN printf") || strings.Contains(d, "> /app/start.sh") {
		t.Fatalf("the KDE recipe must not overwrite the app image's start.sh:\n%s", d)
	}
	// The KDE image inherits start.sh from the app image and refreshes it from
	// there on every app rebuild; that script must start Plasma under Xvfb.
	start, err := os.ReadFile("../backend/start.sh")
	if err != nil {
		t.Fatalf("backend/start.sh: %v", err)
	}
	for _, want := range []string{"startplasma-x11", `"${DESKTOP:-xfce}" = "kde"`, "/app/bin/main"} {
		if !strings.Contains(string(start), want) {
			t.Fatalf("backend/start.sh lacks %q — the KDE image relies on it", want)
		}
	}
	// kdeAppDockerfile carries both the binary and the scripts on top of the
	// desktop image.
	app := fmt.Sprintf(kdeAppDockerfile, "thunderhead-backend:latest", kdeDesktopTag)
	for _, want := range []string{"COPY --from=app /app/main /app/main", "COPY --from=app /app/*.sh /app/"} {
		if !strings.Contains(app, want) {
			t.Fatalf("kdeAppDockerfile lacks %q:\n%s", want, app)
		}
	}
}
