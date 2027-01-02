// thunderhead docker-controller: the only service allowed to talk to Docker.
//
// It exposes a deliberately tiny API: create a disposable copy of the
// backend container, and destroy one by id. Callers may choose another image of the same app (a backend built with another desktop),
// a command, mounts or any other Docker parameter. The only per-container
// input is the content of the config.json the copy starts with. It speaks
// the Docker Engine API over the local unix socket, so no Docker CLI is needed.
//
// The shared secret with the backend needs no setup: when CONTROLLER_TOKEN is
// not set, a token is generated once and stored in CONTROLLER_TOKEN_FILE,
// which both services mount (a small named volume in docker-compose.yml).
package main

import (
	"archive/tar"
	"bytes"
	"crypto/rand"
	"crypto/sha256"
	"crypto/subtle"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log"
	"net"
	"net/http"
	"net/url"
	"os"
	"os/signal"
	"path"
	"path/filepath"
	"regexp"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"syscall"
	"time"
)

const (
	labelManaged = "thunderhead.disposable"
	labelOwner   = "thunderhead.owner"
	// legacyManagedLabel is what controllers before the rename set: leftovers
	// of a previous session may still carry it, so they are purged, listed
	// and deletable like the current ones.
	legacyManagedLabel = "uagent.disposable"
	labelComposeSvc    = "com.docker.compose.service"
	namePrefix         = "thunderhead-disp-"
	pidsLimit          = 4096 // processes of a whole desktop session; no fork bomb, no starvation
	socketPath         = "/var/run/docker.sock"
	tokenFileDefault   = "/run/thunderhead-controller/token"
	// maxConfigBytes bounds the config.json a caller may seed into a copy.
	maxConfigBytes = 1 << 20
	configFileName = "config.json"
	dataMountPoint = "/data"
)

var (
	errBadRequest = errors.New("bad request")
	errNotFound   = errors.New("not found")

	errUnauth            = errors.New("unauthorized")
	containerIDRe        = regexp.MustCompile(`^[a-f0-9]{12,64}$`)
	token                = os.Getenv("CONTROLLER_TOKEN")
	tokenFile            = envOr("CONTROLLER_TOKEN_FILE", tokenFileDefault)
	sourceService        = envOr("SOURCE_SERVICE", "backend")
	defaultKdeImageTag   = "thunderhead-backend-kde:latest"
	defaultKdeDesktopTag = "thunderhead-backend-kde:desktop"
	// kdeImageTag is the backend built with KDE Plasma, built on demand.
	kdeImageTag = envOr("KDE_IMAGE_TAG", defaultKdeImageTag)
	// kdeDesktopTag is the Plasma desktop over the app image: minutes to
	// build, only when missing. The KDE image is the app's current server
	// binary on top of it: seconds, whenever the app image changes.
	kdeDesktopTag = envOr("KDE_DESKTOP_IMAGE_TAG", defaultKdeDesktopTag)
	baseLabel     = "thunderhead.base"
	recipeLabel   = "thunderhead.kde-recipe"
	// Legacy names from before the rename: an image built by an older
	// controller is tagged with the new name instead of rebuilt from scratch
	// (its minutes-long KDE layers are kept) and its old labels still count.
	legacyBaseLabel     = "uagent.base"
	legacyRecipeLabel   = "uagent.kde-recipe"
	legacyKdeImageTag   = "useless-agent-backend-kde:latest"
	legacyKdeDesktopTag = "useless-agent-backend-kde:desktop"
	listenAddr          = envOr("LISTEN_ADDR", ":8090")
)

func envOr(key, def string) string {
	if v := strings.TrimSpace(os.Getenv(key)); v != "" {
		return v
	}
	return def
}

// ---------- Docker Engine API (subsets) ----------

type containerConfig struct {
	Env        []string          `json:"Env"`
	Labels     map[string]string `json:"Labels"`
	Cmd        []string          `json:"Cmd"`
	Entrypoint []string          `json:"Entrypoint"`
	WorkingDir string            `json:"WorkingDir"`
	User       string            `json:"User"`
	Image      string            `json:"Image"`
}

type containerInspect struct {
	ID     string          `json:"Id"`
	Name   string          `json:"Name"`
	Image  string          `json:"Image"`
	Config containerConfig `json:"Config"`
	// The resolvers the template was started with (compose `dns:`), so that
	// a disposable copy resolves through the same servers. Without them Docker
	// would hand the copy the host's own resolver chain.
	HostConfig struct {
		Binds      []string `json:"Binds"`
		Dns        []string `json:"Dns"`
		DnsSearch  []string `json:"DnsSearch"`
		DnsOptions []string `json:"DnsOptions"`
	} `json:"HostConfig"`
	State struct {
		Running bool `json:"Running"`
	} `json:"State"`
	NetworkSettings struct {
		Networks map[string]struct {
			IPAddress string `json:"IPAddress"`
		} `json:"Networks"`
	} `json:"NetworkSettings"`
}

type networkInspect struct {
	ID         string `json:"Id"`
	Name       string `json:"Name"`
	Containers map[string]struct {
		Name        string `json:"Name"`
		IPv4Address string `json:"IPv4Address"`
	} `json:"Containers"`
}

// ---------- docker client ----------

type dockerClient struct {
	http *http.Client
}

func newDockerClient() *dockerClient {
	tr := &http.Transport{}
	tr.Dial = func(_, _ string) (net.Conn, error) { return net.Dial("unix", socketPath) }
	return &dockerClient{http: &http.Client{Transport: tr, Timeout: 60 * time.Second}}
}

func (c *dockerClient) do(method, path string, body, out any) error {
	var rdr io.Reader
	if body != nil {
		b, err := json.Marshal(body)
		if err != nil {
			return err
		}
		rdr = bytes.NewReader(b)
	}
	req, err := http.NewRequest(method, "http://docker"+path, rdr)
	if err != nil {
		return err
	}
	if body != nil {
		req.Header.Set("Content-Type", "application/json")
	}
	return c.doReq(req, out)
}

