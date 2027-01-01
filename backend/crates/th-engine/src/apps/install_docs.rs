//! Port of `backend/internal/execution-engine/concept-space/v1/install_docs.go`.
//!
//! Installing a program the space has no table entry for: "install docker"
//! is not a package name to guess. A person who does not know the install way
//! searches the web for the subject, finds its official website, goes to its
//! Docs / Documentation / Installation / Get Started link and follows the
//! documented steps for this computer. The engine does the same: Wikipedia
//! names the official site, the site's own docs link is followed, and the
//! install commands printed there are read and run in the visible terminal —
//! never "apt install <word>".

use crate::*;

use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;

// ---- HTML reading ----------------------------------------------------------

static RE_HTML_STYLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?is)<(script|style|noscript)[^>]*>.*?</(script|style|noscript)>")
        .expect("valid regex")
});
static RE_HTML_TAG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)<[^>]+>").expect("valid regex"));
static RE_HTML_LINK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)<a\b[^>]*href\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))[^>]*>(.*?)</a>"#)
        .expect("valid regex")
});
static RE_HTML_PRE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?is)<pre[^>]*>(.*?)</pre>").expect("valid regex"));
static RE_HTML_CODE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?is)<code[^>]*>(.*?)</code>").expect("valid regex"));
static RE_LINE_SPAN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)<span[^>]*class=["']?line["']?[^>]*>"#).expect("valid regex")
});
static RE_SHELL_LINES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?im)^\s*(?:sudo\s+)?(?:DEBIAN_FRONTEND=\S+\s+)?(?:curl|wget|apt-get|apt|dnf|yum|pacman|zypper|snap|bash|sh)\b[^\n]*$")
        .expect("valid regex")
});
static RE_HEREDOC: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"<<-?\s*['"]?([A-Za-z_][A-Za-z0-9_]*)['"]?"#).expect("valid regex")
});
static RE_URL_IN_COMMAND: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"https?://[^\s"'<>|]+"#).expect("valid regex"));
static RE_URL_NO_SPACE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"https?://\S+").expect("valid regex"));

