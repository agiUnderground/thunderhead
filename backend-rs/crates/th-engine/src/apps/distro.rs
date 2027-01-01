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
        assert_eq!(distro_family_from_os_release("NAME=\"Ubuntu\"\nID=ubuntu\nID_LIKE=debian\n"), "distro.ubuntu");
        assert_eq!(distro_family_from_os_release("ID=linuxmint\nID_LIKE=\"ubuntu debian\"\n"), "distro.ubuntu");
        assert_eq!(distro_family_from_os_release("ID=debian\n"), "distro.debian");
        assert_eq!(distro_family_from_os_release("ID=kali\nID_LIKE=debian\n"), "distro.debian");
        assert_eq!(distro_family_from_os_release("ID=fedora\n"), "distro.fedora");
        assert_eq!(distro_family_from_os_release("ID=\"rocky\"\nID_LIKE=\"rhel centos fedora\"\n"), "distro.fedora");
        assert_eq!(distro_family_from_os_release("ID=arch\n"), "distro.arch");
        assert_eq!(distro_family_from_os_release("ID=manjaro\nID_LIKE=arch\n"), "distro.arch");
        assert_eq!(distro_family_from_os_release("ID=opensuse-tumbleweed\nID_LIKE=\"opensuse suse\"\n"), "distro.opensuse");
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
