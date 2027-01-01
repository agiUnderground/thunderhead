package main

import (
	"archive/tar"
	"bytes"
	"encoding/base64"
	"errors"
	"io"
	"strings"
	"testing"
)

func TestDecodeSeedConfig(t *testing.T) {
	if got, err := decodeSeedConfig(""); err != nil || got != nil {
		t.Fatalf("empty config must be a no-op, got %v, %v", got, err)
	}
	valid := base64.StdEncoding.EncodeToString([]byte(`{"default_provider":"openai"}`))
	got, err := decodeSeedConfig(valid)
	if err != nil || string(got) != `{"default_provider":"openai"}` {
		t.Fatalf("valid config rejected: %v, %v", got, err)
	}
	for name, in := range map[string]string{
		"not base64": "!!!",
		"not json":   base64.StdEncoding.EncodeToString([]byte("hello")),
		"json array": base64.StdEncoding.EncodeToString([]byte("[1,2]")),
	} {
		if _, err := decodeSeedConfig(in); err == nil {
			t.Errorf("%s: expected an error", name)
		}
	}
}

func TestConfigTar(t *testing.T) {
	content := []byte("{\"a\":1}\n")
	archive, err := configTar(content, "config.json")
	if err != nil {
		t.Fatalf("configTar: %v", err)
	}
	names, got := readTar(t, archive)
	if len(names) != 1 || names[0] != "config.json" || string(got) != string(content) {
		t.Fatalf("unexpected tar: %v %q", names, got)
	}
}

func TestConfigTarCreatesParentFolders(t *testing.T) {
	archive, err := configTar([]byte("{}"), "custom/nested/my-config.json")
	if err != nil {
		t.Fatalf("configTar: %v", err)
	}
	names, got := readTar(t, archive)
	want := []string{"custom/", "custom/nested/", "custom/nested/my-config.json"}
	if len(names) != len(want) {
		t.Fatalf("entries %v, want %v", names, want)
	}
	for i := range want {
		if names[i] != want[i] {
			t.Fatalf("entries %v, want %v", names, want)
		}
	}
	if string(got) != "{}" {
		t.Fatalf("content %q", got)
	}
}

// readTar returns the entry names and the content of the last (file) entry.
func readTar(t *testing.T, archive []byte) ([]string, []byte) {
	t.Helper()
	tr := tar.NewReader(bytes.NewReader(archive))
	var names []string
	var last []byte
	for {
		hdr, err := tr.Next()
		if err == io.EOF {
			return names, last
		}
		if err != nil {
			t.Fatalf("read tar: %v", err)
		}
		names = append(names, hdr.Name)
		if hdr.Typeflag == tar.TypeDir {
			continue
		}
		last, err = io.ReadAll(tr)
		if err != nil {
			t.Fatalf("read tar entry: %v", err)
		}
	}
}

func TestSeedPathFollowsTemplateConfigPath(t *testing.T) {
	cases := []struct {
		env  []string
		want string
	}{
		{env: []string{"PATH=/bin"}, want: "config/thunderhead/config.json"},
		{env: []string{"CONFIG_PATH=/data/config.json"}, want: "config.json"},
		{env: []string{"CONFIG_PATH=/data/custom/my-config.json"}, want: "custom/my-config.json"},
		// Outside the private volume (or escaping it): keep the file in the XDG
		// config directory inside /data.
		{env: []string{"CONFIG_PATH=/etc/config.json"}, want: "config/thunderhead/config.json"},
		{env: []string{"CONFIG_PATH=/data/../etc/config.json"}, want: "config/thunderhead/config.json"},
	}
	for _, tc := range cases {
		if got := seedRelativePath(tc.env); got != tc.want {
			t.Errorf("seedRelativePath(%v) = %s; want %s", tc.env, got, tc.want)
		}
	}
}

func TestTemplateEnvDropsControllerCredentials(t *testing.T) {
	env := []string{"PATH=/bin", "CONTROLLER_TOKEN=secret", "CONTROLLER_URL=http://x", "API_KEY=k", "TELEGRAM_BOT_TOKEN=123:abc"}
	got := templateEnv(env)
	if strings.Join(got, "|") != "PATH=/bin|API_KEY=k" {
		t.Fatalf("credentials leaked: %v", got)
	}
}

func TestChooseImagePrefersRunningImage(t *testing.T) {
	src := &containerInspect{
		Image:  "sha256:old",
		Config: containerConfig{Image: "thunderhead-backend"},
	}

	got, err := chooseImage(src, func(ref string) bool { return true })
	if err != nil || got != "sha256:old" {
		t.Fatalf("chooseImage = %q, %v; want the image the template runs on", got, err)
	}
}

// A rebuild can remove the image ID the running backend was created from
// while the container keeps running. The copy must then use the image
// reference (tag) instead of failing with "No such image".
func TestChooseImageFallsBackToReference(t *testing.T) {
	src := &containerInspect{
		Image:  "sha256:old",
		Config: containerConfig{Image: "thunderhead-backend"},
	}

	got, err := chooseImage(src, func(ref string) bool {
		return ref == "thunderhead-backend"
	})
	if err != nil || got != "thunderhead-backend" {
		t.Fatalf("chooseImage = %q, %v; want the rebuilt image reference", got, err)
	}
}

func TestChooseImageReportsMissingImage(t *testing.T) {
	src := &containerInspect{Image: "sha256:old"}
	if _, err := chooseImage(src, func(string) bool { return false }); err == nil {
		t.Fatal("expected an error when no image is available")
	}
}