// doReq performs a request against the Docker API and decodes a JSON answer.
func (c *dockerClient) doReq(req *http.Request, out any) error {
	resp, err := c.http.Do(req)
	if err != nil {
		return fmt.Errorf("docker: %w", err)
	}
	defer resp.Body.Close()
	data, err := io.ReadAll(resp.Body)
	if err != nil {
		return err
	}
	if resp.StatusCode < 200 || resp.StatusCode >= 300 {
		return fmt.Errorf("docker %s %s: %s", req.Method, req.URL.Path, strings.TrimSpace(string(data)))
	}
	if out != nil && len(data) > 0 {
		return json.Unmarshal(data, out)
	}
	return nil
}

func (c *dockerClient) inspectContainer(id string) (*containerInspect, error) {
	var ci containerInspect
	if err := c.do("GET", "/containers/"+id+"/json", nil, &ci); err != nil {
		return nil, err
	}
	return &ci, nil
}

// imageRuntimeConfig is the runtime config an image carries: the defaults a
// container created from it runs with unless the create request overrides them.
type imageRuntimeConfig struct {
	Entrypoint []string `json:"Entrypoint"`
	Cmd        []string `json:"Cmd"`
	WorkingDir string   `json:"WorkingDir"`
	User       string   `json:"User"`
}

func (c *dockerClient) imageRuntimeConfig(ref string) (imageRuntimeConfig, error) {
	var out struct {
		Config imageRuntimeConfig `json:"Config"`
	}
	if err := c.do("GET", "/images/"+ref+"/json", nil, &out); err != nil {
		return imageRuntimeConfig{}, err
	}
	return out.Config, nil
}

// runtimeConfig is the entrypoint, command, working dir and user a disposable
// copy runs with. The template's own config is used when the copy runs the
// exact image the template runs on (compose may override its entrypoint or
// command). A copy from another image of the app (the KDE build) takes that
// image's own config: the template's entrypoint need not exist there — the dev
// backend starts /app/dev-entry.sh, the KDE image /app/start.sh.
func runtimeConfig(src *containerInspect, image string, inspectImage func(ref string) (imageRuntimeConfig, error)) (entrypoint, cmd []string, workdir, user string) {
	if image != src.Image && inspectImage != nil {
		if ic, err := inspectImage(image); err == nil {
			return ic.Entrypoint, ic.Cmd, ic.WorkingDir, ic.User
		}
	}
	c := src.Config
	return c.Entrypoint, c.Cmd, c.WorkingDir, c.User
}

// imageExists reports whether the daemon still knows an image reference.
func (c *dockerClient) imageExists(ref string) bool {
	if strings.TrimSpace(ref) == "" {
		return false
	}
	return c.do("GET", "/images/"+ref+"/json", nil, nil) == nil
}

// ownNetwork finds the network this sidecar is attached to, which is the
// compose network the disposable containers must join as well.
func (c *dockerClient) ownNetwork() (*networkInspect, error) {
	self := map[string]bool{}
	addrs, err := net.InterfaceAddrs()
	if err != nil {
		return nil, err
	}
	for _, a := range addrs {
		if ipn, ok := a.(*net.IPNet); ok {
			self[ipn.IP.String()] = true
		}
	}
	var list []struct {
		ID string `json:"Id"`
	}
	if err := c.do("GET", "/networks", nil, &list); err != nil {
		return nil, err
	}
	for _, n := range list {
		var full networkInspect
		// A network may vanish between list and inspect; skip such races.
		if err := c.do("GET", "/networks/"+n.ID, nil, &full); err != nil {
			continue
		}
		for _, ep := range full.Containers {
			if self[strings.SplitN(ep.IPv4Address, "/", 2)[0]] {
				return &full, nil
			}
		}
	}
	return nil, errors.New("cannot determine the docker network of the controller")
}

// internalNetworkName is the network a disposable container joins when the
// inventory asks for no networking. It is an internal bridge: the host (and
// so the browser talking to the inventory) can reach the container by its
// IP, but the container has no gateway and cannot reach the internet.
const internalNetworkName = "thunderhead-disposable-internal"

// ensureInternalNetwork returns that network, creating it on first use.
func (c *dockerClient) ensureInternalNetwork() (*networkInspect, error) {
	var list []struct {
		ID   string `json:"Id"`
		Name string `json:"Name"`
	}
	if err := c.do("GET", "/networks", nil, &list); err != nil {
		return nil, err
	}
	for _, n := range list {
		if n.Name == internalNetworkName {
			var full networkInspect
			if err := c.do("GET", "/networks/"+n.ID, nil, &full); err == nil {
				return &full, nil
			}
		}
	}
	body := map[string]any{
		"Name":           internalNetworkName,
		"Driver":         "bridge",
		"Internal":       true,
		"CheckDuplicate": true,
	}
	var created struct {
		ID string `json:"Id"`
	}
	if err := c.do("POST", "/networks/create", body, &created); err != nil {
		// Another request may have created it between the list and here.
		if err2 := c.do("GET", "/networks", nil, &list); err2 == nil {
			for _, n := range list {
				if n.Name == internalNetworkName {
					var full networkInspect
					if err3 := c.do("GET", "/networks/"+n.ID, nil, &full); err3 == nil {
						return &full, nil
					}
				}
			}
		}
		return nil, fmt.Errorf("create internal network: %w", err)
	}
	var full networkInspect
	if err := c.do("GET", "/networks/"+created.ID, nil, &full); err != nil {
		return nil, err
	}
	return &full, nil
}

// source returns the running compose service container that serves as the
// template, plus the network it lives on.
func (c *dockerClient) source(net *networkInspect) (*containerInspect, error) {
	for id := range net.Containers {
		ci, err := c.inspectContainer(id)
		if err != nil {
			continue
		}
		if ci.Config.Labels[labelComposeSvc] == sourceService &&
			!isManaged(ci.Config.Labels) && ci.State.Running {
			return ci, nil
		}
	}
	return nil, fmt.Errorf("no running compose service %q on the compose network", sourceService)
}

// isManaged reports whether a container is a disposable copy, by the current
// label or the pre-rename one.
func isManaged(labels map[string]string) bool {
	return labels[labelManaged] == "true" || labels[legacyManagedLabel] == "true"
}

