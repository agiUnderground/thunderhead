//! Port of `backend/internal/execution-engine/concept-space/v1/distro.go`.

use crate::*;
use std::sync::Mutex;

/// The distribution family the host was reported as (`hostDistroFamily` in
/// Go): tests replace it with [`set_host_distro_family`].
static HOST_DISTRO_FAMILY: Mutex<Option<fn() -> String>> = Mutex::new(None);

/// The distribution family of the computer the engine runs on, read from
/// `/etc/os-release`: `"distro.ubuntu"`, `"distro.debian"`, `"distro.fedora"`,
/// `"distro.arch"`, `"distro.opensuse"`; `""` when it cannot be told.
/// Commands whose `requires` names a distro family run only there.
pub fn host_distro_family() -> String {
    if let Some(f) = *HOST_DISTRO_FAMILY.lock().unwrap_or_else(|e| e.into_inner()) {
        return f();
    }
    detect_distro_family()
}

/// Replace [`host_distro_family`] (the Go test seam `hostDistroFamily`).
pub fn set_host_distro_family(f: Option<fn() -> String>) {
    *HOST_DISTRO_FAMILY.lock().unwrap_or_else(|e| e.into_inner()) = f;
}

/// Read `/etc/os-release` and name the distribution family.
pub fn detect_distro_family() -> String {
    match std::fs::read_to_string("/etc/os-release") {
        Ok(raw) => distro_family_from_os_release(&raw),
        Err(_) => String::new(),
    }
}