/// Decodes HTML character references (`&amp;`, `&lt;`, `&#39;`, `&#x27;` …)
/// the way Go's `html.UnescapeString` does for the entities a documentation
/// page prints.
pub fn html_unescape(raw: &str) -> String {
    if !raw.contains('&') {
        return raw.to_string();
    }
    let bytes: Vec<char> = raw.chars().collect();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0usize;
    while i < bytes.len() {
        let c = bytes[i];
        if c != '&' {
            out.push(c);
            i += 1;
            continue;
        }
        // A character reference ends at the next ';' within a short window.
        let mut j = i + 1;
        let mut found: Option<(String, usize)> = None;
        while j < bytes.len() && j - i <= 32 {
            if bytes[j] == ';' {
                let name: String = bytes[i + 1..j].iter().collect();
                found = Some((name, j + 1));
                break;
            }
            if !bytes[j].is_ascii_alphanumeric() && bytes[j] != '#' {
                break;
            }
            j += 1;
        }
        let Some((name, next)) = found else {
            out.push(c);
            i += 1;
            continue;
        };
        let decoded = if let Some(num) = name.strip_prefix('#') {
            let v = if let Some(hex) = num.strip_prefix('x').or_else(|| num.strip_prefix('X')) {
                u32::from_str_radix(hex, 16).ok()
            } else {
                num.parse::<u32>().ok()
            };
            v.and_then(char::from_u32)
        } else {
            named_entity(&name)
        };
        match decoded {
            Some(ch) => {
                out.push(ch);
                i = next;
            }
            None => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

/// The named HTML entities a documentation page uses.
fn named_entity(name: &str) -> Option<char> {
    Some(match name {
        "amp" | "AMP" => '&',
        "lt" | "LT" => '<',
        "gt" | "GT" => '>',
        "quot" | "QUOT" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "copy" | "COPY" => '©',
        "reg" | "REG" => '®',
        "trade" => '™',
        "mdash" => '—',
        "ndash" => '–',
        "hellip" => '…',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "laquo" => '«',
        "raquo" => '»',
        "times" => '×',
        "divide" => '÷',
        "middot" => '·',
        "bull" => '•',
        "deg" => '°',
        "plusmn" => '±',
        "rarr" => '→',
        "larr" => '←',
        "uarr" => '↑',
        "darr" => '↓',
        "euro" => '€',
        "pound" => '£',
        "yen" => '¥',
        "cent" => '¢',
        "sect" => '§',
        "para" => '¶',
        "shy" => '\u{ad}',
        "ensp" => '\u{2002}',
        "emsp" => '\u{2003}',
        "thinsp" => '\u{2009}',
        "zwnj" => '\u{200c}',
        "zwj" => '\u{200d}',
        _ => return None,
    })
}

/// Reads the href of a [`RE_HTML_LINK`] match (quoted or bare attribute).
pub fn link_href(m: &regex::Captures) -> String {
    for i in 1..=3 {
        if let Some(g) = m.get(i) {
            let t = g.as_str().trim();
            if !t.is_empty() {
                return html_unescape(t);
            }
        }
    }
    String::new()
}

/// The visible text of a [`RE_HTML_LINK`] match.
pub fn link_text(m: &regex::Captures) -> String {
    match m.get(4) {
        Some(g) => html_to_text(g.as_str()),
        None => String::new(),
    }
}

/// Strips tags and decodes entities.
pub fn html_to_text(raw: &str) -> String {
    let raw = RE_HTML_STYLE.replace_all(raw, " ");
    let raw = RE_HTML_TAG.replace_all(&raw, " ");
    html_unescape(raw.trim()).trim().to_string()
}

// ---- The docs link and the install plans -----------------------------------

/// Reads an official website and returns the URL of its documentation /
/// installation / get-started page.
pub fn find_install_docs_link(ctx: &Ctx, official: &str) -> anyhow::Result<String> {
    let raw = wiki_get(ctx, official)?;
    let base = parse_url(official).ok_or_else(|| anyhow::anyhow!("invalid URL {official:?}"))?;
    let page = String::from_utf8_lossy(&raw).to_string();
    let mut best = String::new();
    let mut best_score = 0i32;
    for m in RE_HTML_LINK.captures_iter(&page) {
        let href = link_href(&m);
        let text = link_text(&m).trim().to_lowercase();
        if href.is_empty()
            || href.starts_with('#')
            || href.starts_with("mailto:")
            || href.starts_with("javascript:")
        {
            continue;
        }
        let Some(u) = base.resolve(&href) else {
            continue;
        };
        if u.host.is_empty() || (u.scheme != "http" && u.scheme != "https") {
            continue;
        }
        if registrable_domain(&u.host.to_lowercase())
            != registrable_domain(&base.host.to_lowercase())
        {
            continue;
        }
        let path = u.path.to_lowercase();
        let host = u.host.to_lowercase();
        let hay = format!("{text} {path}");
        let mut score = 0i32;
        if host.starts_with("docs.") || path.starts_with("/docs") || path.contains("/docs") {
            score += 70;
        } else if path.contains("install")
            || path.contains("get-started")
            || path.contains("get_started")
            || path.contains("download")
        {
            score += 50;
        } else if hay.contains("documentation") || hay.contains("docs") || hay.contains("install") {
            score += 25;
        } else if hay.contains("get started") || hay.contains("get docker") {
            score += 25;
        }
        if hay.contains("linux") {
            score += 10;
        }
        for bad in [
            "request",
            "pricing",
            "contact",
            "sales",
            "signup",
            "sign-up",
            "login",
            "signin",
            "onboarding",
            "demo",
            "trial",
            "support",
            "blog",
            "careers",
            "legal",
            "sandbox",
        ] {
            if path.contains(bad) || text.contains(bad) {
                score -= 80;
                break;
            }
        }
        if score <= 0 {
            continue;
        }
        let abs = u.string();
        if abs == official || abs.trim_end_matches('/') == official.trim_end_matches('/') {
            continue;
        }
        if score > best_score {
            best = abs;
            best_score = score;
        }
    }
    Ok(best)
}

/// One documented way to install a program: the commands the documentation
/// page lists, in order (the "Install using the repository" steps: key →
/// repository → apt update → install), or a single convenience command
/// ("curl -fsSL https://get.docker.com | sh").
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InstallPlan {
    /// Shell commands, in order.
    pub steps: Vec<String>,
    /// "the repository steps" / "the convenience script" / ...
    pub label: String,
}

impl InstallPlan {
    /// One line describing the plan: its steps joined ("a; b; c"), clipped
    /// when long.
    pub fn summary(&self) -> String {
        let parts: Vec<String> = self.steps.iter().map(|st| first_line_of(st)).collect();
        let out = parts.join("; ");
        if out.chars().count() > 360 {
            format!("{}…", out.chars().take(360).collect::<String>())
        } else {
            out
        }
    }
}

/// The first line of a command, with " …" when the command goes on.
pub fn first_line_of(s: &str) -> String {
    if let Some(i) = s.find('\n') {
        return format!("{} …", s[..i].trim());
    }
    s.trim().to_string()
}

/// One `<pre>`/`<code>` block of a documentation page read as the shell
/// commands it lists, in order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DocsBlock {
    /// The block's shell commands, in order.
    pub steps: Vec<String>,
}

/// Reports whether `word` is one of the first words of the lines of a
/// documentation page's command block (`docsCommandWords`). A line that
/// starts with anything else is prose (or the output a command printed) and
/// ends the block's commands.
fn is_docs_command_word(word: &str) -> bool {
    matches!(
        word,
        "apt"
            | "apt-get"
            | "dnf"
            | "yum"
            | "pacman"
            | "zypper"
            | "snap"
            | "flatpak"
            | "add-apt-repository"
            | "dpkg"
            | "rpm"
            | "install"
            | "mkdir"
            | "curl"
            | "wget"
            | "tee"
            | "chmod"
            | "chown"
            | "echo"
            | "printf"
            | "sh"
            | "bash"
            | "gpg"
            | "apt-key"
            | "systemctl"
            | "usermod"
            | "groupadd"
            | "newgrp"
            | "tar"
            | "unzip"
            | "export"
            | "source"
            | "cd"
            | "rm"
            | "cp"
            | "mv"
            | "ln"
            | "set"
            | "cat"
    )
}

/// Reports whether a line of a docs block is a shell command rather than
/// prose or command output.
pub fn looks_like_shell_command(line: &str) -> bool {
    let mut fields = line.split_whitespace();
    let Some(first) = fields.next() else {
        return false;
    };
    let mut word = first.trim_matches(|c| c == '"' || c == '\'');
    if let Some(i) = word.find('=') {
        if i > 0 {
            if i == word.len() - 1 {
                return false; // "Types:" style prose is not "VAR=value cmd"
            }
            word = &word[..i]; // VAR=value cmd
        }
    }
    if is_docs_command_word(word) {
        return true;
    }
    // A pipeline, a chain or a redirect ("… | sh", "… && …", "… > /dev/null")
    // is a command whatever its first word.
    line.contains(" | ") || line.contains("&&")
}

/// Returns the delimiter of the here-document the line opens ("" none):
/// `tee /etc/apt/sources.list.d/docker.sources <<EOF` → `EOF`.
pub fn heredoc_delim(line: &str) -> String {
    match RE_HEREDOC.captures(line) {
        Some(m) => m[1].to_string(),
        None => String::new(),
    }
}

/// Reads one docs block as the shell commands it lists: the "$ " prompt and
/// a leading "sudo" are dropped (the command runs in a root shell or through
/// the terminal as the user), comment lines are skipped, a backslash
/// continues the command on the next line, and a here-document
/// ("tee file <<EOF … EOF") is one step whose lines are kept. Reading stops
/// at the first line that is not a command (the output a command printed).
pub fn block_steps(block: &str) -> Vec<String> {
    let mut steps: Vec<String> = Vec::new();
    let normalized = block.replace("\r\n", "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    let mut i = 0usize;
    while i < lines.len() {
        let mut line = lines[i].trim().to_string();
        if line.is_empty() || line.starts_with('#') {
            i += 1;
            continue;
        }
        let stripped = line
            .strip_prefix("$ ")
            .map(str::to_string)
            .unwrap_or(line.clone());
        let stripped = stripped
            .strip_prefix('$')
            .map(str::to_string)
            .unwrap_or(stripped);
        line = stripped.trim().to_string();
        if line.is_empty() || line.starts_with('#') {
            i += 1;
            continue;
        }
        while line.ends_with('\\') && i + 1 < lines.len() {
            i += 1;
            let head = line
                .strip_suffix('\\')
                .unwrap_or(&line)
                .trim_end_matches([' ', '\t']);
            line = format!("{} {}", head, lines[i].trim());
        }
        if line.to_lowercase().starts_with("sudo ") {
            line = line[5..].trim().to_string();
        }
        let delim = heredoc_delim(&line);
        if !delim.is_empty() {
            let mut body: Vec<String> = vec![line.clone()];
            let mut closed = false;
            while i + 1 < lines.len() {
                i += 1;
                let l = lines[i].trim_end_matches([' ', '\t']).to_string();
                body.push(l.clone());
                if l.trim() == delim {
                    closed = true;
                    break;
                }
            }
            if !closed {
                return Vec::new();
            }
            steps.push(body.join("\n"));
            i += 1;
            continue;
        }
        if !looks_like_shell_command(&line) {
            break;
        }
        steps.push(line);
        i += 1;
    }
    steps
}

/// Reads the command blocks a documentation page prints, in document order,
/// each block being one "run these commands" list. A block's text is repeated
/// once per `<pre>` and once per `<code>` inside it: identical neighbours are
/// folded into one.
pub fn docs_blocks(page: &str) -> Vec<DocsBlock> {
    let mut out: Vec<DocsBlock> = Vec::new();
    for re in [&*RE_HTML_PRE, &*RE_HTML_CODE] {
        for m in re.captures_iter(page) {
            let Some(inner) = m.get(1) else { continue };
            let mut raw = RE_LINE_SPAN.replace_all(inner.as_str(), "\n").to_string();
            raw = raw
                .replace("<br>", "\n")
                .replace("<br/>", "\n")
                .replace("<br />", "\n");
            raw = RE_HTML_TAG.replace_all(&raw, "").to_string();
            let block = html_unescape(&raw).replace("\\n", "\n");
            let steps = block_steps(&block);
            if steps.is_empty() {
                continue;
            }
            if let Some(last) = out.last()
                && last.steps.join("\n") == steps.join("\n")
            {
                continue;
            }
            out.push(DocsBlock { steps });
        }
    }
    out
}

/// Reports whether a documented command is a package install.
pub fn is_install_step(cmd: &str) -> bool {
    let low = cmd.trim().to_lowercase();
    for pre in [
        "apt-get install",
        "apt install",
        "dnf install",
        "yum install",
        "pacman -s",
        "zypper install",
        "snap install",
        "flatpak install",
    ] {
        if low.starts_with(pre) {
            return true;
        }
    }
    false
}

/// Reports whether a block configures a package repository (a signing key, an
/// apt source list, a yum repo file): the steps a "install using the
/// repository" section prints before the install command.
pub fn block_sets_up_repo(b: &DocsBlock) -> bool {
    if b.steps.is_empty() {
        return false;
    }
    // A block that only installs packages (no repository file written) is
    // not a repository setup ("apt install ca-certificates curl" alone).
    for st in &b.steps {
        let low = st.to_lowercase();
        if low.contains("/etc/apt/")
            || low.contains("sources.list")
            || low.contains("keyring")
            || low.contains("apt-key")
            || low.contains("yum.repos.d")
            || low.contains("gpg --dearmor")
            || low.contains("repo.d")
        {
            return true;
        }
    }
    false
}

/// Returns the https URL a documented command downloads from.
pub fn url_in_command(cmd: &str) -> String {
    RE_URL_IN_COMMAND
        .find(cmd)
        .map(|m| m.as_str().to_string())
        .unwrap_or_default()
}

/// Turns the command blocks a docs page prints into the ways it documents to
/// install `name`, in the order they are followed:
///
///  1. the multi-step repository install — the source/key steps printed right
///     before the install command that names the program;
///  2. the convenience script (curl -o file; sh file → curl -fsSL … | sh);
///  3. a single documented command naming the program.
///
/// Duplicates are dropped.
pub fn install_plans_from_blocks(blocks: &[DocsBlock], name: &str) -> Vec<InstallPlan> {
    let low_name = name.trim().to_lowercase();
    let mut repo: Vec<InstallPlan> = Vec::new();
    let mut conv: Vec<InstallPlan> = Vec::new();
    let mut single: Vec<InstallPlan> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let add = |dst: &mut Vec<InstallPlan>,
               p: InstallPlan,
               seen: &mut std::collections::HashSet<String>| {
        let key = p.steps.join("\n");
        if p.steps.is_empty() || !seen.insert(key) {
            return;
        }
        dst.push(p);
    };
    for (i, b) in blocks.iter().enumerate() {
        for (j, st) in b.steps.iter().enumerate() {
            // 1/3. the install command that names the program.
            if is_install_step(st) && (low_name.is_empty() || st.to_lowercase().contains(&low_name))
            {
                if b.steps.len() > 1 {
                    // The block itself is the "run these commands" list.
                    add(
                        &mut repo,
                        InstallPlan {
                            steps: b.steps.clone(),
                            label: "the documented steps".to_string(),
                        },
                        &mut seen,
                    );
                } else if i > 0 && block_sets_up_repo(&blocks[i - 1]) {
                    // The repository is set up in the block printed just
                    // before the install: the section's steps are one way.
                    let mut steps = blocks[i - 1].steps.clone();
                    steps.push(st.clone());
                    add(
                        &mut repo,
                        InstallPlan {
                            steps,
                            label: "the repository steps".to_string(),
                        },
                        &mut seen,
                    );
                } else {
                    add(
                        &mut single,
                        InstallPlan {
                            steps: vec![st.clone()],
                            label: "the documented command".to_string(),
                        },
                        &mut seen,
                    );
                }
            }
            // 2. the convenience script.
            let low = st.to_lowercase();
            if low.contains("--dry-run") {
                continue;
            }
            if low.contains("| sh") || low.contains("| bash") {
                let u = url_in_command(st);
                if !u.is_empty() {
                    add(
                        &mut conv,
                        InstallPlan {
                            steps: vec![format!("curl -fsSL {u} | sh")],
                            label: "the convenience script".to_string(),
                        },
                        &mut seen,
                    );
                }
                continue;
            }
            if (low.starts_with("curl ") || low.starts_with("wget ")) && j + 1 < b.steps.len() {
                let nxt = b.steps[j + 1].to_lowercase();
                if (nxt.starts_with("sh ") || nxt.starts_with("bash "))
                    && !nxt.contains("--dry-run")
                {
                    let u = url_in_command(st);
                    if !u.is_empty() {
                        add(
                            &mut conv,
                            InstallPlan {
                                steps: vec![format!("curl -fsSL {u} | sh")],
                                label: "the convenience script".to_string(),
                            },
                            &mut seen,
                        );
                    }
                }
            }
        }
    }
    // The get.docker.com script comes before a test-channel one
    // (test.docker.com), and a test channel is only a last resort: it
    // installs the test build.
    let real: Vec<InstallPlan> = conv
        .iter()
        .filter(|p| {
            !p.steps
                .first()
                .map(|s| s.contains("test."))
                .unwrap_or(false)
        })
        .cloned()
        .collect();
    if !real.is_empty() {
        conv = real;
    }
    conv.sort_by_key(|p| !p.steps.first().map(|s| s.contains("get.")).unwrap_or(false));
    let mut out: Vec<InstallPlan> = Vec::new();
    out.extend(repo);
    out.extend(conv);
    out.extend(single);
    out
}

/// Follows the install links printed on a docs page to the per-system install
/// page (Ubuntu, Debian, Linux) or a generic install page and returns the
/// plans it documents.
pub fn install_plans_from_page_links(
    ctx: &Ctx,
    docs_url: &str,
    page: &str,
    name: &str,
) -> Vec<InstallPlan> {
    let Some(base) = parse_url(docs_url) else {
        return Vec::new();
    };
    if base.host.is_empty() {
        return Vec::new();
    }
    let fam = host_distro_family();
    let want: Vec<&str> = match fam.as_str() {
        "debian" => vec!["ubuntu", "debian", "linux"],
        "fedora" => vec!["fedora", "rhel", "centos", "linux"],
        _ => vec!["linux"],
    };
    let links: Vec<(String, String)> = RE_HTML_LINK
        .captures_iter(page)
        .map(|m| (link_href(&m), link_text(&m)))
        .collect();
    let same_domain = |u: &Url| -> bool {
        u.host != ""
            && (u.scheme == "http" || u.scheme == "https")
            && registrable_domain(&u.host.to_lowercase())
                == registrable_domain(&base.host.to_lowercase())
    };
    let try_url = |u: &Url| -> Vec<InstallPlan> {
        if let Ok(sub) = wiki_get(ctx, &u.string()) {
            return install_plans_from_blocks(&docs_blocks(&String::from_utf8_lossy(&sub)), name);
        }
        Vec::new()
    };
    // 1. the page for this computer's distribution family.
    for w in &want {
        for (href, text) in &links {
            let Some(u) = base.resolve(href) else {
                continue;
            };
            if !same_domain(&u) {
                continue;
            }
            let hay = format!("{} {}", u.path, text).to_lowercase();
            if hay.contains(w) && hay.contains("install") {
                let plans = try_url(&u);
                if !plans.is_empty() {
                    return plans;
                }
            }
        }
    }
    // 2. a generic install page ("Install Docker Engine", /engine/install/).
    for (href, text) in &links {
        let Some(u) = base.resolve(href) else {
            continue;
        };
        if !same_domain(&u) {
            continue;
        }
        let hay = format!("{} {}", u.path, text).to_lowercase();
        if hay.contains("install") {
            let plans = try_url(&u);
            if !plans.is_empty() {
                return plans;
            }
        }
    }
    Vec::new()
}

/// The well-known documentation paths on the same host tried when a page
/// prints no install command (Docker's `docs.docker.com/engine/install/`).
const DOCS_PATHS: &[&str] = &[
    "/engine/install/",
    "/install/",
    "/installation/",
    "/get-started/",
    "/docs/install/",
];

/// Reads the install documentation of a program and returns the ways the
/// pages document, in order of preference: the page itself, then the
/// well-known documentation paths on the same host, then the install links it
/// prints (the per-system install page). The first page that documents an
/// install of the program wins — a landing page with code samples of its own
/// (docker run hello-world) is not an install command and is skipped.
pub fn documented_install_plans(ctx: &Ctx, docs_url: &str, name: &str) -> Vec<InstallPlan> {
    let Ok(raw) = wiki_get(ctx, docs_url) else {
        return Vec::new();
    };
    let page = String::from_utf8_lossy(&raw).to_string();
    let plans = install_plans_from_blocks(&docs_blocks(&page), name);
    if !plans.is_empty() {
        return plans;
    }
    if let Some(u) = parse_url(docs_url)
        && !u.host.is_empty()
    {
        for p in DOCS_PATHS {
            let mut c = u.clone();
            c.path = (*p).to_string();
            c.query.clear();
            c.fragment.clear();
            if c.string() == docs_url {
                continue;
            }
            let Ok(sub) = wiki_get(ctx, &c.string()) else {
                continue;
            };
            let sub_page = String::from_utf8_lossy(&sub).to_string();
            let plans = install_plans_from_blocks(&docs_blocks(&sub_page), name);
            if !plans.is_empty() {
                return plans;
            }
            let plans = install_plans_from_page_links(ctx, &c.string(), &sub_page, name);
            if !plans.is_empty() {
                return plans;
            }
        }
    }
    install_plans_from_page_links(ctx, docs_url, &page, name)
}

/// Reads a documentation page for the shell commands that install the program
/// on this computer. One level of "linux"/"ubuntu"/"debian" link inside the
/// docs is followed when the page itself prints no command.
pub fn documented_install_commands(ctx: &Ctx, docs_url: &str) -> Vec<String> {
    let Ok(raw) = wiki_get(ctx, docs_url) else {
        return Vec::new();
    };
    let page = String::from_utf8_lossy(&raw).to_string();
    let cmds = install_commands_from_page(&page);
    if !cmds.is_empty() {
        return cmds;
    }
    // A documentation site is often a single-page app whose front page holds
    // no links in its HTML: the well-known documentation paths on the same
    // host are tried (Docker's docs.docker.com/engine/install/).
    if let Some(u) = parse_url(docs_url)
        && !u.host.is_empty()
    {
        for p in DOCS_PATHS {
            let mut c = u.clone();
            c.path = (*p).to_string();
            c.query.clear();
            c.fragment.clear();
            if c.string() == docs_url {
                continue;
            }
            let Ok(sub) = wiki_get(ctx, &c.string()) else {
                continue;
            };
            let sub_page = String::from_utf8_lossy(&sub).to_string();
            let cmds = install_commands_from_page(&sub_page);
            if !cmds.is_empty() {
                return cmds;
            }
            let cmds = install_commands_from_page_links(ctx, &c.string(), &sub_page);
            if !cmds.is_empty() {
                return cmds;
            }
        }
    }
    install_commands_from_page_links(ctx, docs_url, &page)
}

/// Follows the install links printed on a docs page: the per-system install
/// page (Ubuntu, Debian, Linux) or a generic install page (Docker's "Install
/// Docker Engine").
pub fn install_commands_from_page_links(ctx: &Ctx, docs_url: &str, page: &str) -> Vec<String> {
    let Some(base) = parse_url(docs_url) else {
        return Vec::new();
    };
    let fam = host_distro_family();
    let want: Vec<&str> = match fam.as_str() {
        "debian" => vec!["ubuntu", "debian", "linux"],
        "fedora" => vec!["fedora", "rhel", "centos", "linux"],
        _ => vec!["linux"],
    };
    let links: Vec<(String, String)> = RE_HTML_LINK
        .captures_iter(page)
        .map(|m| (link_href(&m), link_text(&m)))
        .collect();
    let try_url = |u: &Url| -> Vec<String> {
        if let Ok(sub) = wiki_get(ctx, &u.string()) {
            return install_commands_from_page(&String::from_utf8_lossy(&sub));
        }
        Vec::new()
    };
    let same_domain = |u: &Url| -> bool {
        u.host != ""
            && (u.scheme == "http" || u.scheme == "https")
            && registrable_domain(&u.host.to_lowercase())
                == registrable_domain(&base.host.to_lowercase())
    };
    // 1. the page for this computer's distribution family.
    for w in &want {
        for (href, text) in &links {
            let Some(u) = base.resolve(href) else {
                continue;
            };
            if !same_domain(&u) {
                continue;
            }
            let hay = format!("{} {}", u.path, text).to_lowercase();
            if hay.contains(w) && hay.contains("install") {
                let cmds = try_url(&u);
                if !cmds.is_empty() {
                    return cmds;
                }
            }
        }
    }
    // 2. a generic install page ("Install Docker Engine", /engine/install/).
    for (href, text) in &links {
        let Some(u) = base.resolve(href) else {
            continue;
        };
        if !same_domain(&u) {
            continue;
        }
        let hay = format!("{} {}", u.path, text).to_lowercase();
        if hay.contains("install") {
            let cmds = try_url(&u);
            if !cmds.is_empty() {
                return cmds;
            }
        }
    }
    Vec::new()
}

/// Picks the install command from the documentation's commands: the program's
/// own name, or the convenience script (a curl -o file followed by sh file is
/// run as the curl|sh pipe), else the first command.
pub fn choose_documented_install(cmds: &[String], name: &str) -> String {
    let low = name.to_lowercase();
    for (i, c) in cmds.iter().enumerate() {
        if c.contains("curl ")
            && c.contains("-o ")
            && i + 1 < cmds.len()
            && (cmds[i + 1].starts_with("sh ") || cmds[i + 1].starts_with("bash "))
            && let Some(m) = RE_URL_NO_SPACE.find(c)
        {
            return format!("curl -fsSL {} | sh", m.as_str());
        }
    }
    for c in cmds {
        let l = c.to_lowercase();
        if l.contains("| sh") || l.contains("| bash") || (!low.is_empty() && l.contains(&low)) {
            return c.clone();
        }
    }
    cmds.first().cloned().unwrap_or_default()
}

/// Extracts the install command(s) a docs page prints.
pub fn install_commands_from_page(page: &str) -> Vec<String> {
    // The command blocks the page prints, read as the ordered lists of
    // commands they are ("run these commands": the repository steps, the
    // install command, the convenience script).
    let mut cmds: Vec<String> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for b in docs_blocks(page) {
        for st in b.steps {
            if seen.insert(st.clone()) {
                cmds.push(st);
            }
        }
    }
    if !cmds.is_empty() {
        return cmds;
    }
    seen.clear();
    let add = |c: &str, cmds: &mut Vec<String>, seen: &mut std::collections::HashSet<String>| {
        let t = c.trim();
        let t = t.strip_suffix('\\').unwrap_or(t);
        let c = t.trim();
        let c = c.strip_prefix("$ ").unwrap_or(c);
        if c.is_empty() || c.contains(['<', '>', '\n', '\r']) || c.contains("...") {
            return;
        }
        if !seen.insert(c.to_string()) {
            return;
        }
        cmds.push(c.to_string());
    };
    // Shell command blocks printed in <pre>/<code> first: the exact lines the
    // documentation gives. Highlighted code wraps each line and each token in
    // spans: the line spans become newlines and the token spans nothing.
    for re in [&*RE_HTML_PRE, &*RE_HTML_CODE] {
        for m in re.captures_iter(page) {
            let Some(inner) = m.get(1) else { continue };
            let mut raw = RE_LINE_SPAN.replace_all(inner.as_str(), "\n").to_string();
            raw = raw
                .replace("<br>", "\n")
                .replace("<br/>", "\n")
                .replace("<br />", "\n");
            raw = RE_HTML_TAG.replace_all(&raw, "").to_string();
            let block = html_unescape(&raw).replace("\\n", "\n");
            for line in block.split('\n') {
                let mut line = line.trim();
                line = line.strip_prefix('$').unwrap_or(line).trim();
                if line.is_empty() {
                    continue;
                }
                let mut owned = line.to_string();
                let mut lower = owned.to_lowercase();
                if lower.starts_with("sudo ") {
                    owned = owned[5..].trim().to_string();
                    lower = owned.to_lowercase();
                }
                // A convenience install script ("curl … get.docker.com | sh")
                // or a package install that names the tool.
                if lower.contains("| sh")
                    || lower.contains("| bash")
                    || (lower.starts_with("curl ") && lower.contains("get."))
                    || lower.starts_with("apt-get install")
                    || lower.starts_with("apt install")
                    || lower.starts_with("dnf install")
                    || lower.starts_with("pacman -s")
                    || lower.starts_with("zypper install")
                    || lower.starts_with("snap install")
                    || lower.starts_with("sh ")
                    || lower.starts_with("bash ")
                {
                    add(&owned, &mut cmds, &mut seen);
                }
            }
        }
    }
    if !cmds.is_empty() {
        return cmds;
    }
    // Fall back to the page's text: lines that look like install commands.
    let text = html_to_text(page);
    for m in RE_SHELL_LINES.find_iter(&text) {
        let line = m.as_str().trim();
        let line = line.strip_prefix("sudo ").unwrap_or(line);
        if line.contains("...") || line.contains("for more") {
            continue;
        }
        add(line, &mut cmds, &mut seen);
    }
    cmds
}

/// Reports whether an install way is nothing but the generic
/// "{installer} install -y {name}" guess by the program's name (no package
/// name of its own, no download, no repository): that is never run — a
/// program outside the install table is researched on its official site.
pub fn generic_install_guess(cmd: &str) -> bool {
    let c = cmd.trim();
    if !c.contains("{installer}") || !c.contains("{name}") {
        return false;
    }
    let mut rest = c.to_string();
    for (from, to) in [
        ("{installer}", ""),
        ("{name}", ""),
        ("--no-install-recommends", ""),
        ("DEBIAN_FRONTEND=noninteractive", ""),
        ("install", ""),
        ("-y", ""),
        (" ", ""),
        ("\t", ""),
    ] {
        rest = rest.replace(from, to);
    }
    rest.is_empty() || rest == "install-y" || rest == "-y"
}

impl Runner {
    /// Installs a program the space has no known install way for the way a
    /// person does: search the web for the official site, open it, find its
    /// docs/install link, read the documented command for this computer and
    /// run it in the visible terminal.
    pub fn install_from_docs(
        &mut self,
        ctx: &Ctx,
        res: &Resolution,
        act_on: &str,
        notes: &[String],
    ) -> anyhow::Result<()> {
        let mut notes: Vec<String> = notes.to_vec();
        let mut name = res.concept_name.trim().to_string();
        if name.is_empty() || name == "program" {
            name = search_topic(Some(self.s.graph()), &self.deps.request);
        }
        if name.is_empty() {
            name = "the program".to_string();
        }
        self.event(
            "plan",
            act_on,
            "",
            &format!(
                "no install way for {name} is known: searching the web for its official site and its install documentation"
            ),
        );
        self.subtask(
            3,
            &format!("Search the web for how to install {name}"),
            true,
            None,
        );
        let official = match wikipedia_official_url(ctx, &name) {
            Ok(u) if !u.is_empty() => u,
            other => {
                let why = match other {
                    Ok(_) => "<nil>".to_string(),
                    Err(e) => e.to_string(),
                };
                notes.push(format!(
                    "no official website of {name} was found on the web ({why})"
                ));
                return Err(self.fail(
                    ctx,
                    &format!("{name} was not installed: {}", notes.join("; ")),
                ));
            }
        };
        self.event(
            "resolve",
            act_on,
            "",
            &format!("the official website of {name}: {official}"),
        );
        let docs = match find_install_docs_link(ctx, &official) {
            Ok(d) if !d.is_empty() => d,
            other => {
                let why = match other {
                    Ok(_) => "<nil>".to_string(),
                    Err(e) => e.to_string(),
                };
                notes.push(format!(
                    "its official website is {official} but it names no documentation/installation link ({why})"
                ));
                return Err(self.fail(
                    ctx,
                    &format!("{name} was not installed: {}", notes.join("; ")),
                ));
            }
        };
        self.event(
            "plan",
            act_on,
            "",
            &format!("the installation documentation of {name} on its official site: {docs}"),
        );
        let plans = documented_install_plans(ctx, &docs, &name);
        if plans.is_empty() {
            notes.push(format!(
                "its official site is {official} and its documentation {docs}, but no install command for this computer could be read there"
            ));
            return Err(self.fail(
                ctx,
                &format!("{name} was not installed: {}", notes.join("; ")),
            ));
        }
        let low_name = name.trim().to_lowercase();
        let mut installed = |r: &mut Runner| -> bool { r.any_command_installed(act_on) };
        let on_path = |r: &mut Runner| -> bool {
            r.any_command_installed(act_on)
                || (!low_name.is_empty() && r.command_on_path(&low_name))
        };
        for (i, plan) in plans.iter().enumerate() {
            if i > 0 {
                self.event(
                    "plan",
                    act_on,
                    "",
                    &format!(
                        "trying the other documented way of {name} ({}): {}",
                        plan.label,
                        plan.summary()
                    ),
                );
            }
            self.event(
                "plan",
                act_on,
                "",
                &format!(
                    "the documented install of {name} ({docs}, {}, {} step(s)): {}",
                    plan.label,
                    plan.steps.len(),
                    plan.summary()
                ),
            );
            self.subtask(
                3,
                &format!("Install {name} ({}): {}", plan.label, plan.summary()),
                true,
                None,
            );
            if let Err(err) = self.run_install_plan(ctx, plan, &name, &mut installed) {
                notes.push(format!("{} (from {docs}) failed: {err}", plan.label));
                self.event(
                    "explore",
                    act_on,
                    "",
                    &format!("the documented way of {name} did not work: {err}"),
                );
                continue;
            }
            sleep_ctx(ctx, Duration::from_millis(500));
            if on_path(self) {
                self.protect_privacy(ctx, act_on);
                return self.finish(
                    STATUS_COMPLETED,
                    &format!(
                        "{name} installed the documented way ({}, from its official docs {docs}): {}",
                        plan.label,
                        plan.summary()
                    ),
                );
            }
            notes.push(format!(
                "{} ran (from {docs}) but {name} was not found on PATH afterwards",
                plan.summary()
            ));
        }
        Err(self.fail(
            ctx,
            &format!("{name} was not installed: {}", notes.join("; ")),
        ))
    }

    /// Runs the commands of a documented install plan in order in the visible
    /// terminal (one terminal, as a person following the docs would): each
    /// step is confirmed by its own exit status, and the last one also by the
    /// program being on PATH afterwards. A failing step stops the plan with
    /// the step that failed named.
    ///
    /// Go passes `installed func() bool` (which closes over the runner) as
    /// the terminal check of the last step; the Rust port takes a closure
    /// over the runner instead and runs the same check right after the last
    /// step (with the same one retry after 1.5 s).
    pub fn run_install_plan(
        &mut self,
        ctx: &Ctx,
        plan: &InstallPlan,
        name: &str,
        installed: &mut dyn FnMut(&mut Runner) -> bool,
    ) -> anyhow::Result<()> {
        for (i, step) in plan.steps.iter().enumerate() {
            let what = format!(
                "installing {name} (step {} of {}: {})",
                i + 1,
                plan.steps.len(),
                first_line_of(step)
            );
            if let Some(err) = self.run_install(ctx, step, &what, None) {
                return Err(anyhow::anyhow!(
                    "step {} of {} ({}): {err}",
                    i + 1,
                    plan.steps.len(),
                    first_line_of(step)
                ));
            }
            if i + 1 == plan.steps.len() && !installed(self) {
                // The command succeeded but what was asked for is not there
                // yet: give the system a moment, then check once more.
                sleep_ctx(ctx, Duration::from_millis(1500));
                if !installed(self) {
                    return Err(anyhow::anyhow!(
                        "step {} of {} ({}): {what} finished without doing it",
                        i + 1,
                        plan.steps.len(),
                        first_line_of(step)
                    ));
                }
            }
        }
        Ok(())
    }

    /// Reports whether a command binary is on PATH now (the documented
    /// install may name the binary differently from the concept).
    pub fn command_on_path(&self, bin: &str) -> bool {
        forget_command_works();
        command_works_cached(bin)
    }
}

// ---- A small URL reader (Go's net/url subset the docs reader uses) ----------

/// The parts of a URL the docs reader needs: scheme, host, path, query and
/// fragment (Go's `url.URL`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Url {
    scheme: String,
    host: String,
    path: String,
    query: String,
    fragment: String,
}

impl Url {
    /// The URL as a string (Go's `(*url.URL).String`).
    fn string(&self) -> String {
        let mut out = String::new();
        if !self.scheme.is_empty() {
            out.push_str(&self.scheme);
            out.push(':');
        }
        if !self.host.is_empty() {
            out.push_str("//");
            out.push_str(&self.host);
        }
        out.push_str(&self.path);
        if !self.query.is_empty() {
            out.push('?');
            out.push_str(&self.query);
        }
        if !self.fragment.is_empty() {
            out.push('#');
            out.push_str(&self.fragment);
        }
        out
    }

    /// Resolves a reference (a link's href) against this URL (Go's
    /// `(*url.URL).Parse`/`ResolveReference`).
    fn resolve(&self, reference: &str) -> Option<Url> {
        let r = parse_url(reference)?;
        if !r.scheme.is_empty() {
            return Some(r);
        }
        let mut out = self.clone();
        out.fragment = r.fragment;
        if reference.starts_with("//") {
            out.host = r.host;
            out.path = r.path;
            out.query = r.query;
            return Some(out);
        }
        if r.path.is_empty() {
            if !r.query.is_empty() {
                out.query = r.query;
            }
            return Some(out);
        }
        if r.path.starts_with('/') {
            out.path = normalize_url_path(&r.path);
        } else {
            let base_dir = match self.path.rfind('/') {
                Some(i) => self.path[..=i].to_string(),
                None => "/".to_string(),
            };
            out.path = normalize_url_path(&format!("{base_dir}{}", r.path));
        }
        out.query = r.query;
        Some(out)
    }
}

/// Parses a URL (Go's `url.Parse` for the absolute and relative spellings a
/// documentation page uses). `None` for an empty string.
fn parse_url(raw: &str) -> Option<Url> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let (rest, fragment) = match raw.split_once('#') {
        Some((a, b)) => (a, b.to_string()),
        None => (raw, String::new()),
    };
    let (rest, query) = match rest.split_once('?') {
        Some((a, b)) => (a, b.to_string()),
        None => (rest, String::new()),
    };
    let mut scheme = String::new();
    let mut body = rest;
    if let Some(i) = rest.find(':') {
        let cand = &rest[..i];
        let valid = !cand.is_empty()
            && cand.as_bytes()[0].is_ascii_alphabetic()
            && cand
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'-' || b == b'.');
        if valid {
            scheme = cand.to_ascii_lowercase();
            body = &rest[i + 1..];
        }
    }
    let mut host = String::new();
    let path;
    if let Some(after) = body.strip_prefix("//") {
        let (auth, p) = match after.find('/') {
            Some(i) => (&after[..i], after[i..].to_string()),
            None => (after, String::new()),
        };
        let hostport = auth.rsplit('@').next().unwrap_or(auth);
        host = hostport.to_string();
        path = p;
    } else {
        path = body.to_string();
    }
    Some(Url {
        scheme,
        host,
        path,
        query,
        fragment,
    })
}