// managedContainer is a disposable container as Docker's list endpoint
// returns it (ID and names, for its private data volume).
type managedContainer struct {
	ID    string   `json:"Id"`
	Names []string `json:"Names"`
}

// listManaged returns every disposable container on the daemon, current label
// and pre-rename label alike.
func (c *dockerClient) listManaged() ([]managedContainer, error) {
	seen := map[string]bool{}
	var out []managedContainer
	for _, label := range []string{labelManaged, legacyManagedLabel} {
		filters := `{"label":["` + label + `=true"]}`
		path := "/containers/json?all=1&filters=" + url.QueryEscape(filters)
		var list []managedContainer
		if err := c.do("GET", path, nil, &list); err != nil {
			return nil, err
		}
		for _, item := range list {
			if !seen[item.ID] {
				seen[item.ID] = true
				out = append(out, item)
			}
		}
	}
	return out, nil
}

func (c *dockerClient) managedCount() (int, error) {
	list, err := c.listManaged()
	if err != nil {
		return 0, err
	}
	return len(list), nil
}

// purgeManaged removes every disposable container and its private data volume
// left over from a previous session. Disposables are per-session by design, so
// a compose restart must not resurrect them.
func (c *dockerClient) purgeManaged() (int, error) {
	list, err := c.listManaged()
	if err != nil {
		return 0, err
	}
	n := 0
	for _, item := range list {
		if err := c.remove(item.ID); err != nil {
			log.Printf("purge: remove %s: %v", item.ID, err)
			continue
		}
		if len(item.Names) > 0 {
			_ = c.removeVolume(strings.TrimPrefix(item.Names[0], "/"))
		}
		n++
	}
	return n, nil
}

// shutdown cleans up on docker compose down / docker stop: every disposable
// container (and its private volume) is removed first, so the compose network
// they joined has no endpoints left and can be removed, then the internal
// disposable network is deleted when nothing is attached to it any more.
func (c *dockerClient) shutdown() (int, error) {
	n, err := c.purgeManaged()
	if v := c.removeOrphanVolumes(); v > 0 {
		log.Printf("removed %d orphaned disposable volume(s)", v)
	}
	c.removeInternalNetwork()
	return n, err
}

// removeOrphanVolumes deletes the private /data volumes of disposable
// containers that no longer exist (a copy removed outside the controller —
// `docker rm -f` — leaves its volume behind). Volumes are named after their
// container (`thunderhead-disp-...`), so the prefix identifies them; a volume
// that is still in use fails to delete and is left alone.
func (c *dockerClient) removeOrphanVolumes() int {
	var res struct {
		Volumes []struct {
			Name string `json:"Name"`
		} `json:"Volumes"`
	}
	if err := c.do("GET", "/volumes", nil, &res); err != nil {
		return 0
	}
	removed := 0
	for _, v := range res.Volumes {
		if !strings.HasPrefix(v.Name, namePrefix) {
			continue
		}
		if err := c.removeVolume(v.Name); err == nil {
			removed++
		}
	}
	return removed
}

// removeInternalNetwork deletes the internal disposable network (best effort:
// it is re-created on demand by ensureInternalNetwork, and a network that is
// still in use stays until the containers on it are gone).
func (c *dockerClient) removeInternalNetwork() {
	var list []networkInspect
	if err := c.do("GET", "/networks", nil, &list); err != nil {
		return
	}
	for _, n := range list {
		if n.Name != internalNetworkName {
			continue
		}
		if err := c.do("DELETE", "/networks/"+n.ID, nil, nil); err == nil {
			log.Printf("removed the %s network", internalNetworkName)
		}
	}
}

// pruneDanglingImages removes untagged images that no container uses, the
// leftovers of rebuilds (a retagged KDE app image is ~4 GB). Docker only
// calls an image dangling when it has no tag and no child, so nothing needed
// is ever touched; the error is only logged.
func (c *dockerClient) pruneDanglingImages() {
	var res struct {
		ImagesDeleted  []map[string]string `json:"ImagesDeleted"`
		SpaceReclaimed int64               `json:"SpaceReclaimed"`
	}
	filters := url.QueryEscape(`{"dangling":["true"]}`)
	if err := c.do("POST", "/images/prune?filters="+filters, nil, &res); err != nil {
		log.Printf("pruning dangling images: %v", err)
		return
	}
	if len(res.ImagesDeleted) > 0 || res.SpaceReclaimed > 0 {
		log.Printf("pruned %d dangling image layer(s), reclaimed %.1f MB", len(res.ImagesDeleted), float64(res.SpaceReclaimed)/(1<<20))
	}
}

func (c *dockerClient) remove(id string) error {
	return c.do("DELETE", "/containers/"+id+"?force=1&v=1", nil, nil)
}

func (c *dockerClient) removeVolume(name string) error {
	return c.do("DELETE", "/volumes/"+name, nil, nil)
}

// kdeDockerfile derives the KDE Plasma build of the app from the template's
// own image: the same app, the other desktop, and a session start that
// honours DESKTOP=kde. The context is empty — everything is in the file.
const kdeDockerfile = `FROM %s
USER root
# falkon (installed below) links its spell-check dictionaries into
# /usr/share/qt5/, which does not exist when only Qt6 is installed (falkon is
# Qt6 now): ln fails and dpkg aborts the whole install. The directory is
# created first.
# Three layers on purpose: a build that is interrupted (a compose restart)
# keeps its finished layers; the next one resumes after them.
RUN mkdir -p /usr/share/qt5 && \
    apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
      kde-plasma-desktop xvfb dbus-x11 x11-utils x11-xserver-utils wmctrl xdotool dmz-cursor-theme \
    && apt-get autoremove -y && rm -rf /var/lib/apt/lists/* /var/cache/apt/archives/*
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
      konsole dolphin kate falkon \
    && apt-get autoremove -y && rm -rf /var/lib/apt/lists/* /var/cache/apt/archives/*
# kde-plasma-desktop depends on "plasma-session-wayland | plasma-session-x11"
# and apt takes the Wayland one; under Xvfb the X11 session is the one that
# runs, with its window manager — which it only recommends, so with
# --no-install-recommends neither comes along (no kwin: no panel, no window
# management).
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
      plasma-session-x11 kwin-x11 \
    && apt-get autoremove -y && rm -rf /var/lib/apt/lists/* /var/cache/apt/archives/*
# The app image's own start.sh starts Xvfb, then Plasma because DESKTOP=kde
# (or Xfce when it is not set). It must not be replaced here: the app image
# owns it, and kdeAppDockerfile refreshes it from there.
ENV DESKTOP=kde DISPLAY=:2
ENTRYPOINT ["/app/start.sh"]
`

