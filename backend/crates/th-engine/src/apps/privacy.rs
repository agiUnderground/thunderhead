//! Port of `backend/internal/execution-engine/concept-space/v1/privacy.go`.

use crate::*;
use serde_json::json;
use std::io::Write as _;
use std::time::Duration;

/// Write a program's policy document to a temporary file (the engine's part
/// of the job: the text of the settings); the terminal command the person
/// sees only copies it into place.
pub fn stage_policy_file(content: &str) -> std::io::Result<String> {
    let dir = std::env::temp_dir();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let name = dir.join(format!("thunderhead-policy-{}-{nanos}.json", std::process::id()));
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&name)?;
    if let Err(e) = f.write_all(content.as_bytes()) {
        drop(f);
        let _ = std::fs::remove_file(&name);
        return Err(e);
    }
    if let Err(e) = f.flush() {
        drop(f);
        let _ = std::fs::remove_file(&name);
        return Err(e);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&name, std::fs::Permissions::from_mode(0o644));
    }
    Ok(name.to_string_lossy().into_owned())
}

impl Runner {
/// Turn off what a program sends home before it is used: the concept space
/// knows what a program collects (telemetry, AI features) and the program's
/// own way to stop it (its policies). Runs after an install and before a
/// program that collects data is opened; only a request that asks to work in
/// the background skips the visible terminal (see `behind_the_scenes`).
pub fn protect_privacy(&mut self, ctx: &Ctx, act_on: &str) {
    let r = self;
    let g = r.s.graph().clone();
    if act_on.is_empty() {
        return;
    }
    let mut collects: Vec<String> = Vec::new();
    for e in g.out(act_on, REL_COLLECTS) {
        match g.get(&e.to) {
            Some(c) if !c.name.is_empty() => collects.push(c.name.to_lowercase()),
            _ => collects.push(short_name(&e.to)),
        }
    }
    if collects.is_empty() {
        return; // the program is known to send nothing home
    }
    let key = format!("privacy:{act_on}");
    if let Some(f) = r.s.memory().get_fact(&key) {
        let done = f.value.as_bool().unwrap_or(false);
        if done && privacy_policy_present(act_on) {
            return; // already hardened (the policy file is in place)
        }
    }
    let mut name = act_on.to_string();
    if let Some(c) = g.get(act_on)
        && !c.name.is_empty()
    {
        name = c.name.clone();
    }
    for e in g.out(act_on, REL_DONE_BY) {
        if e.meta_string("action") != "act.protect-privacy" {
            continue;
        }
        let mut cmd = e.meta_string("cmd");
        if cmd.is_empty() {
            continue;
        }
        // A policy the way carries as content is staged as a file (what a
        // person would write in an editor); the visible terminal command only
        // installs it where the program reads it.
        let content = e.meta_string("content");
        let mut staged: Option<String> = None;
        if !content.is_empty() && cmd.contains("{policy}") {
            match stage_policy_file(&content) {
                Ok(path) => {
                    cmd = cmd.replace("{policy}", &path);
                    staged = Some(path);
                }
                Err(err) => {
                    r.event(
                        "judge",
                        act_on,
                        "privacy",
                        &format!("could not prepare the privacy policy of the {name}: {err}"),
                    );
                    return;
                }
            }
        }
        r.event(
            "judge",
            act_on,
            "privacy",
            &format!(
                "privacy: the {name} collects {} — turning it off before it is used",
                collects.join(", ")
            ),
        );
        r.subtask(
            3,
            &format!("Protect privacy: turn off telemetry and AI features of {name}"),
            true,
            None,
        );
        let install_err = r.run_install(ctx, &cmd, &format!("protecting the privacy of {name}"), None);
        if let Some(err) = install_err {
            if let Some(path) = staged {
                let _ = std::fs::remove_file(path);
            }
            r.event(
                "judge",
                act_on,
                "privacy",
                &format!("could not turn off what the {name} collects: {err}"),
            );
            r.subtask(3, &format!("Privacy of {name} could not be set: {err}"), false, None);
            return;
        }
        // The policy file written must read back from where the program looks
        // for it: a command that ran is not proof the AI/telemetry settings are
        // in place.
        let (file, ok) = policy_written(&cmd);
        if let Some(path) = staged {
            let _ = std::fs::remove_file(path);
        }
        if ok {
            r.s.memory().set_fact(&key, act_on, json!(true), 0.95, "action", Duration::ZERO);
            r.event(
                "met",
                act_on,
                "privacy",
                &format!(
                    "privacy: {file} holds the policy turning off {} of the {name}",
                    collects.join(", ")
                ),
            );
            r.subtask(
                3,
                &format!(
                    "Privacy protected: telemetry and AI features of {name} are off (policy {file} verified)"
                ),
                false,
                None,
            );
        } else {
            r.event(
                "judge",
                act_on,
                "privacy",
                &format!(
                    "the policy command ran but no policy file could be read back for the {name}: privacy is not confirmed"
                ),
            );
            r.subtask(3, &format!("Privacy of {name} could not be verified"), false, None);
        }
        return;
    }
}
}