/// Removes the dot segments of a URL path (`/a/./b/../c` → `/a/c`).
fn normalize_url_path(p: &str) -> String {
    let trailing = p.ends_with('/') || p.ends_with("/.") || p.ends_with("/..");
    let mut parts: Vec<&str> = Vec::new();
    for seg in p.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    let mut out = format!("/{}", parts.join("/"));
    if trailing && !out.ends_with('/') {
        out.push('/');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generic_install_guess_is_only_the_name_guess() {
        // Go: `TestR4dGenericInstallGuessIsNotRun` (r4d_fixes_test.go).
        assert!(generic_install_guess("{installer} install -y {name}"));
        assert!(!generic_install_guess(
            "{installer} install -y --no-install-recommends chromium"
        ));
        assert!(!generic_install_guess("{installer} install -y neovim"));
        assert!(!generic_install_guess("apt install docker-ce"));
    }

    #[test]
    fn html_text_and_entities() {
        assert_eq!(
            html_to_text("<p>Hello <b>world</b> &amp; friends</p>"),
            "Hello  world  & friends"
        );
        assert_eq!(
            html_unescape("a &lt; b &gt; c &#39;x&#x27; &nbsp;"),
            "a < b > c 'x' \u{a0}"
        );
        assert_eq!(html_unescape("plain text"), "plain text");
        assert_eq!(html_unescape("1 < 2 & unknown;"), "1 < 2 & unknown;");
    }

    #[test]
    fn documented_install_commands_read_from_docs() {
        // Go: `TestR4dDocumentedInstallCommandsReadFromDocs` (r4d_fixes_test.go).
        let page = "<html><body><h1>Install Docker Engine</h1><pre><code>$ curl -fsSL https://get.docker.com -o get-docker.sh\n$ sudo sh get-docker.sh</code></pre></body></html>";
        let cmds = install_commands_from_page(page);
        assert!(
            cmds.len() >= 2,
            "installCommandsFromPage = {cmds:?}, want the documented steps"
        );
        let joined = cmds.join(" | ");
        assert!(
            joined.contains("get.docker.com"),
            "commands = {cmds:?}, want the get.docker.com script"
        );
        // A docs link on the official site is matched by the link regex
        // (Documentation / Get Started).
        let raw = r#"<a href="/docs/">Docs</a> <a href="/get-started/">Get Started</a> <a href="/pricing">Pricing</a>"#;
        assert!(
            RE_HTML_LINK.is_match(raw),
            "link regex did not match the docs anchor"
        );
        let links: Vec<(String, String)> = RE_HTML_LINK
            .captures_iter(raw)
            .map(|m| (link_href(&m), link_text(&m)))
            .collect();
        assert_eq!(
            links,
            vec![
                ("/docs/".to_string(), "Docs".to_string()),
                ("/get-started/".to_string(), "Get Started".to_string()),
                ("/pricing".to_string(), "Pricing".to_string()),
            ]
        );
    }

    #[test]
    fn highlighted_docs_block_commands() {
        // Go: `TestR4dHighlightedDocsBlockCommands` (r4d_fixes_test.go).
        let page = r#"<div class=highlight><pre class=chroma><code><span class=line><span class=cl><span class=gp>$</span> sudo apt-get update</span></span>
<span class=line><span class=cl><span class=gp>$</span> curl -fsSL https://get.docker.com -o get-docker.sh</span></span>
<span class=line><span class=cl><span class=gp>$</span> sudo sh get-docker.sh</span></span></code></pre></div>"#;
        let cmds = install_commands_from_page(page);
        let joined = cmds.join(" | ");
        assert!(
            joined.contains("get.docker.com") && joined.contains("sh get-docker.sh"),
            "installCommandsFromPage(highlighted) = {cmds:?}"
        );
        assert_eq!(
            choose_documented_install(&cmds, "Docker"),
            "curl -fsSL https://get.docker.com | sh",
            "want the documented convenience script"
        );
    }

    #[test]
    fn r5d_docker_docs_repository_steps_plan() {
        // Go: `TestR5dDockerDocsRepositoryStepsPlan` (r5d_fixes_test.go).
        let page = r#"<h2>Install using the repository</h2>
<p>1. Set up Docker's apt repository.</p>
<pre><code># Add Docker's official GPG key:
sudo apt update
sudo apt install ca-certificates curl
sudo install -m 0755 -d /etc/apt/keyrings
sudo curl -fsSL https://download.docker.com/linux/ubuntu/gpg -o /etc/apt/keyrings/docker.asc
sudo chmod a+r /etc/apt/keyrings/docker.asc

# Add the repository to Apt sources:
sudo tee /etc/apt/sources.list.d/docker.sources &lt;&lt;EOF
Types: deb
URIs: https://download.docker.com/linux/ubuntu
Suites: $(. /etc/os-release && echo "${UBUNTU_CODENAME:-$VERSION_CODENAME}")
Components: stable
Architectures: $(dpkg --print-architecture)
Signed-By: /etc/apt/keyrings/docker.asc
EOF

sudo apt update
</code></pre>
<p>2. Install the Docker packages.</p>
<pre><code>$ sudo apt install docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin</code></pre>
<h2>Install from a package</h2>
<pre><code>$ sudo dpkg -i ./containerd.io_&lt;version&gt;_&lt;arch&gt;.deb</code></pre>
<h2>Install using the convenience script</h2>
<pre><code>$ curl -fsSL https://get.docker.com -o get-docker.sh
$ sudo sh ./get-docker.sh --dry-run</code></pre>
<pre><code>$ curl -fsSL https://get.docker.com -o get-docker.sh
$ sudo sh get-docker.sh
Executing docker install script, commit: 7cae5f8b0decc17d6571f9f52eb840fbc13b2737
&lt;...&gt;</code></pre>
<pre><code>$ curl -fsSL https://test.docker.com -o test-docker.sh
$ sudo sh test-docker.sh</code></pre>"#;

        let plans = install_plans_from_blocks(&docs_blocks(page), "Docker");
        assert!(
            !plans.is_empty(),
            "no install plan was read from the docker docs page"
        );
        let repo = &plans[0];
        assert_eq!(
            repo.label, "the repository steps",
            "first plan = {:?}, want the repository steps",
            repo.label
        );
        let heredoc = [
            "tee /etc/apt/sources.list.d/docker.sources <<EOF",
            "Types: deb",
            "URIs: https://download.docker.com/linux/ubuntu",
            r#"Suites: $(. /etc/os-release && echo "${UBUNTU_CODENAME:-$VERSION_CODENAME}")"#,
            "Components: stable",
            "Architectures: $(dpkg --print-architecture)",
            "Signed-By: /etc/apt/keyrings/docker.asc",
            "EOF",
        ]
        .join("\n");
        let want = vec![
            "apt update".to_string(),
            "apt install ca-certificates curl".to_string(),
            "install -m 0755 -d /etc/apt/keyrings".to_string(),
            "curl -fsSL https://download.docker.com/linux/ubuntu/gpg -o /etc/apt/keyrings/docker.asc"
                .to_string(),
            "chmod a+r /etc/apt/keyrings/docker.asc".to_string(),
            heredoc,
            "apt update".to_string(),
            "apt install docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin"
                .to_string(),
        ];
        assert_eq!(
            repo.steps,
            want,
            "repository plan steps:\n{}",
            repo.steps.join("\n---\n")
        );
        // The convenience script is the next way, from get.docker.com (never
        // the test channel, and never the --dry-run invocation).
        let conv: Vec<String> = plans[1..]
            .iter()
            .map(|p| p.steps.first().cloned().unwrap_or_default())
            .collect();
        assert_eq!(
            conv.first().map(String::as_str),
            Some("curl -fsSL https://get.docker.com | sh"),
            "next plans = {conv:?}, want the get.docker.com convenience script"
        );
        for c in &conv {
            assert!(
                !c.contains("test.docker.com"),
                "the test channel was kept as a way: {c:?}"
            );
        }
        // A page that lists only the convenience script still yields it.
        let only = "<pre><code>$ curl -fsSL https://get.docker.com -o get-docker.sh\n$ sudo sh get-docker.sh</code></pre>";
        let plans = install_plans_from_blocks(&docs_blocks(only), "Docker");
        assert!(
            plans.len() == 1 && plans[0].steps[0] == "curl -fsSL https://get.docker.com | sh",
            "convenience-only page plans = {plans:?}"
        );
    }

    #[test]
    fn block_steps_reads_commands_continuations_and_heredocs() {
        let block = "$ echo one \\\n  two\nsudo apt-get update\nmake -j4\nnot a command line\napt install x";
        let steps = block_steps(block);
        assert_eq!(
            steps,
            vec!["echo one two".to_string(), "apt-get update".to_string()]
        );
        assert_eq!(heredoc_delim("tee /etc/apt/x.sources <<EOF"), "EOF");
        assert_eq!(heredoc_delim("cat <<'END'"), "END");
        assert_eq!(heredoc_delim("apt install x"), "");
        assert!(looks_like_shell_command("curl -fsSL https://x | sh"));
        // A "VAR=value cmd" line is a command only when the command word is
        // known; the chain characters always make it one (Go's own rule).
        assert!(!looks_like_shell_command("FOO=bar apt update"));
        assert!(looks_like_shell_command("FOO=bar && apt update"));
        assert!(looks_like_shell_command("apt update"));
        assert!(!looks_like_shell_command("Types:"));
        assert!(!looks_like_shell_command("the command printed this line"));
        assert!(is_install_step("apt-get install -y foo"));
        assert!(!is_install_step("apt update"));
        assert!(block_sets_up_repo(&DocsBlock {
            steps: vec!["tee /etc/apt/sources.list.d/x.list".to_string()]
        }));
        assert!(!block_sets_up_repo(&DocsBlock {
            steps: vec!["apt install ca-certificates curl".to_string()]
        }));
        assert_eq!(
            url_in_command("curl -fsSL https://get.docker.com -o x.sh"),
            "https://get.docker.com"
        );
    }

    #[test]
    fn install_plan_summary_joins_and_clips() {
        let p = InstallPlan {
            steps: vec![
                "apt update".to_string(),
                "apt install foo\nsecond line".to_string(),
            ],
            label: "the documented steps".to_string(),
        };
        assert_eq!(p.summary(), "apt update; apt install foo …");
        assert_eq!(first_line_of("one\ntwo"), "one …");
        assert_eq!(first_line_of("  one  "), "one");
        let long = InstallPlan {
            steps: vec![format!("echo {}", "x".repeat(500))],
            label: String::new(),
        };
        let s = long.summary();
        assert!(s.ends_with('…'));
        assert_eq!(s.chars().count(), 361);
    }

    #[test]
    fn url_resolution_matches_what_the_docs_reader_needs() {
        let base = parse_url("https://docs.docker.com/engine/").expect("url");
        assert_eq!(base.host, "docs.docker.com");
        assert_eq!(base.scheme, "https");
        assert_eq!(base.path, "/engine/");
        let abs = base
            .resolve("https://docs.docker.com/install/linux/")
            .expect("abs");
        assert_eq!(abs.string(), "https://docs.docker.com/install/linux/");
        let root = base.resolve("/install/").expect("root");
        assert_eq!(root.string(), "https://docs.docker.com/install/");
        let rel = base.resolve("install/ubuntu/").expect("rel");
        assert_eq!(
            rel.string(),
            "https://docs.docker.com/engine/install/ubuntu/"
        );
        let plain = parse_url("https://docker.com").expect("plain");
        let r = plain.resolve("get-started/").expect("rel2");
        assert_eq!(r.string(), "https://docker.com/get-started/");
        let frag = base.resolve("#top").expect("frag");
        assert_eq!(frag.string(), "https://docs.docker.com/engine/#top");
        assert!(base.resolve("mailto:x@y.z").is_some());
        assert_eq!(parse_url("   "), None);
    }

    #[test]
    fn docs_link_scoring_prefers_the_documentation_page() {
        // The scoring loop of `find_install_docs_link` over the candidate
        // links of a page (offline: no HTTP).
        let base = parse_url("https://www.docker.com/").expect("url");
        let page = r#"<a href="/pricing">Pricing</a> <a href="/docs/">Documentation</a> <a href="https://docs.docker.com/get-started/">Get Started</a>"#;
        let mut best = String::new();
        let mut best_score = 0i32;
        for m in RE_HTML_LINK.captures_iter(page) {
            let href = link_href(&m);
            let text = link_text(&m).trim().to_lowercase();
            let Some(u) = base.resolve(&href) else {
                continue;
            };
            if u.host.is_empty() || (u.scheme != "http" && u.scheme != "https") {
                continue;
            }
            if registrable_domain(&u.host.to_lowercase())
                != registrable_domain(&base.host.to_lowercase())
            {
                continue;
            }
            let path = u.path.to_lowercase();
            let host = u.host.to_lowercase();
            let hay = format!("{text} {path}");
            let mut score = 0i32;
            if host.starts_with("docs.") || path.starts_with("/docs") || path.contains("/docs") {
                score += 70;
            } else if path.contains("install")
                || path.contains("get-started")
                || path.contains("download")
            {
                score += 50;
            } else if hay.contains("documentation")
                || hay.contains("docs")
                || hay.contains("install")
            {
                score += 25;
            }
            if score > best_score {
                best = u.string();
                best_score = score;
            }
        }
        // Both /docs/ and docs.docker.com/... score 70: the first one wins.
        assert_eq!(best, "https://www.docker.com/docs/");
    }
}

/// Go: `r5d_fixes_test.go` — a documented multi-step install plan is run in
/// the visible terminal in order: each step is confirmed by its own exit
/// status, and a failing step stops the plan with the failing step named.
#[cfg(test)]
mod install_plan_e2e_tests {
    use super::*;
    use crate::apps::terminalfs::test_harness::{
        FakeFsDesktop, TempDir as HarnessTemp, TextDrawer, runner,
    };
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    fn desktop(home: &str) -> Arc<Mutex<FakeFsDesktop>> {
        FakeFsDesktop::new(
            home,
            TextDrawer::new().expect("a monospace test font (DejaVuSansMono or LiberationMono)"),
        )
    }

    fn with_d<T>(d: &Arc<Mutex<FakeFsDesktop>>, f: impl FnOnce(&mut FakeFsDesktop) -> T) -> T {
        let mut g = d.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut g)
    }

    /// Go: `TestR5dInstallPlanRunsStepsInOrder`.
    #[test]
    fn r5d_install_plan_runs_steps_in_order() {
        let home = HarnessTemp::short();
        let s = crate::test_support::new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_terminal(&home.s()));
        let (mut r, _rep) = runner(&d, &s, "install demo", false);
        let dir1 = home.join("step1");
        let dir2 = home.join("step2");
        let plan = InstallPlan {
            label: "the documented steps".into(),
            steps: vec![format!("mkdir -p -- {dir1}"), format!("mkdir -p -- {dir2}")],
        };
        let mut always = |_r: &mut Runner| true;
        if let Err(e) = r.run_install_plan(&Ctx::background(), &plan, "Demo", &mut always) {
            panic!("run_install_plan: {e}");
        }
        for dir in [&dir1, &dir2] {
            assert!(
                Path::new(dir).is_dir(),
                "{dir} was not made (typed={:?})",
                with_d(&d, |d| d.typed.clone())
            );
        }
        let joined = with_d(&d, |d| d.typed.join(" | "));
        assert!(
            joined.contains(&format!("mkdir -p -- {dir1}"))
                && joined.contains(&format!("mkdir -p -- {dir2}")),
            "typed = {joined:?}, want both plan steps in the terminal"
        );
        // A failing step stops the plan: the later step never runs and the
        // error names the step that failed.
        let dir3 = home.join("step3");
        let bad = InstallPlan {
            label: "the documented steps".into(),
            steps: vec![
                "definitely-not-a-command --x".into(),
                format!("mkdir -p -- {dir3}"),
            ],
        };
        let err = r
            .run_install_plan(&Ctx::background(), &bad, "Demo", &mut always)
            .expect_err("a failing step did not fail the plan");
        assert!(
            err.to_string().contains("step 1 of 2"),
            "error = {err:?}, want the failing step named"
        );
        assert!(
            !Path::new(&dir3).exists(),
            "the step after the failing one still ran"
        );
    }
}