// kdeRecipe fingerprints the KDE desktop recipe (the Dockerfile template):
// when it changes (a package added, another start config), the desktop image
// is rebuilt in the background so KDE copies follow, and not before.
var kdeRecipe = func() string {
	sum := sha256.Sum256([]byte(kdeDockerfile))
	return hex.EncodeToString(sum[:6])
}()

// kdeAppDockerfile puts the app image's current files — the server binary and
// the start/entry scripts — on top of the KDE desktop image (first %s: the
// app image, named as a stage; second: the desktop image). The scripts are
// refreshed too, so a KDE copy runs the same start.sh (DESKTOP=kde, live
// binary supervisor) as an Xfce copy.
const kdeAppDockerfile = `FROM %s AS app
FROM %s
COPY --from=app /app/main /app/main
COPY --from=app /app/*.sh /app/
`

var buildMu sync.Mutex

// buildImage builds an image that does not exist yet, from a base image,
// with the given Dockerfile (its one %s is the base). Builds are
// serialized; a concurrent request for an image being built waits for it.
func (c *dockerClient) buildImage(tag, base, dockerfile string) error {
	buildMu.Lock()
	defer buildMu.Unlock()
	if c.imageExists(tag) {
		return nil // built meanwhile
	}
	return c.buildLocked(tag, fmt.Sprintf(dockerfile, base), nil)
}

// ensureKdeImage makes the KDE image current: the desktop image exists
// (built from the app image when missing — minutes), and the KDE image
// carries the app image's current binary, which its label records (seconds).
var errDesktopBuilding = errors.New("The KDE desktop image is still being built in the background — the first build takes several minutes. Try again in a few minutes.")

// labelsQuery encodes image labels for the build endpoint's ?labels= query.
func labelsQuery(labels map[string]string) url.Values {
	b, _ := json.Marshal(labels)
	return url.Values{"labels": {string(b)}}
}

var desktopBuildStarted atomic.Bool

// ensureKdeImage makes the KDE image current: the desktop image exists and
// was built from this recipe (its build takes minutes and runs in the
// background — a request never waits for it), and the KDE image carries the
// app image's current binary and scripts (seconds, in the request).
func (c *dockerClient) ensureKdeImage(base string) error {
	c.adoptLegacyImages()
	if _, deskLabels := c.imageMeta(kdeDesktopTag); imageRecipe(deskLabels) != kdeRecipe {
		if desktopBuildStarted.CompareAndSwap(false, true) {
			go func() {
				defer desktopBuildStarted.Store(false)
				buildMu.Lock()
				defer buildMu.Unlock()
				if _, labels := c.imageMeta(kdeDesktopTag); imageRecipe(labels) != kdeRecipe {
					if err := c.buildLocked(kdeDesktopTag, fmt.Sprintf(kdeDockerfile, base), labelsQuery(map[string]string{recipeLabel: kdeRecipe})); err != nil {
						log.Printf("building %s in the background failed (it will be tried again on request): %v", kdeDesktopTag, err)
					}
				}
			}()
		}
		return errDesktopBuilding
	}
	buildMu.Lock()
	defer buildMu.Unlock()
	if _, labels := c.imageMeta(kdeDesktopTag); imageRecipe(labels) != kdeRecipe {
		return errDesktopBuilding
	}
	baseID, _ := c.imageMeta(base)
	_, labels := c.imageMeta(kdeImageTag)
	if baseID != "" && labelOr(labels, baseLabel, legacyBaseLabel) == baseID && imageRecipe(labels) == kdeRecipe {
		return nil
	}
	return c.buildLocked(kdeImageTag, fmt.Sprintf(kdeAppDockerfile, base, kdeDesktopTag), labelsQuery(map[string]string{baseLabel: baseID, recipeLabel: kdeRecipe}))
}

// labelOr reads a label under its current name, falling back to the pre-rename
// name on an image built before the rename.
func labelOr(labels map[string]string, key, legacyKey string) string {
	if v := labels[key]; v != "" {
		return v
	}
	return labels[legacyKey]
}

// imageRecipe is the KDE recipe an image was built from.
func imageRecipe(labels map[string]string) string {
	return labelOr(labels, recipeLabel, legacyRecipeLabel)
}

// adoptLegacyImages gives a KDE image built before the rename its new tag, so
// the minutes-long desktop build is not thrown away and rebuilt.
func (c *dockerClient) adoptLegacyImages() {
	if kdeDesktopTag == defaultKdeDesktopTag {
		c.adoptImage(legacyKdeDesktopTag, kdeDesktopTag)
	}
	if kdeImageTag == defaultKdeImageTag {
		c.adoptImage(legacyKdeImageTag, kdeImageTag)
	}
}

// adoptImage tags oldRef as newRef when only oldRef exists.
func (c *dockerClient) adoptImage(oldRef, newRef string) {
	if oldRef == newRef || c.imageExists(newRef) || !c.imageExists(oldRef) {
		return
	}
	repo, tag := newRef, ""
	if i := strings.LastIndex(newRef, ":"); i > 0 {
		repo, tag = newRef[:i], newRef[i+1:]
	}
	q := url.Values{"repo": {repo}}
	if tag != "" {
		q.Set("tag", tag)
	}
	if err := c.do("POST", "/images/"+oldRef+"/tag?"+q.Encode(), nil, nil); err != nil {
		log.Printf("adopting %s as %s failed: %v", oldRef, newRef, err)
		return
	}
	log.Printf("adopted legacy image %s as %s", oldRef, newRef)
}