// Disposable copies share the mounts the template names in SHARED_MOUNTS
// (the live binary) and nothing else of its bind mounts.
func TestSharedBinds(t *testing.T) {
	src := &containerInspect{}
	src.Config.Env = []string{"SHARED_MOUNTS=/app/bin, /x", "OTHER=1"}
	src.HostConfig.Binds = []string{"proj_backend-bin:/app/bin", "/tmp/.X11-unix:/tmp/.X11-unix", "v:/x:ro"}
	got := sharedBinds(src)
	if len(got) != 2 || got[0] != "proj_backend-bin:/app/bin" || got[1] != "v:/x:ro" {
		t.Fatalf("sharedBinds = %q", got)
	}
	src.Config.Env = nil
	if got := sharedBinds(src); len(got) != 0 {
		t.Fatalf("without SHARED_MOUNTS nothing is shared, got %q", got)
	}
}

// A copy from another image of the app (the KDE build) must run with that
// image's own entrypoint and config: the template's entrypoint need not exist
// in it (the dev backend starts /app/dev-entry.sh; the KDE image /app/start.sh).
func TestRuntimeConfigUsesTargetImageForAnotherImage(t *testing.T) {
	src := &containerInspect{
		Image:  "sha256:dev",
		Config: containerConfig{Entrypoint: []string{"/app/dev-entry.sh"}, WorkingDir: "/app", User: "root"},
	}
	inspect := func(ref string) (imageRuntimeConfig, error) {
		if ref != "thunderhead-backend-kde:latest" {
			t.Fatalf("unexpected image %q", ref)
		}
		return imageRuntimeConfig{Entrypoint: []string{"/app/start.sh"}, Cmd: []string{"--x"}, WorkingDir: "/app", User: "kde"}, nil
	}
	ep, cmd, wd, user := runtimeConfig(src, "thunderhead-backend-kde:latest", inspect)
	if len(ep) != 1 || ep[0] != "/app/start.sh" || len(cmd) != 1 || cmd[0] != "--x" || wd != "/app" || user != "kde" {
		t.Fatalf("runtimeConfig = %v %v %q %q; want the target image's config", ep, cmd, wd, user)
	}
}

// The same image the template runs on keeps the template's config (compose
// may override entrypoint, command, user or workdir).
func TestRuntimeConfigKeepsTemplateConfigForItsOwnImage(t *testing.T) {
	src := &containerInspect{
		Image:  "sha256:dev",
		Config: containerConfig{Entrypoint: []string{"/bin/sh"}, Cmd: []string{"echo", "hi"}, WorkingDir: "/w", User: "1000"},
	}
	inspect := func(string) (imageRuntimeConfig, error) {
		t.Fatal("the image must not be inspected when the copy runs the template's own image")
		return imageRuntimeConfig{}, nil
	}
	ep, cmd, wd, user := runtimeConfig(src, "sha256:dev", inspect)
	if len(ep) != 1 || ep[0] != "/bin/sh" || len(cmd) != 2 || wd != "/w" || user != "1000" {
		t.Fatalf("runtimeConfig = %v %v %q %q; want the template's config", ep, cmd, wd, user)
	}
}

// An image that cannot be inspected falls back to the template's config.
func TestRuntimeConfigFallsBackWhenInspectFails(t *testing.T) {
	src := &containerInspect{
		Image:  "sha256:old",
		Config: containerConfig{Entrypoint: []string{"/app/dev-entry.sh"}},
	}
	ep, _, _, _ := runtimeConfig(src, "thunderhead-backend:latest", func(string) (imageRuntimeConfig, error) {
		return imageRuntimeConfig{}, errors.New("not found")
	})
	if len(ep) != 1 || ep[0] != "/app/dev-entry.sh" {
		t.Fatalf("entrypoint = %v; want the template fallback", ep)
	}
}

// Images built before the rename still carry the old label keys; their recipe
// and base must be read as if they had the new names.
func TestLegacyLabelFallback(t *testing.T) {
	old := map[string]string{"uagent.kde-recipe": "abc", "uagent.base": "sha256:1"}
	if imageRecipe(old) != "abc" {
		t.Fatalf("imageRecipe = %q; want the legacy recipe", imageRecipe(old))
	}
	if labelOr(old, baseLabel, legacyBaseLabel) != "sha256:1" {
		t.Fatalf("labelOr = %q; want the legacy base", labelOr(old, baseLabel, legacyBaseLabel))
	}
	cur := map[string]string{recipeLabel: "def", baseLabel: "sha256:2"}
	if imageRecipe(cur) != "def" || labelOr(cur, baseLabel, legacyBaseLabel) != "sha256:2" {
		t.Fatalf("current labels must win over legacy ones")
	}
}

func TestCopyEnvPointsXDGIntoThePrivateDataVolume(t *testing.T) {
	env := []string{
		"PATH=/bin", "CONTROLLER_TOKEN=secret",
		"XDG_CONFIG_HOME=/root/.config", "XDG_DATA_HOME=/root/.local/share",
		"DATA_DIR=/data", "CONFIG_PATH=/data/config.json", "ARTIFACTS_DIR=/data/artifacts",
	}
	got := copyEnv(env)
	joined := strings.Join(got, "|")
	for _, want := range []string{
		"XDG_CONFIG_HOME=/data/config", "XDG_DATA_HOME=/data/share",
		"XDG_STATE_HOME=/data/state", "XDG_CACHE_HOME=/data/cache", "PATH=/bin",
		"THUNDERHEAD_DISPOSABLE=1",
	} {
		if !strings.Contains(joined, want) {
			t.Errorf("copyEnv missing %q: %v", want, got)
		}
	}
	for _, bad := range []string{"CONTROLLER_TOKEN", "DATA_DIR=", "CONFIG_PATH=", "ARTIFACTS_DIR=", "/root/.config"} {
		if strings.Contains(joined, bad) {
			t.Errorf("copyEnv kept %q: %v", bad, got)
		}
	}
}