/// The r4d fix-test ports of the docs install commands.
#[cfg(test)]
mod r4d_install_docs_tests {
    use super::*;

    /// The documented commands of a docs page are read as its commands, not per
    /// token; a docs link on the official site is found.
    ///
    /// Go: `TestR4dDocumentedInstallCommandsReadFromDocs` (r4d_fixes_test.go).
    #[test]
    fn r4d_documented_install_commands_read_from_docs() {
        let page = r#"<html><body><h1>Install Docker Engine</h1><pre><code>$ curl -fsSL https://get.docker.com -o get-docker.sh
$ sudo sh get-docker.sh</code></pre></body></html>"#;
        let cmds = install_commands_from_page(page);
        assert!(
            cmds.len() >= 2,
            "installCommandsFromPage = {cmds:?}, want the documented steps"
        );
        let joined = cmds.join(" | ");
        assert!(
            joined.contains("get.docker.com"),
            "commands = {cmds:?}, want the get.docker.com script"
        );
    }

    /// A syntax-highlighted docs block (chroma: one span per line and per token)
    /// is read as its commands, not split per token; the convenience script wins.
    ///
    /// Go: `TestR4dHighlightedDocsBlockCommands` (r4d_fixes_test.go).
    #[test]
    fn r4d_highlighted_docs_block_commands() {
        let page = r#"<div class=highlight><pre class=chroma><code><span class=line><span class=cl><span class=gp>$</span> sudo apt-get update</span></span>
<span class=line><span class=cl><span class=gp>$</span> curl -fsSL https://get.docker.com -o get-docker.sh</span></span>
<span class=line><span class=cl><span class=gp>$</span> sudo sh get-docker.sh</span></span></code></pre></div>"#;
        let cmds = install_commands_from_page(page);
        let joined = cmds.join(" | ");
        assert!(
            joined.contains("get.docker.com") && joined.contains("sh get-docker.sh"),
            "installCommandsFromPage(highlighted) = {cmds:?}"
        );
        assert_eq!(
            choose_documented_install(&cmds, "Docker"),
            "curl -fsSL https://get.docker.com | sh",
            "chooseDocumentedInstall = want the documented convenience script"
        );
    }