// imageMeta is an image's id and labels ("" when it does not exist).
func (c *dockerClient) imageMeta(ref string) (string, map[string]string) {
	var m struct {
		ID     string `json:"Id"`
		Config struct {
			Labels map[string]string `json:"Labels"`
		} `json:"Config"`
	}
	if c.do("GET", "/images/"+ref+"/json", nil, &m) != nil {
		return "", nil
	}
	return m.ID, m.Config.Labels
}

// buildLocked builds one image from a ready Dockerfile; the caller holds
// buildMu. Query parameters extra (e.g. labels) join the build request.
func (c *dockerClient) buildLocked(tag, dockerfile string, extra url.Values) error {
	ctx, err := buildContext(dockerfile)
	if err != nil {
		return err
	}
	buildURL := "http://docker/build?t=" + url.QueryEscape(tag) + "&dockerfile=Dockerfile&rm=1"
	if len(extra) > 0 {
		buildURL += "&" + extra.Encode()
	}
	req, err := http.NewRequest(http.MethodPost, buildURL, bytes.NewReader(ctx))
	if err != nil {
		return err
	}
	req.Header.Set("Content-Type", "application/x-tar")
	client := &http.Client{Transport: c.http.Transport, Timeout: 30 * time.Minute}
	resp, err := client.Do(req)
	if err != nil {
		return fmt.Errorf("build %s: %w", tag, err)
	}
	defer resp.Body.Close()
	body, _ := io.ReadAll(resp.Body)
	if resp.StatusCode < 200 || resp.StatusCode >= 300 {
		return fmt.Errorf("build %s: %s", tag, strings.TrimSpace(string(body)))
	}
	// The build stream reports its own outcome line by line.
	for _, line := range strings.Split(string(body), "\n") {
		var ev struct {
			Error     string `json:"error"`
			Stream    string `json:"stream"`
			AuxDetail string `json:"auxDetail"`
		}
		if json.Unmarshal([]byte(line), &ev) != nil {
			continue
		}
		if ev.Error != "" {
			return fmt.Errorf("build %s: %s", tag, ev.Error)
		}
	}
	if !c.imageExists(tag) {
		return fmt.Errorf("build %s: the image did not appear", tag)
	}
	log.Printf("built image %s", tag)
	// The tag now points at the new image; the one it replaced is untagged
	// and unused — free it instead of leaving it dangling on disk.
	c.pruneDanglingImages()
	return nil
}

// buildContext is a tar archive holding only a Dockerfile.
func buildContext(dockerfile string) ([]byte, error) {
	var buf bytes.Buffer
	tw := tar.NewWriter(&buf)
	hdr := &tar.Header{Name: "Dockerfile", Mode: 0o644, Size: int64(len(dockerfile)), Format: tar.FormatPAX}
	if err := tw.WriteHeader(hdr); err != nil {
		return nil, err
	}
	if _, err := tw.Write([]byte(dockerfile)); err != nil {
		return nil, err
	}
	if err := tw.Close(); err != nil {
		return nil, err
	}
	return buf.Bytes(), nil
}

// validImageRef accepts a Docker image reference (optionally registry host
// and path, then repository, optionally :tag): nothing that could be read
// as a flag, a path on the host, or a shell anything.
func validImageRef(ref string) bool {
	if ref == "" || len(ref) > 256 {
		return false
	}
	for _, c := range ref {
		if !(c >= 'a' && c <= 'z' || c >= 'A' && c <= 'Z' || c >= '0' && c <= '9' || strings.ContainsRune("_.:/-@", c)) {
			return false
		}
	}
	return true
}

// chooseImage picks the image a disposable copy is created from.
//
// A running container's inspect data keeps pointing at the image ID it was
// created from. A rebuild ("docker compose up --build") replaces that image,
// and the old ID can disappear from the image store while the container keeps
// running. Creating a copy then fails with "No such image". Prefer the exact
// image the template runs on, and fall back to the reference (tag) it was
// created from, which now points at the rebuilt image.
func chooseImage(src *containerInspect, imageExists func(string) bool) (string, error) {
	for _, ref := range []string{src.Image, src.Config.Image} {
		if imageExists(ref) {
			return ref, nil
		}
	}
	return "", fmt.Errorf("image %q is not available in Docker; rebuild the %q service",
		src.Config.Image, sourceService)
}

// create starts a new container from the template's image and environment,
// attached to the compose network, with a private /data volume. seedConfig,
// when not empty, is written into that volume, at the path where the template
// itself keeps its config file, before the container starts.
// sharedBinds are the template's bind mounts that disposable copies share.
// The template names them by container path in SHARED_MOUNTS (comma
// separated), e.g. /app/bin: the live-reloaded server binary, so copies run
// what the main container runs instead of the one baked into the image.
func sharedBinds(src *containerInspect) []string {
	shared := map[string]bool{}
	for _, e := range src.Config.Env {
		if v, ok := strings.CutPrefix(e, "SHARED_MOUNTS="); ok {
			for _, t := range strings.Split(v, ",") {
				if t = strings.TrimSpace(t); t != "" {
					shared[t] = true
				}
			}
		}
	}
	var out []string
	for _, b := range src.HostConfig.Binds {
		parts := strings.Split(b, ":")
		if len(parts) >= 2 && shared[parts[1]] {
			out = append(out, b)
		}
	}
	return out
}