/// Name the distribution family from the contents of `/etc/os-release`:
/// Ubuntu (and its derivatives) is its own family within the Debian family,
/// since its chromium-browser is only a snap wrapper.
pub fn distro_family_from_os_release(raw: &str) -> String {
    let mut id = String::new();
    let mut like = String::new();
    for line in raw.split('\n') {
        let line = line.trim();
        if let Some(v) = line.strip_prefix("ID=") {
            id = v.trim_matches(|c| c == '"' || c == '\'').to_lowercase();
        } else if let Some(v) = line.strip_prefix("ID_LIKE=") {
            like = v.trim_matches(|c| c == '"' || c == '\'').to_lowercase();
        }
    }
    let hay = format!("{id} {like}");
    let has = |needle: &str| hay.contains(needle);
    if has("ubuntu") || has("mint") || has("pop") || has("elementary") {
        return "distro.ubuntu".to_string();
    }
    if has("debian") || has("kali") {
        return "distro.debian".to_string();
    }
    if has("fedora") || has("rhel") || has("centos") || has("rocky") || has("almalinux") {
        return "distro.fedora".to_string();
    }
    if has("arch") || has("manjaro") || has("endeavouros") {
        return "distro.arch".to_string();
    }
    if has("opensuse") || has("suse") || has("sles") {
        return "distro.opensuse".to_string();
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distro_family_from_os_release_names_families() {
        assert_eq!(
            distro_family_from_os_release("NAME=\"Ubuntu\"\nID=ubuntu\nID_LIKE=debian\n"),
            "distro.ubuntu"
        );
        assert_eq!(
            distro_family_from_os_release("ID=linuxmint\nID_LIKE=\"ubuntu debian\"\n"),
            "distro.ubuntu"
        );
        assert_eq!(
            distro_family_from_os_release("ID=debian\n"),
            "distro.debian"
        );
        assert_eq!(
            distro_family_from_os_release("ID=kali\nID_LIKE=debian\n"),
            "distro.debian"
        );
        assert_eq!(
            distro_family_from_os_release("ID=fedora\n"),
            "distro.fedora"
        );
        assert_eq!(
            distro_family_from_os_release("ID=\"rocky\"\nID_LIKE=\"rhel centos fedora\"\n"),
            "distro.fedora"
        );
        assert_eq!(distro_family_from_os_release("ID=arch\n"), "distro.arch");
        assert_eq!(
            distro_family_from_os_release("ID=manjaro\nID_LIKE=arch\n"),
            "distro.arch"
        );
        assert_eq!(
            distro_family_from_os_release("ID=opensuse-tumbleweed\nID_LIKE=\"opensuse suse\"\n"),
            "distro.opensuse"
        );
        assert_eq!(distro_family_from_os_release("ID=alpine\n"), "");
        assert_eq!(distro_family_from_os_release(""), "");
    }

    #[test]
    fn host_distro_family_can_be_replaced() {
        set_host_distro_family(Some(|| "distro.arch".to_string()));
        assert_eq!(host_distro_family(), "distro.arch");
        set_host_distro_family(None);
    }
}

/// Go: `chromium_install_test.go` — the Chromium/Chrome install ways per
/// distribution family, the install-first plan when the browser is missing,
/// the hardened Chromium policy and the browser launch flags.
#[cfg(test)]
mod chromium_install_tests {
    use super::*;
    use crate::test_support::{TempDir, new_test_space};
    use serde_json::json;
    use std::sync::Mutex;

    /// Serialises the tests that replace `PATH` (Go's `t.Setenv` is safe
    /// because the package's tests run one at a time; Rust's test threads
    /// share the process environment).
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    /// Replaces `PATH` with `dir` for the test's duration and drops the
    /// command-probe cache before and after (Go's `t.Setenv("PATH", dir)` +
    /// `forgetCommandWorks()`).
    struct PathGuard {
        old: Option<std::ffi::OsString>,
    }

    impl PathGuard {
        fn new(dir: &str) -> PathGuard {
            let old = std::env::var_os("PATH");
            // SAFETY: the tests that mutate the environment hold ENV_LOCK.
            unsafe { std::env::set_var("PATH", dir) };
            forget_command_works();
            PathGuard { old }
        }
    }

    impl Drop for PathGuard {
        fn drop(&mut self) {
            // SAFETY: see PathGuard::new.
            unsafe {
                match &self.old {
                    Some(v) => std::env::set_var("PATH", v),
                    None => std::env::remove_var("PATH"),
                }
            }
            forget_command_works();
        }
    }

    fn fam_ubuntu() -> String {
        "distro.ubuntu".to_string()
    }
    fn fam_debian() -> String {
        "distro.debian".to_string()
    }
    fn fam_fedora() -> String {
        "distro.fedora".to_string()
    }
    fn fam_arch() -> String {
        "distro.arch".to_string()
    }
    fn fam_opensuse() -> String {
        "distro.opensuse".to_string()
    }
    fn fam_none() -> String {
        String::new()
    }
    fn root_yes() -> bool {
        true
    }
    fn root_no() -> bool {
        false
    }

    /// Chromium's install ways depend on the distribution family and install
    /// the real Chromium browser (never Google Chrome, never Ubuntu's
    /// chromium-browser snap wrapper) (Go: `TestChromiumInstallWaysPerDistro`).
    #[test]
    fn chromium_install_ways_per_distro() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let empty = TempDir::new("chromium-path");
        let _path = PathGuard::new(&empty.str());
        let s = new_test_space();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s),
            ..Default::default()
        });
        let res = Resolution {
            concept_id: "app.chromium".into(),
            act_on: "app.chromium".into(),
            action_id: "act.install".into(),
            concept_name: "Chromium".into(),
            ..Default::default()
        };
        let mut ways_for = |target: &str, f: Option<fn() -> String>| -> Vec<String> {
            set_host_distro_family(f);
            let mut rs = res.clone();
            rs.concept_id = target.to_string();
            rs.act_on = target.to_string();
            r.install_ways(target, &rs).0
        };

        // Ubuntu: the official Chromium build (chromium-browser-snapshots)
        // with its runtime libraries — never Google Chrome and never the
        // chromium-browser snap wrapper.
        let ubu = ways_for("app.chromium", Some(fam_ubuntu));
        assert!(!ubu.is_empty(), "no chromium install way on Ubuntu");
        assert!(
            ubu[0].contains("chromium-browser-snapshots") && ubu[0].contains("chrome-linux.zip"),
            "ubuntu first install way = {:?}, want the official Chromium build (chromium-browser-snapshots)",
            ubu[0]
        );
        assert!(
            ubu[0].contains("libnss3") && ubu[0].contains("libgbm1"),
            "ubuntu chromium install = {:?}, want the Chromium runtime libraries installed",
            ubu[0]
        );
        for w in &ubu {
            assert!(
                !(w.contains("chromium-browser") && !w.contains("chromium-browser-snapshots")),
                "the snap wrapper way must not be offered: {w:?}"
            );
            assert!(
                !w.contains("dl.google.com/linux/direct/google-chrome"),
                "Google Chrome must not be installed for a Chromium request: {w:?}"
            );
            assert!(
                !w.contains("dnf") && !w.contains("pacman") && !w.contains("zypper"),
                "another family's way is listed on Ubuntu: {w:?}"
            );
        }
        // Debian: the real distribution chromium package (not the Chrome build).
        let deb = ways_for("app.chromium", Some(fam_debian));
        assert!(
            deb.first()
                .map(|w| w.contains("install -y --no-install-recommends chromium"))
                .unwrap_or(false),
            "debian first install way = {deb:?}, want the real chromium package"
        );
        for w in &deb {
            assert!(
                !w.contains("google-chrome") && !w.contains("chromium-browser-snapshots"),
                "Debian installs its own chromium package, got: {w:?}"
            );
        }
        // Fedora: dnf's real chromium package.
        let fed = ways_for("app.chromium", Some(fam_fedora));
        assert!(
            fed.first()
                .map(|w| w.contains("install -y chromium") && !w.contains("google-chrome"))
                .unwrap_or(false),
            "fedora install ways = {fed:?}, want the chromium package first"
        );
        // Arch: pacman -S --noconfirm chromium.
        let arch = ways_for("app.chromium", Some(fam_arch));
        assert!(
            arch.first()
                .map(|w| w.contains("-S --noconfirm chromium"))
                .unwrap_or(false),
            "arch install ways = {arch:?}"
        );
        // openSUSE: zypper's real chromium package.
        let suse = ways_for("app.chromium", Some(fam_opensuse));
        assert!(
            suse.first()
                .map(|w| w.contains("install -y chromium") && w.contains("non-interactive"))
                .unwrap_or(false),
            "opensuse install ways = {suse:?}"
        );
        // An unknown distribution still gets the official Chromium build.
        let unk = ways_for("app.chromium", Some(fam_none));
        assert!(
            unk.iter().any(|w| w.contains("chromium-browser-snapshots")),
            "unknown distro install ways = {unk:?}, want the official Chromium build kept"
        );
        // /etc/os-release names the family (Ubuntu has its own, within Debian).
        for (os_release, want) in [
            (
                "ID=ubuntu\nID_LIKE=debian\nPRETTY_NAME=\"Ubuntu 26.04 LTS\"\n",
                "distro.ubuntu",
            ),
            ("ID=linuxmint\nID_LIKE=ubuntu debian\n", "distro.ubuntu"),
            ("ID=debian\nVERSION_ID=\"12\"\n", "distro.debian"),
            ("ID=fedora\n", "distro.fedora"),
            ("ID=arch\nID_LIKE=arch\n", "distro.arch"),
            (
                "ID=opensuse-tumbleweed\nID_LIKE=opensuse suse\n",
                "distro.opensuse",
            ),
            ("ID=alpine\n", ""),
        ] {
            assert_eq!(
                distro_family_from_os_release(os_release),
                want,
                "distro_family_from_os_release({os_release:?})"
            );
        }
        set_host_distro_family(None);
    }

    /// Google Chrome is its own browser: its install ways install Chrome (the
    /// official .deb on the Debian family, the official .rpm on
    /// Fedora/openSUSE) and only a request that names Chrome gets them
    /// (Go: `TestChromeInstallWaysPerDistro`).
    #[test]
    fn chrome_install_ways_per_distro() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let empty = TempDir::new("chrome-path");
        let _path = PathGuard::new(&empty.str());
        let s = new_test_space();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            ..Default::default()
        });
        let mut ways_for = |f: Option<fn() -> String>| -> Vec<String> {
            set_host_distro_family(f);
            let rs = Resolution {
                concept_id: "app.google-chrome".into(),
                act_on: "app.google-chrome".into(),
                action_id: "act.install".into(),
                concept_name: "Google Chrome".into(),
                ..Default::default()
            };
            r.install_ways("app.google-chrome", &rs).0
        };
        let deb = ways_for(Some(fam_debian));
        assert!(
            deb.first()
                .map(|w| w
                    .contains("dl.google.com/linux/direct/google-chrome-stable_current_amd64.deb"))
                .unwrap_or(false),
            "debian chrome install ways = {deb:?}, want the official Google Chrome .deb"
        );
        // Ubuntu is Debian-family: the official Chrome .deb applies there too.
        let ubu = ways_for(Some(fam_ubuntu));
        assert!(
            ubu.first()
                .map(|w| w
                    .contains("dl.google.com/linux/direct/google-chrome-stable_current_amd64.deb"))
                .unwrap_or(false),
            "ubuntu chrome install ways = {ubu:?}, want the official Google Chrome .deb"
        );
        let fed = ways_for(Some(fam_fedora));
        assert!(
            fed.first()
                .map(|w| w.contains("google-chrome-stable_current_x86_64.rpm"))
                .unwrap_or(false),
            "fedora chrome install ways = {fed:?}, want the official Google Chrome .rpm"
        );
        // The requests name the browser that is meant.
        let g = s.graph().clone();
        for (req, want) in [
            ("install chromium", "app.chromium"),
            ("open chromium", "app.chromium"),
            ("install chrome", "app.google-chrome"),
            ("open chrome", "app.google-chrome"),
            ("install google chrome", "app.google-chrome"),
            ("open google chrome", "app.google-chrome"),
        ] {
            let res = resolve_local(&g, req);
            assert_eq!(
                res.as_ref().map(|r| r.concept_id.as_str()),
                Some(want),
                "{req:?} = {res:?}, want {want}"
            );
        }
        set_host_distro_family(None);
    }

    /// "open chromium" when it is not installed plans the install first, then
    /// the open: the install step produces the program's command
    /// (Go: `TestOpenChromiumPlansInstallWhenMissing`).
    #[test]
    fn open_chromium_plans_install_when_missing() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // A package manager is on the machine, but no browser is installed.
        let dir = TempDir::new("chromium-plan");
        let apt_get = dir.join("apt-get");
        std::fs::write(&apt_get, "#!/bin/sh\nexit 0\n").expect("write apt-get");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&apt_get, std::fs::Permissions::from_mode(0o755));
        }
        #[cfg(unix)]
        {
            let _ = std::os::unix::fs::symlink("/bin/sh", dir.join("sh"));
        }
        let _path = PathGuard::new(&dir.str());
        let s = new_test_space();
        let g = s.graph().clone();
        let res = resolve_local(&g, "open chromium").expect("open chromium resolves");
        assert_eq!(res.concept_id, "app.chromium");
        assert_eq!(res.action_id, "act.open");
        set_host_distro_family(Some(fam_debian));
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            ..Default::default()
        });
        let facts = r.plan_facts(None);
        let path = r.plan_path(&res, &facts);
        assert!(
            !path.is_empty(),
            "no path planned from the current state to opening chromium"
        );
        assert!(
            path[0].request.starts_with("install")
                && path[0].produces.contains("command:app.chromium"),
            "first step = {:?}, want installing chromium (producing its command)",
            path[0]
        );
        // After the install step the goal itself is executable: the program's
        // command now exists.
        let nf = r.apply(&path[0].request, &facts);
        let (ok, missing) = r.goal_executable(&res, &nf);
        assert!(
            ok,
            "open chromium is still not executable after the install step: {missing}"
        );
        set_host_distro_family(None);
    }

    /// The Chromium policy file is valid JSON and hardens the browser like
    /// Firefox's, and the graph carries the policy way for both Chromium and
    /// Google Chrome (Go: `TestChromiumPrivacyPolicies`).
    #[test]
    fn chromium_privacy_policies() {
        let pol: serde_json::Value = serde_json::from_str(CHROMIUM_PRIVACY_POLICIES)
            .expect("chromium privacy policies are not valid JSON");
        let obj = pol.as_object().expect("policy is an object");
        let want: &[(&str, serde_json::Value)] = &[
            ("DefaultSearchProviderName", json!("DuckDuckGo")),
            ("SearchSuggestEnabled", json!(false)),
            ("MetricsReportingEnabled", json!(false)),
            ("URLKeyedAnonymizedDataCollectionEnabled", json!(false)),
            ("FeedbackSurveysEnabled", json!(false)),
            ("SpellCheckServiceEnabled", json!(false)),
            ("BrowserSignin", json!(0)),
            ("SigninAllowed", json!(false)),
            ("SyncDisabled", json!(true)),
            ("PromotionalTabsEnabled", json!(false)),
            ("PrivacySandboxPromptEnabled", json!(false)),
            ("PrivacySandboxAdTopicsEnabled", json!(false)),
            ("PrivacySandboxSiteEnabledAdsEnabled", json!(false)),
            ("PrivacySandboxAdMeasurementEnabled", json!(false)),
            ("GenAiDefaultSettings", json!(2)),
            ("HelpMeWriteSettings", json!(2)),
            ("NetworkPredictionOptions", json!(2)),
            ("RestoreOnStartup", json!(1)),
            ("NTPContentSuggestionsEnabled", json!(false)),
            ("NTPCardsVisible", json!(false)),
            ("NTPCustomBackgroundEnabled", json!(false)),
            ("ShowAppsShortcutInBookmarkBar", json!(false)),
            ("BookmarkBarEnabled", json!(false)),
            ("DefaultBrowserSettingEnabled", json!(false)),
            ("BlockThirdPartyCookies", json!(true)),
            ("ChromeVariations", json!(2)),
            ("EnableMediaRouter", json!(false)),
            ("PasswordLeakDetectionEnabled", json!(false)),
            ("SafeBrowsingExtendedReportingEnabled", json!(false)),
            ("DefaultGeolocationSetting", json!(2)),
            ("DefaultNotificationsSetting", json!(2)),
        ];
        for (k, v) in want {
            let Some(got) = obj.get(*k) else {
                panic!("policy {k} is missing");
            };
            assert_eq!(got, v, "policy {k} = {got}, want {v}");
        }
        assert!(
            CHROMIUM_PRIVACY_CMD.contains("/etc/chromium/policies/managed")
                && CHROMIUM_PRIVACY_CMD.contains("/etc/opt/chrome/policies/managed"),
            "chromium privacy command = {CHROMIUM_PRIVACY_CMD:?}, want both policy directories"
        );
        // The graph carries the policy way for both Chromium and Google
        // Chrome, run by protectPrivacy (the command writes /etc/chromium and
        // /etc/opt/chrome, which Chrome reads).
        let g = seed_graph();
        for target in ["app.chromium", "app.google-chrome"] {
            let found = g.out(target, REL_DONE_BY).iter().any(|e| {
                e.meta_string("action") == "act.protect-privacy"
                    && e.meta_string("content") == CHROMIUM_PRIVACY_POLICIES
                    && e.meta_string("cmd") == CHROMIUM_PRIVACY_CMD
            });
            assert!(
                found,
                "{target} has no act.protect-privacy way carrying the hardened policy"
            );
        }
    }

    /// Running as root (a container) a Chromium/Chrome browser needs
    /// --no-sandbox to start at all; the launch command adds it only then, and
    /// only for the Chromium-family browsers
    /// (Go: `TestRootBrowserLaunchAddsNoSandbox`).
    #[test]
    fn root_browser_launch_adds_no_sandbox() {
        set_running_as_root(Some(root_no));
        assert_eq!(root_browser_flags("chromium"), "chromium --no-first-run");
        set_running_as_root(Some(root_yes));
        for (input, want) in [
            (
                "chromium",
                "chromium --no-first-run --no-sandbox --test-type",
            ),
            (
                "google-chrome",
                "google-chrome --no-first-run --no-sandbox --test-type",
            ),
            (
                "chromium --incognito",
                "chromium --incognito --no-first-run --no-sandbox --test-type",
            ),
            (
                "chromium --no-sandbox",
                "chromium --no-sandbox --no-first-run",
            ),
            (
                "chromium --test-type",
                "chromium --test-type --no-first-run --no-sandbox",
            ),
            (
                "chromium --no-first-run",
                "chromium --no-first-run --no-sandbox --test-type",
            ),
            (
                "chromium --no-first-run https://example.com",
                "chromium --no-first-run https://example.com --no-sandbox --test-type",
            ),
            (
                "chromium https://example.com",
                "chromium https://example.com --no-first-run --no-sandbox --test-type",
            ),
            ("firefox", "firefox"),
            ("nautilus", "nautilus"),
        ] {
            assert_eq!(
                root_browser_flags(input),
                want,
                "root_browser_flags({input:?})"
            );
        }
        set_running_as_root(None);
    }

    /// A fresh Chromium profile opens on the full-screen "Start Chromium"
    /// welcome screen: every launch command the engine runs carries
    /// --no-first-run so the browser opens as a usable window; the flag is
    /// never added twice and never to another program
    /// (Go: `TestBrowserLaunchSkipsFirstRunWelcome`).
    #[test]
    fn browser_launch_skips_first_run_welcome() {
        for (input, want) in [
            ("chromium", "chromium --no-first-run"),
            (
                "chromium-browser https://example.com",
                "chromium-browser https://example.com --no-first-run",
            ),
            (
                "google-chrome-stable",
                "google-chrome-stable --no-first-run",
            ),
            ("chromium --no-first-run", "chromium --no-first-run"),
            (
                "chromium --no-first-run --incognito",
                "chromium --no-first-run --incognito",
            ),
            ("firefox", "firefox"),
            ("mousepad /root/notes.txt", "mousepad /root/notes.txt"),
            (
                "exo-open --launch WebBrowser",
                "exo-open --launch WebBrowser",
            ),
        ] {
            assert_eq!(
                browser_launch_flags(input),
                want,
                "browser_launch_flags({input:?})"
            );
        }
        // The open-website ways (the program's command with the address) carry
        // the flag too, root or not, so a fresh install opens the site.
        set_running_as_root(Some(root_no));
        for (input, want) in [
            ("chromium {url}", "chromium {url} --no-first-run"),
            ("google-chrome {url}", "google-chrome {url} --no-first-run"),
        ] {
            assert_eq!(
                root_browser_flags(input),
                want,
                "not root, site way {input:?}"
            );
        }
        set_running_as_root(None);
    }
}