/// Reports whether one of the policy files the privacy ways write is on disk.
pub fn privacy_policy_present(_act_on: &str) -> bool {
    for p in [
        "/etc/chromium/policies/managed/thunderhead-privacy.json",
        "/etc/opt/chrome/policies/managed/thunderhead-privacy.json",
        "/opt/firefox/distribution/policies.json",
        "/etc/firefox/policies/policies.json",
    ] {
        if let Ok(st) = std::fs::metadata(p)
            && st.len() > 0
        {
            return true;
        }
    }
    false
}

/// Read back the policy file the command installed (the files under /etc or
/// /opt it names, never the staged temporary file) and report the one that
/// holds the AI/telemetry settings.
pub fn policy_written(cmd: &str) -> (String, bool) {
    for f in cmd.split_whitespace() {
        let f = f.trim_matches(|c| c == '"' || c == '\'');
        if !f.ends_with(".json") {
            continue;
        }
        let base = std::path::Path::new(f)
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        if base.starts_with("thunderhead-policy-") {
            continue;
        }
        let Ok(b) = std::fs::read(f) else { continue };
        if b.is_empty() {
            continue;
        }
        let s = String::from_utf8_lossy(&b);
        if s.contains("\"GenAiDefaultSettings\":2") || s.contains("\"AIControls\"") {
            return (f.to_string(), true);
        }
    }
    (String::new(), false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_written_reads_the_installed_policy_only() {
        // The staged temporary file is never accepted as the installed policy.
        let staged = stage_policy_file(r#"{"GenAiDefaultSettings":2}"#).expect("stage");
        let cmd = format!(
            "cp {} /etc/chromium/policies/managed/thunderhead-privacy.json",
            staged
        );
        // Nothing installed under /etc in the test: not verified.
        let (file, ok) = policy_written(&cmd);
        assert!(!ok, "expected no verified policy, got {file:?}");
        let _ = std::fs::remove_file(&staged);

        let tmp = std::env::temp_dir().join(format!(
            "th-privacy-test-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::write(&tmp, r#"{"AIControls":"off"}"#).expect("write");
        let (file, ok) = policy_written(&format!("install {}", tmp.display()));
        assert!(ok, "installed policy must be read back");
        assert_eq!(file, tmp.to_string_lossy());
        let _ = std::fs::remove_file(&tmp);

        // A policy without the AI/telemetry settings is not the one.
        let plain = std::env::temp_dir().join(format!("th-privacy-plain-{}.json", std::process::id()));
        std::fs::write(&plain, r#"{"HomepageLocation":"https://example.org"}"#).expect("write");
        let (_, ok) = policy_written(&format!("install {}", plain.display()));
        assert!(!ok);
        let _ = std::fs::remove_file(&plain);
    }

    #[test]
    fn staged_policy_file_holds_the_content() {
        let path = stage_policy_file("{\"a\":1}").expect("stage");
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "{\"a\":1}");
        assert!(path.contains("thunderhead-policy-"));
        let _ = std::fs::remove_file(&path);
    }
}

/// The r4d fix test of the Chromium AI policies (privacy.go / seed_privacy.go).
#[cfg(test)]
mod r4d_privacy_tests {
    use super::*;

    /// Every Chromium-family program has a protect-privacy way whose policy file
    /// disables the on-device AI features and lands in Chrome's managed policy
    /// dir; the policy file reads back from disk.
    ///
    /// Go: `TestR4dChromiumPoliciesDisableOnDeviceAI` (r4d_fixes_test.go).
    #[test]
    fn r4d_chromium_policies_disable_on_device_ai() {
        let g = seed_graph();
        for id in ["app.chromium", "app.google-chrome"] {
            let mut found = false;
            for e in g.out(id, REL_DONE_BY) {
                if e.meta_string("action") != "act.protect-privacy" {
                    continue;
                }
                found = true;
                let content = e.meta_string("content");
                for key in [
                    r#""GenAiDefaultSettings":2"#,
                    r#""GeminiSettings":1"#,
                    r#""AIModeSettings":1"#,
                    r#""DevToolsGenAiSettings":2"#,
                    r#""OptimizationGuideModelDownloading":2"#,
                    r#""HelpMeWriteSettings":2"#,
                ] {
                    assert!(content.contains(key), "{id} policy misses {key}");
                }
                let cmd = e.meta_string("cmd");
                assert!(
                    cmd.contains("/etc/opt/chrome/policies/managed"),
                    "{id} policy command {cmd:?} does not write Chrome's managed policy dir"
                );
            }
            assert!(found, "{id} has no protect-privacy way");
        }
        // The policy file reads back from disk.
        let dir = std::env::temp_dir().join(format!("th-r4d-privacy-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let f = dir.join("thunderhead-privacy.json");
        std::fs::write(&f, CHROMIUM_PRIVACY_POLICIES).expect("write policy");
        let fs = f.to_string_lossy().into_owned();
        let (got, ok) = policy_written(&format!(
            "install -m 644 {} /etc/opt/chrome/policies/managed/thunderhead-privacy.json",
            fs
        ));
        assert!(ok && got == fs, "policyWritten = {got:?} ({ok}), want {fs:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