func (c *dockerClient) create(src *containerInspect, net *networkInspect, name, owner, image string, seedConfig []byte, network bool) (*containerInspect, error) {
	entrypoint, cmd, workdir, user := runtimeConfig(src, image, c.imageRuntimeConfig)
	hostConfig := map[string]any{
		"PidsLimit": pidsLimit,
		// No CPU and no memory limit: a disposable desktop gets every core
		// and as much RAM as the host has (NanoCpus/CpuQuota/Memory 0 =
		// unlimited). Desktop apps (KDE/Qt/X11) get a generous /dev/shm
		// (2 GiB instead of Docker's 64 MiB default).
		"NanoCpus": int64(0),
		"CpuQuota": int64(0),
		"Memory":   int64(0),
		"ShmSize":  int64(2 << 30),
		"Binds":    append([]string{name + ":/data"}, sharedBinds(src)...),
		// Same resolvers as the template (e.g. compose dns: 1.1.1.1 ...).
		// Every desktop is created by this one function, so Xfce and KDE
		// copies resolve identically.
		"Dns":        src.HostConfig.Dns,
		"DnsSearch":  src.HostConfig.DnsSearch,
		"DnsOptions": src.HostConfig.DnsOptions,
	}
	body := map[string]any{
		"Image":      image,
		"Labels":     map[string]string{labelManaged: "true", labelOwner: owner},
		"Env":        copyEnv(src.Config.Env),
		"Cmd":        cmd,
		"Entrypoint": entrypoint,
		"WorkingDir": workdir,
		"User":       user,
		"HostConfig": hostConfig,
	}
	if network {
		// Attached to the compose network: reachable by the inventory and
		// with internet access (the same network the template lives on).
		body["NetworkingConfig"] = map[string]any{
			"EndpointsConfig": map[string]any{net.Name: map[string]any{}},
		}
	} else {
		// No internet: the container joins the internal bridge instead of
		// the compose network. It still gets an IP the host can reach (the
		// inventory connects to it the same way), but it has no gateway.
		hostConfig["NetworkMode"] = net.Name
		body["NetworkingConfig"] = map[string]any{
			"EndpointsConfig": map[string]any{net.Name: map[string]any{}},
		}
		delete(hostConfig, "Dns")
		delete(hostConfig, "DnsSearch")
		delete(hostConfig, "DnsOptions")
	}
	var created struct {
		ID string `json:"Id"`
	}
	if err := c.do("POST", "/containers/create?name="+name, body, &created); err != nil {
		return nil, err
	}
	if len(seedConfig) > 0 {
		relPath := seedRelativePath(src.Config.Env)
		archive, err := configTar(seedConfig, relPath)
		if err != nil {
			_ = c.remove(created.ID)
			_ = c.removeVolume(name)
			return nil, err
		}
		// Extracting into the not-yet-started container writes through the
		// volume mount, so the app finds the file on its first start.
		if err := c.putArchive(created.ID, dataMountPoint, archive); err != nil {
			_ = c.remove(created.ID)
			_ = c.removeVolume(name)
			return nil, fmt.Errorf("write %s: %w", relPath, err)
		}
	}
	startErr := c.do("POST", "/containers/"+created.ID+"/start", nil, nil)
	if startErr != nil {
		_ = c.remove(created.ID)
		_ = c.removeVolume(name)
		return nil, startErr
	}
	// The IP is assigned asynchronously right after start; wait briefly for it.
	var ci *containerInspect
	var err error
	for i := 0; i < 50; i++ {
		ci, err = c.inspectContainer(created.ID)
		if err == nil && ci.NetworkSettings.Networks[net.Name].IPAddress != "" {
			break
		}
		time.Sleep(100 * time.Millisecond)
	}
	if err != nil {
		_ = c.remove(created.ID)
		return nil, err
	}
	if ci.NetworkSettings.Networks[net.Name].IPAddress == "" {
		_ = c.remove(created.ID)
		_ = c.removeVolume(name)
		return nil, errors.New("disposable container did not get an IP address")
	}
	return ci, nil
}

// templateEnv returns the template's environment minus the credentials for
// this controller (so a disposable container cannot create more containers)
// and the Telegram bot token (the bot is the owner's private control channel:
// a disposable copy has its own empty database and must not poll it).
func templateEnv(env []string) []string {
	out := make([]string, 0, len(env))
	for _, e := range env {
		if strings.HasPrefix(e, "CONTROLLER_") || strings.HasPrefix(e, "TELEGRAM_BOT_TOKEN=") {
			continue
		}
		out = append(out, e)
	}
	return out
}

// putArchive extracts a tar stream into a container's filesystem at path.
func (c *dockerClient) putArchive(id, path string, archive []byte) error {
	req, err := http.NewRequest(http.MethodPut, "http://docker/containers/"+id+"/archive?path="+url.QueryEscape(path), bytes.NewReader(archive))
	if err != nil {
		return err
	}
	req.Header.Set("Content-Type", "application/x-tar")
	return c.doReq(req, nil)
}

// copyEnv is the copy's environment: the template's (minus controller
// credentials), with the XDG base directories pointed into the copy's private
// /data volume so its config, data, state and cache never touch the
// template's. Legacy single-root overrides (DATA_DIR / CONFIG_PATH /
// ARTIFACTS_DIR) are dropped for the same reason.
func copyEnv(env []string) []string {
	out := templateEnv(env)
	set := map[string]string{
		"XDG_CONFIG_HOME": dataMountPoint + "/config",
		"XDG_DATA_HOME":   dataMountPoint + "/share",
		"XDG_STATE_HOME":  dataMountPoint + "/state",
		"XDG_CACHE_HOME":  dataMountPoint + "/cache",
	}
	drop := map[string]bool{"DATA_DIR": true, "CONFIG_PATH": true, "ARTIFACTS_DIR": true}
	for k := range set {
		drop[k] = true
	}
	kept := out[:0]
	for _, e := range out {
		k, _, _ := strings.Cut(e, "=")
		if drop[k] {
			continue
		}
		kept = append(kept, e)
	}
	for _, k := range []string{"XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME"} {
		kept = append(kept, k+"="+set[k])
	}
	// Marks the copy as a disposable container: the app must not start the
	// owner's Telegram bot from here (the seed config may carry its token).
	kept = append(kept, "THUNDERHEAD_DISPOSABLE=1")
	return kept
}

// seedRelativePath returns where, relative to the private /data volume, the
// copy keeps its config file: the copy's XDG config directory is
// /data/config, so the config lives at config/thunderhead/config.json. A
// legacy CONFIG_PATH inside /data is honoured when the template sets one. Only
// the location is derived here; the content is whatever the backend sends.
func seedRelativePath(env []string) string {
	for _, e := range env {
		if value, ok := strings.CutPrefix(e, "CONFIG_PATH="); ok && value != "" {
			if rel, ok := strings.CutPrefix(filepath.Clean(value), dataMountPoint+"/"); ok {
				return rel
			}
		}
	}
	return filepath.Join("config", "thunderhead", configFileName)
}