    /// The generic package guess is recognised by its template only; Docker's
    /// ways (its own commands) never offer it.
    ///
    /// Go: `TestR4dGenericInstallGuessIsNotRun` (r4d_fixes_test.go).
    #[test]
    fn r4d_generic_install_guess_is_not_run() {
        assert!(
            generic_install_guess("{installer} install -y {name}"),
            "the generic name guess was not recognized"
        );
        assert!(
            !generic_install_guess("{installer} install -y --no-install-recommends chromium"),
            "a specific package install was taken for the generic guess"
        );
        assert!(
            !generic_install_guess("{installer} install -y neovim"),
            "neovim's known install was taken for the generic guess"
        );
        let s = Space::new_space_with(None, "", Config::default(), false).expect("seeded space");
        let mut r = Runner::new(RunnerDeps {
            space: Some(s),
            request: "install docker".into(),
            no_sentinel: true,
            ..Default::default()
        });
        let g = r.s.graph().clone();
        let res = resolve_local(&g, "install docker").expect("install docker resolves");
        let (ways, _notes) = r.install_ways(&res.act_on, &res);
        for w in &ways {
            assert!(
                !generic_install_guess(w),
                "installWays(app.docker) offered the generic guess {w:?}"
            );
        }
    }
}

/// Go: `r4d_fixes_test.go` — "update packages" opens a visible terminal and
/// types the package update there; "maximally effectively" works behind the
/// scenes.
#[cfg(test)]
mod r4d_update_packages_tests {
    use super::*;
    use crate::apps::terminalfs::test_harness::{
        FakeFsDesktop, TempDir as HarnessTemp, TextDrawer, runner,
    };
    use std::sync::{Arc, Mutex};