// configTar wraps a config file in a tar stream for putArchive, including
// entries for any parent folders so they are created on extraction.
func configTar(configJSON []byte, relPath string) ([]byte, error) {
	var buf bytes.Buffer
	tw := tar.NewWriter(&buf)
	// Parent folders first, by their full relative path, so extraction
	// creates them in the fresh volume.
	prefix := ""
	for _, part := range strings.Split(path.Dir(relPath), "/") {
		if part == "." || part == "" {
			continue
		}
		prefix = path.Join(prefix, part)
		if err := tw.WriteHeader(&tar.Header{Name: prefix + "/", Mode: 0o755, Typeflag: tar.TypeDir}); err != nil {
			return nil, err
		}
	}
	hdr := &tar.Header{
		Name:    relPath,
		Mode:    0o644,
		Size:    int64(len(configJSON)),
		ModTime: time.Now(),
	}
	if err := tw.WriteHeader(hdr); err != nil {
		return nil, err
	}
	if _, err := tw.Write(configJSON); err != nil {
		return nil, err
	}
	if err := tw.Close(); err != nil {
		return nil, err
	}
	return buf.Bytes(), nil
}

// decodeSeedConfig decodes the base64 config.json a caller wants a copy to
// start with. An empty value means "no config to seed".
func decodeSeedConfig(b64 string) ([]byte, error) {
	if strings.TrimSpace(b64) == "" {
		return nil, nil
	}
	raw, err := base64.StdEncoding.DecodeString(b64)
	if err != nil {
		return nil, fmt.Errorf("%w: config is not valid base64", errBadRequest)
	}
	if len(raw) == 0 || len(raw) > maxConfigBytes {
		return nil, fmt.Errorf("%w: config size out of range", errBadRequest)
	}
	if !json.Valid(raw) || !strings.HasPrefix(strings.TrimSpace(string(raw)), "{") {
		return nil, fmt.Errorf("%w: config is not a JSON object", errBadRequest)
	}
	return raw, nil
}

// loadOrCreateToken returns the shared token stored in path, creating it on
// first use. It returns "" when no token can be established.
func loadOrCreateToken(path string) string {
	if path == "" {
		return ""
	}
	if data, err := os.ReadFile(path); err == nil {
		if t := strings.TrimSpace(string(data)); len(t) >= 32 {
			return t
		}
	}
	key := make([]byte, 32)
	if _, err := rand.Read(key); err != nil {
		log.Printf("cannot generate token: %v", err)
		return ""
	}
	t := hex.EncodeToString(key)
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		log.Printf("cannot create token directory %s: %v", filepath.Dir(path), err)
		return ""
	}
	tmp := path + ".tmp"
	if err := os.WriteFile(tmp, []byte(t+"\n"), 0o644); err != nil {
		log.Printf("cannot write token file %s: %v", path, err)
		return ""
	}
	if err := os.Rename(tmp, path); err != nil {
		log.Printf("cannot publish token file %s: %v", path, err)
		return ""
	}
	log.Printf("generated a new shared token in %s", path)
	return t
}

// ---------- HTTP API ----------

type apiHandler func(http.ResponseWriter, *http.Request) error

func main() {
	if token == "" {
		token = loadOrCreateToken(tokenFile)
	}
	// Without a token the service stays up but refuses everything, so the
	// rest of the stack is unaffected and the feature is simply unavailable.
	if token == "" {
		log.Print("no shared token available (set CONTROLLER_TOKEN or mount a writable volume at " + tokenFile + "): disposable containers are disabled")
	}
	d := newDockerClient()
	// Disposables never survive a restart: purge what the previous session left.
	for attempt := 1; attempt <= 5; attempt++ {
		n, err := d.purgeManaged()
		if err == nil {
			if n > 0 {
				log.Printf("purged %d disposable container(s) from a previous session", n)
			}
			break
		}
		log.Printf("purging disposable containers (attempt %d): %v", attempt, err)
		time.Sleep(2 * time.Second)
	}
	if v := d.removeOrphanVolumes(); v > 0 {
		log.Printf("removed %d orphaned disposable volume(s) from a previous session", v)
	}
	// Untagged leftovers of previous rebuilds are not needed: free the disk.
	go d.pruneDanglingImages()

	// docker compose down / docker stop sends SIGTERM: remove the disposable
	// containers and their network before exiting, so the stack goes down
	// cleanly (no container holding the compose network, nothing left behind).
	sigs := make(chan os.Signal, 1)
	signal.Notify(sigs, syscall.SIGTERM, syscall.SIGINT)
	go func() {
		sig := <-sigs
		log.Printf("received %v: shutting down", sig)
		if n, err := d.shutdown(); err != nil {
			log.Printf("shutdown purge: %v", err)
		} else if n > 0 {
			log.Printf("purged %d disposable container(s) on shutdown", n)
		}
		os.Exit(0)
	}()

	mux := http.NewServeMux()
	// The other desktop's image is built in the background at startup, so
	// that by the time somebody asks for a KDE container it is there.
	go func() {
		net, err := d.ownNetwork()
		if err != nil {
			return
		}
		src, err := d.source(net)
		if err != nil {
			return
		}
		base, err := chooseImage(src, d.imageExists)
		if err == nil {
			if err := d.ensureKdeImage(base); err != nil && !errors.Is(err, errDesktopBuilding) {
				log.Printf("building %s in the background failed (it will be tried again on request): %v", kdeImageTag, err)
			}
		}
	}()

	mux.HandleFunc("GET /health", withAuth(handleHealth(d)))
	mux.HandleFunc("POST /containers", withAuth(handleCreate(d)))
	mux.HandleFunc("GET /containers", withAuth(handleList(d)))
	mux.HandleFunc("DELETE /containers/{id}", withAuth(handleDelete(d)))

	log.Printf("docker-controller listening on %s", listenAddr)
	srv := &http.Server{Addr: listenAddr, Handler: mux, ReadHeaderTimeout: 5 * time.Second}
	log.Fatal(srv.ListenAndServe())
}