    fn desktop(home: &str) -> Arc<Mutex<FakeFsDesktop>> {
        FakeFsDesktop::new(
            home,
            TextDrawer::new().expect("a monospace test font (DejaVuSansMono or LiberationMono)"),
        )
    }

    fn with_d<T>(d: &Arc<Mutex<FakeFsDesktop>>, f: impl FnOnce(&mut FakeFsDesktop) -> T) -> T {
        let mut g = d.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut g)
    }

    /// Go: `TestR4dUpdatePackagesOpensVisibleTerminal`.
    #[test]
    fn r4d_update_packages_opens_visible_terminal() {
        let home = HarnessTemp::short();
        let s = crate::test_support::new_test_space();
        let d = desktop(&home.s());
        let (mut r, rep) = runner(&d, &s, "update packages", false);
        if let Err(e) = r.run(&Ctx::background()) {
            panic!("run: {e}");
        }
        assert_eq!(
            r.episode().outcome,
            STATUS_COMPLETED,
            "outcome = {:?} ({})",
            r.episode().outcome,
            rep.detail()
        );
        let joined = with_d(&d, |d| d.typed.join(" | "));
        assert!(
            joined.contains("apt-get update"),
            "typed = {joined:?}, want apt-get update typed in the visible terminal"
        );
        assert!(
            with_d(&d, |d| d.term.is_some()),
            "no terminal window was opened for the package update"
        );
        // Asked to work behind the scenes: no visible terminal is required.
        assert!(
            behind_the_scenes("update packages maximally effectively"),
            "behind_the_scenes(maximally effectively) = false"
        );
        assert!(
            !behind_the_scenes("update packages"),
            "behind_the_scenes(update packages) = true"
        );
    }
}