func withAuth(h apiHandler) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		if token == "" {
			writeErr(w, http.StatusServiceUnavailable, errors.New("docker-controller is not configured: CONTROLLER_TOKEN is empty"))
			return
		}
		presented := []byte(r.Header.Get("Authorization"))
		if subtle.ConstantTimeCompare(presented, []byte("Bearer "+token)) != 1 {
			writeErr(w, http.StatusUnauthorized, errUnauth)
			return
		}
		if err := h(w, r); err != nil {
			status := http.StatusInternalServerError
			switch {
			case errors.Is(err, errBadRequest):
				status = http.StatusBadRequest
			case errors.Is(err, errNotFound):
				status = http.StatusNotFound
			case errors.Is(err, errDesktopBuilding):
				status = http.StatusServiceUnavailable
			}
			log.Printf("%s %s: %v", r.Method, r.URL.Path, err)
			writeErr(w, status, err)
		}
	}
}

func writeErr(w http.ResponseWriter, status int, err error) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(map[string]string{"error": err.Error()})
}

func writeOK(w http.ResponseWriter, v any) {
	w.Header().Set("Content-Type", "application/json")
	_ = json.NewEncoder(w).Encode(v)
}

func randHex(n int) string {
	b := make([]byte, n)
	if _, err := rand.Read(b); err != nil {
		return strconv.FormatInt(time.Now().UnixNano()&0xffffffff, 16)
	}
	return hex.EncodeToString(b)
}

// handleHealth also proves that Docker is actually reachable, so callers can
// treat it as "this deployment can create disposable containers".
func handleHealth(d *dockerClient) apiHandler {
	return func(w http.ResponseWriter, r *http.Request) error {
		if _, err := d.managedCount(); err != nil {
			return fmt.Errorf("docker is not reachable: %w", err)
		}
		writeOK(w, map[string]string{"status": "ok"})
		return nil
	}
}

func handleCreate(d *dockerClient) apiHandler {
	return func(w http.ResponseWriter, r *http.Request) error {
		var req struct {
			Owner  string `json:"owner"`
			Config string `json:"config"`
			Image  string `json:"image"` // optional: another image of the same app (another desktop)
			// Network allows the copy to use the network (the compose network
			// and the internet). Omitted means allowed (the default).
			Network *bool `json:"network"`
		}
		// base64 of the config plus overhead
		if err := json.NewDecoder(http.MaxBytesReader(w, r.Body, 2*maxConfigBytes)).Decode(&req); err != nil && !errors.Is(err, io.EOF) {
			return fmt.Errorf("%w: invalid JSON", errBadRequest)
		}
		owner := strings.TrimSpace(req.Owner)
		if len(owner) > 128 || strings.ContainsAny(owner, "\n\r") {
			return fmt.Errorf("%w: invalid owner", errBadRequest)
		}

		seed, err := decodeSeedConfig(req.Config)
		if err != nil {
			return err
		}

		composeNet, err := d.ownNetwork()
		if err != nil {
			return err
		}
		src, err := d.source(composeNet)
		if err != nil {
			return err
		}
		image, err := chooseImage(src, d.imageExists)
		if err != nil {
			return err
		}
		// The caller may ask for another image of the same app — the backend
		// with another desktop (Xfce, KDE). An image that does not exist yet
		// is built here, from the template's own image, so asking for a
		// desktop is all it takes (the first time takes a few minutes).
		if want := strings.TrimSpace(req.Image); want != "" {
			if !validImageRef(want) {
				return fmt.Errorf("%w: invalid image reference", errBadRequest)
			}
			if want == kdeImageTag {
				if err := d.ensureKdeImage(image); err != nil {
					return err
				}
			} else if !d.imageExists(want) {
				if err := d.buildImage(want, image, kdeDockerfile); err != nil {
					return err
				}
			}
			image = want
		}

		// Copy-on-write: same image (shared read-only layers) plus a thin
		// per-container write layer. Nothing is copied from disk.
		network := req.Network == nil || *req.Network
		net := composeNet
		if !network {
			net, err = d.ensureInternalNetwork()
			if err != nil {
				return err
			}
		}
		name := namePrefix + randHex(4)
		ci, err := d.create(src, net, name, owner, image, seed, network)
		if err != nil {
			return err
		}

		ip := ci.NetworkSettings.Networks[net.Name].IPAddress
		log.Printf("created %s (%s, network=%v)", name, ci.ID[:12], network)
		writeOK(w, map[string]any{
			"id":        ci.ID,
			"name":      name,
			"ip":        ip,
			"createdAt": time.Now().UnixMilli(),
		})
		return nil
	}
}

// handleList names the disposable containers that exist, so the backend can
// drop the inventory rows of the ones a restart purged (their addresses are
// reused by the next container: a stale row would show another desktop).
func handleList(d *dockerClient) apiHandler {
	return func(w http.ResponseWriter, r *http.Request) error {
		list, err := d.listManaged()
		if err != nil {
			return err
		}
		ids := make([]string, 0, len(list))
		for _, c := range list {
			ids = append(ids, c.ID)
		}
		writeOK(w, map[string]any{"ids": ids})
		return nil
	}
}

func handleDelete(d *dockerClient) apiHandler {
	return func(w http.ResponseWriter, r *http.Request) error {
		id := r.PathValue("id")
		if !containerIDRe.MatchString(id) {
			return fmt.Errorf("%w: invalid container id", errBadRequest)
		}
		ci, err := d.inspectContainer(id)
		if err != nil {
			return fmt.Errorf("%w: %v", errNotFound, err)
		}
		if !isManaged(ci.Config.Labels) {
			return fmt.Errorf("%w: not a disposable container", errNotFound)
		}
		if err := d.remove(id); err != nil {
			return err
		}
		// The private data volume carries the container's name.
		_ = d.removeVolume(strings.TrimPrefix(ci.Name, "/"))
		log.Printf("destroyed %s", strings.TrimPrefix(ci.Name, "/"))
		writeOK(w, map[string]string{"result": "destroyed"})
		return nil
	}
}
