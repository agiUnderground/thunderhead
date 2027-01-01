//! Port of `backend/internal/execution-engine/concept-space/v1/download_program.go`.
//!
//! ---- Wikipedia: the official website, and the domain helpers -------------
//!
//! The official website of a program is the one Wikipedia (through Wikidata's
//! P856 "official website" statement, else the article's external links)
//! names for it, and a search result is the official site when it lies on
//! that domain.
//!
//! Ported here: the Wikipedia lookup, the domain/URL helpers, the link
//! scoring helpers below them, `Runner::run_sub_request` and the download
//! flow itself (`Runner::download_program_step`, `wait_for_new_download`, …).

use crate::*;
use regex::Regex;
use serde_json::Value;
use std::sync::{LazyLock, OnceLock};
use std::time::Duration;

/// The HTTP client for Wikipedia/Wikidata requests (15 second timeout).
fn wiki_http() -> &'static reqwest::blocking::Client {
    static CLIENT: OnceLock<reqwest::blocking::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
            .unwrap_or_else(|_| reqwest::blocking::Client::new())
    })
}

/// `wikiGET`: one HTTP GET to Wikipedia/Wikidata with the engine's user agent.
pub fn wiki_get(ctx: &Ctx, raw_url: &str) -> anyhow::Result<Vec<u8>> {
    if ctx.is_done() {
        anyhow::bail!("context canceled");
    }
    let resp = wiki_http()
        .get(raw_url)
        .header(
            reqwest::header::USER_AGENT,
            "Thunderhead/1.0 (Linux desktop agent)",
        )
        .send()
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let status = resp.status();
    if status.as_u16() != 200 {
        anyhow::bail!("HTTP {}", status.as_u16());
    }
    let body = resp.bytes().map_err(|e| anyhow::anyhow!("{e}"))?;
    if body.len() > 4 << 20 {
        return Ok(body[..4 << 20].to_vec());
    }
    Ok(body.to_vec())
}

/// Percent-encode a URL query component (Go's `url.QueryEscape`).
fn query_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Percent-encode a URL path component (Go's `url.PathEscape`).
fn path_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Ask Wikipedia (through Wikidata) for a program's official website: the
/// article's Wikidata item's "official website" (P856), else the article's
/// external links voted by domain. `""` when Wikipedia knows no article or no
/// official site.
pub fn wikipedia_official_url(ctx: &Ctx, title: &str) -> anyhow::Result<String> {
    let title = title.trim();
    if title.is_empty() {
        return Ok(String::new());
    }
    let u = wikipedia_article_official_url(ctx, title)?;
    if !u.is_empty() {
        return Ok(u);
    }
    // "VLC" is a disambiguation page (VLC media player, a village, a stock
    // ticker…): the article the name usually means is the one the
    // encyclopedia's own search puts first for the name as a program.
    let titles = wikipedia_search_titles(ctx, &format!("{title} software"))?;
    for alt in titles {
        if alt.eq_ignore_ascii_case(title) {
            continue;
        }
        if let Ok(u) = wikipedia_article_official_url(ctx, &alt)
            && !u.is_empty()
        {
            return Ok(u);
        }
    }
    Ok(String::new())
}

/// Ask for one article's official website: its Wikidata item's "official
/// website" (P856), else the article's external links voted by domain.
pub fn wikipedia_article_official_url(ctx: &Ctx, title: &str) -> anyhow::Result<String> {
    let page = title.replace(' ', "_");
    let raw = wiki_get(
        ctx,
        &format!(
            "https://en.wikipedia.org/w/api.php?action=query&prop=pageprops&redirects=1&format=json&titles={}",
            query_escape(&page)
        ),
    )?;
    let item = wikibase_item_of(&raw);
    if !item.is_empty()
        && let Ok(data) = wiki_get(
            ctx,
            &format!(
                "https://www.wikidata.org/wiki/Special:EntityData/{}.json",
                path_escape(&item)
            ),
        )
    {
        let u = wikidata_official_website(&data, &item);
        if !u.is_empty() {
            return Ok(u);
        }
    }
    let ext = wiki_get(
        ctx,
        &format!(
            "https://en.wikipedia.org/w/api.php?action=parse&prop=externallinks&redirects=1&format=json&page={}",
            query_escape(&page)
        ),
    )?;
    let links = parse_externallinks(&ext);
    if links.is_empty() {
        return Ok(String::new());
    }
    Ok(pick_official_from_extlinks(title, &links))
}

/// List the article titles the encyclopedia's search returns for the words
/// (the best match first), at most three.
pub fn wikipedia_search_titles(ctx: &Ctx, query: &str) -> anyhow::Result<Vec<String>> {
    let raw = wiki_get(
        ctx,
        &format!(
            "https://en.wikipedia.org/w/api.php?action=query&list=search&format=json&srlimit=3&srsearch={}",
            query_escape(query)
        ),
    )?;
    let Ok(doc) = serde_json::from_slice::<Value>(&raw) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    if let Some(items) = doc.pointer("/query/search").and_then(Value::as_array) {
        for item in items {
            let title = item.get("title").and_then(Value::as_str).unwrap_or("");
            if !title.is_empty() {
                out.push(title.to_string());
            }
        }
    }
    Ok(out)
}

/// Read the Wikidata item id (`Q…`) of a pageprops answer.
pub fn wikibase_item_of(raw: &[u8]) -> String {
    let Ok(doc) = serde_json::from_slice::<Value>(raw) else {
        return String::new();
    };
    let Some(pages) = doc.pointer("/query/pages").and_then(Value::as_object) else {
        return String::new();
    };
    for page in pages.values() {
        let item = page
            .pointer("/pageprops/wikibase_item")
            .and_then(Value::as_str)
            .unwrap_or("");
        if !item.is_empty() {
            return item.to_string();
        }
    }
    String::new()
}

/// Read the "official website" (P856) statement of a Wikidata entity's JSON
/// (preferred rank first).
pub fn wikidata_official_website(raw: &[u8], item: &str) -> String {
    let Ok(doc) = serde_json::from_slice::<Value>(raw) else {
        return String::new();
    };
    let Some(entities) = doc.get("entities").and_then(Value::as_object) else {
        return String::new();
    };
    let ent = entities.get(item).or_else(|| entities.values().next());
    let Some(ent) = ent else { return String::new() };
    let Some(claims) = ent
        .get("claims")
        .and_then(|c| c.get("P856"))
        .and_then(Value::as_array)
    else {
        return String::new();
    };
    let mut fallback = String::new();
    for c in claims {
        let s = c
            .pointer("/mainsnak/datavalue/value")
            .and_then(Value::as_str)
            .unwrap_or("");
        if !s.starts_with("http://") && !s.starts_with("https://") {
            continue;
        }
        if c.get("rank").and_then(Value::as_str) == Some("preferred") {
            return s.to_string();
        }
        if fallback.is_empty() {
            fallback = s.to_string();
        }
    }
    fallback
}

/// Read the external links of an `action=parse` answer.
pub fn parse_externallinks(raw: &[u8]) -> Vec<String> {
    let Ok(doc) = serde_json::from_slice::<Value>(raw) else {
        return Vec::new();
    };
    doc.pointer("/parse/externallinks")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Pick the official website from an article's external links: the domain
/// that carries the article's name (GIMP → gimp.org) or, failing that, the
/// commonest non-reference domain.
pub fn pick_official_from_extlinks(title: &str, links: &[String]) -> String {
    use std::collections::HashMap;
    let mut counts: HashMap<String, i32> = HashMap::new();
    for l in links {
        let d = registrable_domain(&domain_of_url(l));
        if d.is_empty() || is_reference_domain(&d) {
            continue;
        }
        *counts.entry(d).or_insert(0) += 1;
    }
    if counts.is_empty() {
        return String::new();
    }
    let name: String = title
        .to_lowercase()
        .chars()
        .filter(|r| r.is_ascii_lowercase() || r.is_ascii_digit())
        .collect();
    let mut best = String::new();
    let mut best_n = 0;
    let mut entries: Vec<(String, i32)> = counts.iter().map(|(d, n)| (d.clone(), *n)).collect();
    entries.sort();
    for (d, n) in &entries {
        let label = d.splitn(2, '.').next().unwrap_or("").replace('-', "");
        let matched = !name.is_empty()
            && !label.is_empty()
            && (label == name
                || name.starts_with(label.as_str())
                || label.starts_with(name.as_str()));
        if !matched {
            continue;
        }
        if best.is_empty() || *n > best_n || (*n == best_n && *d < best) {
            best = d.clone();
            best_n = *n;
        }
    }
    if !best.is_empty() {
        return format!("https://{best}");
    }
    // No domain carries the name: the commonest domain named at least twice
    // (one stray link is not the official site).
    for (d, n) in &entries {
        if *n < 2 {
            continue;
        }
        if best.is_empty() || *n > best_n || (*n == best_n && *d < best) {
            best = d.clone();
            best_n = *n;
        }
    }
    if best.is_empty() {
        return String::new();
    }
    format!("https://{best}")
}

/// Reports whether a domain is a reference/wiki/archive site (never a
/// program's own official website).
pub fn is_reference_domain(d: &str) -> bool {
    for bad in [
        "wikipedia.org",
        "wikimedia.org",
        "wikidata.org",
        "archive.org",
        "doi.org",
        "jstor.org",
        "google.com",
        "books.google.com",
        "youtube.com",
        "webcitation.org",
    ] {
        if d == bad || d.ends_with(&format!(".{bad}")) {
            return true;
        }
    }
    false
}

/// The host of a URL ("https://www.gimp.org/downloads" → "www.gimp.org"),
/// `""` when there is none.
pub fn domain_of_url(raw: &str) -> String {
    let mut raw = raw.trim().to_string();
    if raw.is_empty() {
        return String::new();
    }
    if !raw.contains("://") {
        raw = format!("https://{raw}");
    }
    let Some((_, rest)) = raw.split_once("://") else {
        return String::new();
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let hostport = authority.rsplit('@').next().unwrap_or(authority);
    let host = if let Some(stripped) = hostport.strip_prefix('[') {
        // IPv6 literal: [::1]:80
        stripped.split(']').next().unwrap_or("")
    } else {
        hostport.split(':').next().unwrap_or("")
    };
    host.to_lowercase().trim_end_matches('.').to_string()
}

/// The host's domain ("www.gimp.org" → "gimp.org", "a.b.co.uk" → "b.co.uk").
pub fn registrable_domain(host: &str) -> String {
    let host = host.trim().to_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host);
    let host = host.trim_matches('.');
    if host.is_empty() {
        return String::new();
    }
    let parts: Vec<&str> = host.split('.').collect();
    if parts.len() <= 2 {
        return host.to_string();
    }
    let second = parts[parts.len() - 2];
    if second.len() == 2 || matches!(second, "co" | "com" | "org" | "net" | "gov" | "ac" | "edu") {
        return parts[parts.len() - 3..].join(".");
    }
    parts[parts.len() - 2..].join(".")
}

/// Reports whether a candidate domain is the official domain (or a subdomain
/// of it): "www.gimp.org" and "download.gimp.org" are gimp.org;
/// "gimp-download.com" and "gimp.org.evil.com" are not.
pub fn domain_is_official(candidate: &str, official: &str) -> bool {
    let c = registrable_domain(&domain_of_url(candidate));
    let o = registrable_domain(&domain_of_url(official));
    if c.is_empty() || o.is_empty() {
        return false;
    }
    c == o
}

/// The domain tokens a page's link rows carry (`domainTokenRe`).
pub fn domain_token_re() -> &'static Regex {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b((?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+(?:com|org|net|io|dev|app|info|edu|gov|co|uk|de|fr|nl|se|ch|it|es|ca|au|jp|ru|br|pl|cz|at|be|dk|fi|no|nz|ie|in|me|tv|cc|xyz|pub|site|online|tech))\b").expect("valid regex")
    });
    &RE
}

/// Read the domains the page's links and their rows name
/// ("https://www.gimp.org/" → gimp.org), for the search results.
pub fn page_link_domains(obs: &Observation) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for e in obs.evidence("web.page.link") {
        let hay = format!(
            "{} {} {}",
            e.detail_string("line"),
            e.detail_string("text"),
            e.detail_string("word")
        );
        for m in domain_token_re().find_iter(&hay) {
            let d = registrable_domain(&m.as_str().to_lowercase());
            if d.is_empty()
                || seen.contains(&d)
                || is_reference_domain(&d)
                || is_search_engine_domain(&d)
            {
                continue;
            }
            seen.insert(d.clone());
            out.push(d);
        }
    }
    out
}

/// Reports whether a domain is a search engine (never a program's site).
pub fn is_search_engine_domain(d: &str) -> bool {
    for s in [
        "duckduckgo.com",
        "google.com",
        "bing.com",
        "search.brave.com",
        "startpage.com",
        "yandex.com",
    ] {
        if d == s || d.ends_with(&format!(".{s}")) {
            return true;
        }
    }
    false
}

/// The words a download page uses for this computer's CPU architecture.
pub fn arch_keywords(arch: &str) -> Vec<String> {
    if arch.is_empty() {
        return Vec::new();
    }
    let words: &[&str] = match arch {
        "amd64" => &["amd64", "x86_64", "x86-64", "x64", "64-bit", "64bit"],
        "arm64" => &["arm64", "aarch64"],
        "386" => &["i386", "i686", "x86", "32-bit", "32bit"],
        "arm" => &["armhf", "armv7", "armv6"],
        _ => return vec![arch.to_lowercase()],
    };
    words.iter().map(|w| w.to_string()).collect()
}

impl Runner {
    /// Run one page step (open a site, search) through the engine's own
    /// browser flow.
    pub fn run_sub_request(&mut self, ctx: &Ctx, request: &str, why: &str) -> anyhow::Result<()> {
        self.event("plan", "web.site", "browser", &format!("{why}: {request}"));
        let mut rd = self.deps.clone();
        let chain = ChainReporter::new(rd.reporter.clone());
        rd.reporter = Some(chain.reporter());
        rd.request = request.to_string();
        rd.context = request.to_string();
        rd.prefer_terminal = false;
        rd.hints = None;
        let mut nr = Runner::new(rd);
        nr.run(ctx)?;
        let ep = nr.episode();
        if !ep.outcome.is_empty() && ep.outcome != STATUS_COMPLETED {
            anyhow::bail!("{}", ep.summary);
        }
        Ok(())
    }
}

// ---- Downloading a program ---------------------------------------------------
//
// "download gimp installer" (or any program, or a kind of program: "download
// a video player") asks for the program's installer FILE, not an install:
//
//  1. The distribution's package, fetched by its package manager without
//     installing it (apt-get download, dnf download, pacman -Sw, zypper
//     download) into the Downloads folder — deterministic, no website to
//     trust. The package is checked to exist in the package index first (a
//     fresh system may need `apt-get update`), and a package that is only a
//     snap wrapper is skipped: it is not the program.
//  2. Otherwise the program's official website: web search in the browser,
//     the candidate domain CROSS-CHECKED against Wikipedia (Wikidata P856 /
//     the article's own links), never trusted for its search rank; then the
//     site is opened and its download link for this computer's architecture
//     (uname -m / runtime.GOARCH) clicked, and the file landing in Downloads
//     is the confirmation.

/// The architecture name Go's `runtime.GOARCH` uses ("amd64", "arm64", …).
fn go_arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        "x86" => "386",
        "arm" => "arm",
        other => other,
    }
}

impl Runner {
    /// Runs a request to download a program. It reports whether the request
    /// was such a download (false: the usual ways).
    ///
    /// Go: `downloadProgramStep`.
    pub fn download_program_step(
        &mut self,
        ctx: &Ctx,
        res: Option<&Resolution>,
    ) -> (bool, anyhow::Result<()>) {
        let Some(res) = res else {
            return (false, Ok(()));
        };
        if res.action_id != "act.download" || self.deps.actuator.is_none() {
            return (false, Ok(()));
        }
        let mut act_on = res.act_on.clone();
        if act_on.is_empty() {
            act_on = res.concept_id.clone();
        }
        // A link on a page, or the site of a page, is the browser's download
        // flow (the link is clicked on the page shown).
        if act_on.is_empty()
            || act_on == "program"
            || self.s.graph().is_a(&act_on, "web.page.link")
            || self.s.graph().is_a(&act_on, "web.site")
        {
            return (false, Ok(()));
        }
        let mut prog = act_on.clone();
        if !self.s.graph().is_a(&prog, "program") {
            // A kind of program ("a video player"): one of the programs that
            // are it is realized, as installing a kind does.
            let sub = self.realize_kind(&prog);
            if sub.is_empty() {
                return (false, Ok(()));
            }
            prog = sub;
        }
        let mut name = res.concept_name.clone();
        if let Some(c) = self.s.graph().get(&prog)
            && !c.name.is_empty()
        {
            name = c.name.clone();
        }
        let mut notes: Vec<String> = Vec::new();
        // The browser shows the program's official website ("go to its
        // official website and download it"): "download it" is the download
        // link on the page the person is looking at — the package manager is
        // the fallback (the official site gives Linux users the distribution's
        // package).
        let (did, derr) = self.download_from_shown_site(ctx, &prog, &name, &mut notes);
        if did {
            if derr.is_ok() {
                return (true, Ok(()));
            }
            let why = derr.err().map(|e| e.to_string()).unwrap_or_default();
            self.event(
                "explore",
                &prog,
                "",
                &format!("the download from the shown site did not land: {why}"),
            );
            // The package way that follows is the site's own route for Linux.
            self.download_site_name = name.clone();
        }
        // 1. The distribution's package (no install).
        let (did, err) = self.download_program_package(ctx, &prog, &name, &mut notes);
        if did {
            return (true, err);
        }
        // 2. The program's official website, validated against Wikipedia.
        let (did, err) = self.download_program_from_website(ctx, &prog, &name, &mut notes);
        if did {
            return (true, err);
        }
        if notes.is_empty() {
            notes.push("no package and no official website could be found for it".to_string());
        }
        (
            true,
            Err(self.fail(
                ctx,
                &format!("{name} was not downloaded: {}", notes.join("; ")),
            )),
        )
    }

    /// Downloads a program from its official website when the browser shows
    /// that site now: the site is checked against Wikipedia's official website
    /// of the program (the page shown is trusted only when its domain is that
    /// one). It reports whether the shown site was the official one (false: no
    /// browser on screen, or another site is shown).
    ///
    /// Go: `downloadFromShownSite`.
    pub fn download_from_shown_site(
        &mut self,
        ctx: &Ctx,
        prog: &str,
        name: &str,
        notes: &mut Vec<String>,
    ) -> (bool, anyhow::Result<()>) {
        let (_, site) = self.browser_shows_site(ctx);
        if site.is_empty() || is_search_engine_domain(&registrable_domain(&domain_of_url(&site))) {
            return (false, Ok(()));
        }
        let official = match wikipedia_official_url(ctx, name) {
            Ok(u) if !u.is_empty() => u,
            _ => return (false, Ok(())),
        };
        let official_domain = registrable_domain(&domain_of_url(&official));
        if official_domain.is_empty() || !domain_is_official(&site, &official_domain) {
            return (false, Ok(()));
        }
        self.event(
            "plan",
            prog,
            "wikipedia",
            &format!(
                "the browser shows {site}, the official website of {name} ({official_domain}): the download link on it is clicked"
            ),
        );
        self.download_site_domain = official_domain.clone();
        let target = format!("https://{}", registrable_domain(&domain_of_url(&site)));
        self.download_from_official_site(ctx, prog, name, &official_domain, &target, notes)
    }

    // ---- 1. The package manager way -----------------------------------------

    /// Downloads a program's distribution package into the Downloads folder
    /// without installing it. It reports whether the package way could be used
    /// at all (false: no package for this distribution, no package manager, or
    /// the download failed — notes says which). When the lists are missing or
    /// stale the index is refreshed — and that refresh has a bounded budget,
    /// so a slow mirror never holds the task for minutes.
    ///
    /// Go: `downloadProgramPackage`.
    pub fn download_program_package(
        &mut self,
        ctx: &Ctx,
        prog: &str,
        name: &str,
        notes: &mut Vec<String>,
    ) -> (bool, anyhow::Result<()>) {
        let pkg = self.package_name_for(prog);
        if pkg.is_empty() {
            notes.push(format!("no package name is known for {name}"));
            return (false, Ok(()));
        }
        let tool = download_tool_here();
        if tool.is_empty() {
            notes
                .push("no package manager (apt-get, dnf, pacman, zypper) is installed".to_string());
            return (false, Ok(()));
        }
        let dir = downloads_dir_or_make();
        if dir.is_empty() {
            notes.push("the Downloads folder could not be made".to_string());
            return (false, Ok(()));
        }
        let cmd = package_download_command(&tool, &pkg, &dir);
        if cmd.is_empty() {
            notes.push(format!("no download command is known for {tool}"));
            return (false, Ok(()));
        }
        // What the package index says now (apt-cache show, dnf info …), read
        // once: a package it knows and that is only a snap wrapper is skipped
        // outright — it is not the program.
        let mut in_index = self.package_in_index(ctx, &tool, &pkg);
        if in_index && snap_stub_package(&pkg) {
            notes.push(format!(
                "the {pkg} package is only a snap wrapper, not the program"
            ));
            return (false, Ok(()));
        }
        // A fresh system (a container) ships with an empty package list:
        // nothing can be downloaded until it is refreshed — bounded, on the
        // host, so a slow mirror never holds the task for minutes.
        if !in_index && !package_index_present_fn(&tool) {
            if !self.refresh_package_index_bounded(ctx, &tool) {
                notes.push(format!(
                    "the {tool} package index is empty and refreshing it did not finish within {}",
                    go_duration_string(INDEX_UPDATE_BUDGET)
                ));
                return (false, Ok(()));
            }
            in_index = self.package_in_index(ctx, &tool, &pkg);
            if in_index && snap_stub_package(&pkg) {
                notes.push(format!(
                    "the {pkg} package is only a snap wrapper, not the program"
                ));
                return (false, Ok(()));
            }
        }
        // The download itself, with the lists the system has now: it works
        // when they are there and fails at once when they are not (then the
        // website way is tried).
        let before = download_files(&dir);
        match self.run_package_download(ctx, prog, &pkg, &tool, &cmd, &dir, &before) {
            Ok(()) => self.finish_package_download(&pkg, &tool, &dir, &before),
            Err(err) => {
                notes.push(format!("{cmd} failed: {err}"));
                (false, Ok(()))
            }
        }
    }

    /// Refreshes the package index with the bounded budget (see
    /// [`INDEX_UPDATE_BUDGET`]), recording what happened.
    ///
    /// Go: `refreshPackageIndexBounded`.
    pub fn refresh_package_index_bounded(&mut self, ctx: &Ctx, tool: &str) -> bool {
        self.event(
            "act",
            "act.update",
            "",
            &format!(
                "refresh the {tool} package index (at most {}) before trying the download again",
                go_duration_string(INDEX_UPDATE_BUDGET)
            ),
        );
        if self.update_package_index_bounded(ctx, INDEX_UPDATE_BUDGET) {
            return true;
        }
        self.event(
            "explore",
            "act.update",
            "",
            &format!(
                "the package index was not refreshed within {}: not waiting longer",
                go_duration_string(INDEX_UPDATE_BUDGET)
            ),
        );
        false
    }

    /// Runs the download command (visible in a shell terminal when there is
    /// one, on the host otherwise) and checks the package file landed in dir.
    ///
    /// Go: `runPackageDownload`.
    pub fn run_package_download(
        &mut self,
        ctx: &Ctx,
        prog: &str,
        pkg: &str,
        tool: &str,
        cmd: &str,
        dir: &str,
        before: &DownloadBaseline,
    ) -> anyhow::Result<()> {
        self.event(
            "act",
            prog,
            "",
            &format!("download the {pkg} package with {tool} (no install): {cmd}"),
        );
        self.subtask(
            3,
            &format!("Downloading the {pkg} package ({tool}) into {dir}"),
            true,
            None,
        );
        let done = || find_package_file(dir, before, pkg) != "";
        if let Some(err) = self.run_install(ctx, cmd, &format!("downloading {pkg}"), Some(&done)) {
            return Err(err);
        }
        let deadline = scaled_deadline(Duration::from_secs(10));
        loop {
            if find_package_file(dir, before, pkg) != "" {
                return Ok(());
            }
            if chrono::Utc::now() > deadline || ctx.is_done() {
                break;
            }
            sleep_ctx(ctx, Duration::from_millis(250));
        }
        anyhow::bail!("no package file appeared in {dir}")
    }

    /// Records the downloaded package as `last.downloaded` and completes the
    /// task with its path.
    ///
    /// Go: `finishPackageDownload`.
    pub fn finish_package_download(
        &mut self,
        pkg: &str,
        tool: &str,
        dir: &str,
        before: &DownloadBaseline,
    ) -> (bool, anyhow::Result<()>) {
        let file = find_package_file(dir, before, pkg);
        if file.is_empty() {
            return (false, Ok(()));
        }
        self.s.memory().set_fact(
            "last.downloaded",
            "file",
            serde_json::json!(file),
            0.95,
            "action",
            Duration::from_secs(30 * 60),
        );
        let mut msg =
            format!("downloaded {file} ({pkg} for this system via {tool}; not installed)");
        if !self.download_site_domain.is_empty() {
            // The official website was shown and its download link led to no
            // file: on Linux a project's download page points to the
            // distribution's package, which is what the package manager
            // fetches.
            msg = format!(
                "downloaded {file}: {}'s official website {} gives Linux users the distribution's package, fetched with {tool} (not installed)",
                self.download_site_name, self.download_site_domain
            );
            self.download_site_domain.clear();
            self.download_site_name.clear();
        }
        (true, self.finish(STATUS_COMPLETED, &msg))
    }

    /// The package a program is distributed as: the name of its start command
    /// (gimp, firefox, vlc), else the concept's own short name.
    ///
    /// Go: `packageNameFor`.
    pub fn package_name_for(&mut self, prog: &str) -> String {
        let pkg = launch_package(self, prog);
        if !pkg.is_empty() {
            return pkg;
        }
        if let Some(c) = self.s.graph().get(prog) {
            let mut n = short_name(prog).to_lowercase();
            if n.contains(' ') {
                n = c.name.to_lowercase().replace(' ', "-");
            }
            if !n.is_empty() && n != "program" {
                return n;
            }
        }
        String::new()
    }

    /// Reports whether the package index knows pkg (`apt-cache show`,
    /// `dnf info`, `pacman -Si`, `zypper info`).
    ///
    /// Go: `packageInIndex`.
    pub fn package_in_index(&mut self, ctx: &Ctx, tool: &str, pkg: &str) -> bool {
        if pkg.is_empty() {
            return false;
        }
        let args: Vec<&str> = match tool {
            "apt-get" => vec!["apt-cache", "show", pkg],
            "dnf" => vec!["dnf", "--cacheonly", "info", pkg],
            "pacman" => vec!["pacman", "-Si", pkg],
            "zypper" => vec!["zypper", "--non-interactive", "--no-refresh", "info", pkg],
            _ => return false,
        };
        let Some(text) = run_command_timeout(ctx, &args, Duration::from_secs(20)) else {
            return false;
        };
        if tool == "apt-get" {
            return apt_cache_show_has_package(&text, pkg);
        }
        !text.trim().is_empty()
    }

    // ---- 2. The official website way ----------------------------------------

    /// Downloads a program's installer from its official website: search the
    /// web, validate the candidate against Wikipedia's official website (the
    /// domain must be the same, subdomains allowed), open the site, click the
    /// download link for this computer's architecture, and verify the file
    /// landed in Downloads. It reports whether the website way could be
    /// attempted (false: Wikipedia knows no official site, the search matched
    /// no official domain, or no download link / file was found — notes says
    /// which).
    ///
    /// Go: `downloadProgramFromWebsite`.
    pub fn download_program_from_website(
        &mut self,
        ctx: &Ctx,
        prog: &str,
        name: &str,
        notes: &mut Vec<String>,
    ) -> (bool, anyhow::Result<()>) {
        let official = match wikipedia_official_url(ctx, name) {
            Ok(u) => u,
            Err(err) => {
                notes.push(format!(
                    "Wikipedia could not be asked for the official website of {name}: {err}"
                ));
                return (false, Ok(()));
            }
        };
        if official.is_empty() {
            notes.push(format!(
                "Wikipedia names no official website for {name}: not downloading from an unverified site"
            ));
            return (false, Ok(()));
        }
        let official_domain = registrable_domain(&domain_of_url(&official));
        if official_domain.is_empty() {
            notes.push(format!(
                "the official website {official:?} is not a usable address"
            ));
            return (false, Ok(()));
        }
        self.event(
            "plan",
            prog,
            "wikipedia",
            &format!(
                "the official website of {name} on Wikipedia is {official} ({official_domain})"
            ),
        );
        // Search the web in the browser. The search results are only
        // candidates: the domain Wikipedia names is what decides which one is
        // the real site.
        let search_url = format!(
            "https://duckduckgo.com/?q={}",
            query_escape(&format!("{name} official download"))
        );
        if let Err(err) = self.run_sub_request(
            ctx,
            &format!("go to {search_url}"),
            &format!("searching the web for the official download of {name}"),
        ) {
            notes.push(format!("the web search did not open: {err}"));
            return (false, Ok(()));
        }
        let mut target = String::new();
        let obs = self.observe(ctx, true);
        let cands = match &obs {
            Some(o) => page_link_domains(o),
            None => Vec::new(),
        };
        if cands.is_empty() {
            // The results could not be read as domains: the site Wikipedia
            // names is official by definition, so it is opened directly.
            target = official.clone();
        } else {
            for d in &cands {
                if domain_is_official(d, &official_domain) {
                    target = format!("https://{d}");
                    self.event(
                        "judge",
                        prog,
                        "wikipedia",
                        &format!(
                            "search result {d} matches the official domain {official_domain} on Wikipedia"
                        ),
                    );
                    break;
                }
            }
            if target.is_empty() {
                notes.push(format!(
                    "the search results ({}) do not name the official website {official_domain}: not downloading from an unverified site",
                    cands.join(", ")
                ));
                return (false, Ok(()));
            }
        }
        if let Err(err) = self.run_sub_request(
            ctx,
            &format!("go to {target}"),
            &format!("opening the official site of {name}"),
        ) {
            notes.push(format!("the official site {target} did not open: {err}"));
            return (false, Ok(()));
        }
        self.download_from_official_site(ctx, prog, name, &official_domain, &target, notes)
    }

    /// Clicks the download link on the program's official site shown in the
    /// browser and confirms the file landed in Downloads. Up to three pages
    /// are followed (a "download" button often opens the downloads page
    /// first). It reports whether the attempt was made (true) — err is nil
    /// when the file landed.
    ///
    /// Go: `downloadFromOfficialSite`.
    pub fn download_from_official_site(
        &mut self,
        ctx: &Ctx,
        prog: &str,
        name: &str,
        official_domain: &str,
        target: &str,
        notes: &mut Vec<String>,
    ) -> (bool, anyhow::Result<()>) {
        let dir = downloads_dir_or_make();
        if dir.is_empty() {
            notes.push("the Downloads folder could not be made".to_string());
            return (false, Ok(()));
        }
        let before = download_files(&dir);
        let arch = go_arch();
        // A "download" button often opens the downloads page first: the page
        // is read, its download link clicked, and up to three pages followed.
        for hop in 0..3 {
            let Some(obs) = self.observe(ctx, true) else {
                notes.push("the page could not be looked at".to_string());
                return (false, Ok(()));
            };
            if let Err(e) = self.s.ensure_evidence(ctx, &obs, "web.page.link", 0)
                && ctx.is_done()
            {
                return (false, Err(e));
            }
            // A site's download link is often a button (videolan.org's orange
            // "Download VLC"): a filled box with its label, read as a page
            // button — as much a download link as a coloured word.
            let mut evs = obs.evidence("web.page.link");
            evs.extend(obs.evidence("web.page.button"));
            let mut link = pick_arch_download_link(&evs, arch);
            if link.is_none() && hop < 2 {
                link = pick_generic_download_link(&evs);
            }
            let Some(link) = link else {
                let since = chrono::Utc::now() - chrono::Duration::seconds(60);
                let file = wait_for_new_download(ctx, &dir, &before, since, Duration::from_secs(2));
                if !file.is_empty() {
                    return self.finish_program_download(prog, name, &file, official_domain, arch);
                }
                notes.push(format!(
                    "no download link for linux/{arch} was found on {target}"
                ));
                return (false, Ok(()));
            };
            let (cx, cy) = link.rect.center();
            let word = link.detail_string("word");
            self.event(
                "act",
                "web.page.link",
                "",
                &format!("click the download link {word:?} at ({cx},{cy})"),
            );
            self.subtask(
                3,
                &format!("Clicking the download link {word:?} on {target}"),
                true,
                None,
            );
            if let Some(act) = self.deps.actuator.clone() {
                if let Err(err) = act.click(ctx, cx, cy) {
                    notes.push(format!("the download link could not be clicked: {err}"));
                    return (false, Ok(()));
                }
            }
            let since = chrono::Utc::now() - chrono::Duration::seconds(5);
            let file = wait_for_new_download(ctx, &dir, &before, since, Duration::from_secs(20));
            if !file.is_empty() {
                return self.finish_program_download(prog, name, &file, official_domain, arch);
            }
            // Nothing landed: the link led to another page (the downloads
            // page).
            notes.push(format!("clicking {word:?} did not download a file"));
            sleep_ctx(ctx, Duration::from_millis(1500));
        }
        // Still on the site: a last look for a file that landed after the last
        // click.
        let since = chrono::Utc::now() - chrono::Duration::seconds(30);
        let file = wait_for_new_download(ctx, &dir, &before, since, Duration::from_secs(2));
        if !file.is_empty() {
            return self.finish_program_download(prog, name, &file, official_domain, arch);
        }
        (
            false,
            Err(anyhow::anyhow!(
                "no file landed in {dir} after the download links on {target}"
            )),
        )
    }

    /// Records the file and completes the task.
    ///
    /// Go: `finishProgramDownload`.
    pub fn finish_program_download(
        &mut self,
        prog: &str,
        name: &str,
        file: &str,
        official_domain: &str,
        arch: &str,
    ) -> (bool, anyhow::Result<()>) {
        let _ = prog;
        self.s.memory().set_fact(
            "last.downloaded",
            "file",
            serde_json::json!(file),
            0.95,
            "action",
            Duration::from_secs(30 * 60),
        );
        (
            true,
            self.finish(
                STATUS_COMPLETED,
                &format!(
                    "downloaded {file} (the {name} installer for linux/{arch} from its official site {official_domain}, whose domain was confirmed on Wikipedia)"
                ),
            ),
        )
    }
}

/// Go's `time.Duration.String()` for the durations the messages print
/// ("1m15s", "20s"): hours, minutes and seconds with Go's fraction trimming.
pub(crate) fn go_duration_string(d: Duration) -> String {
    let nanos = d.as_nanos();
    if nanos == 0 {
        return "0s".to_string();
    }
    if nanos < 1_000 {
        return format!("{nanos}ns");
    }
    if nanos < 1_000_000 {
        return trim_go_fraction(nanos as f64 / 1_000.0, "µs");
    }
    if nanos < 1_000_000_000 {
        return trim_go_fraction(nanos as f64 / 1_000_000.0, "ms");
    }
    let total_secs = d.as_secs_f64();
    let hours = (total_secs / 3600.0).floor() as u64;
    let mins = ((total_secs - hours as f64 * 3600.0) / 60.0).floor() as u64;
    let secs = total_secs - hours as f64 * 3600.0 - mins as f64 * 60.0;
    let mut out = String::new();
    if hours > 0 {
        out.push_str(&hours.to_string());
        out.push('h');
    }
    if hours > 0 || mins > 0 {
        out.push_str(&mins.to_string());
        out.push('m');
    }
    out.push_str(&trim_go_fraction(secs, "s"));
    out
}

/// A number with Go's trailing-zero trimming (`1.5`, `15`, `0`) plus its unit.
fn trim_go_fraction(v: f64, unit: &str) -> String {
    let mut s = format!("{v:.9}");
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    format!("{s}{unit}")
}

/// Runs a command and returns its combined output, or `None` when it fails,
/// cannot start or does not finish within `timeout` (Go's
/// `exec.CommandContext(ctx, …).CombinedOutput()` with a timeout context).
/// The pipes are drained while the command runs (as Go's `CombinedOutput`
/// does), so a command printing more than a pipe buffer never blocks.
fn run_command_timeout(ctx: &Ctx, args: &[&str], timeout: Duration) -> Option<String> {
    let (first, rest) = args.split_first()?;
    let mut child = std::process::Command::new(first)
        .args(rest)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .ok()?;
    fn drain<R: std::io::Read + Send + 'static>(
        r: Option<R>,
    ) -> std::thread::JoinHandle<Vec<u8>> {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut r) = r {
                let _ = std::io::Read::read_to_end(&mut r, &mut buf);
            }
            buf
        })
    }
    let stdout = drain(child.stdout.take());
    let stderr = drain(child.stderr.take());
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let mut text =
                    String::from_utf8_lossy(&stdout.join().unwrap_or_default()).to_string();
                text.push_str(&String::from_utf8_lossy(&stderr.join().unwrap_or_default()));
                if !status.success() {
                    return None;
                }
                return Some(text);
            }
            Ok(None) => {
                if std::time::Instant::now() > deadline || ctx.is_done() {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => return None,
        }
    }
}

/// Test seam for [`package_index_present`] (Go's `packageIndexPresentFn`).
static PACKAGE_INDEX_PRESENT_FN: std::sync::Mutex<Option<fn(&str) -> bool>> =
    std::sync::Mutex::new(None);

/// Replaces what [`package_index_present`] reports (`None` restores the real
/// check).
pub fn set_package_index_present_fn(f: Option<fn(&str) -> bool>) {
    *PACKAGE_INDEX_PRESENT_FN
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = f;
}

/// Go: `packageIndexPresentFn`.
fn package_index_present_fn(tool: &str) -> bool {
    if let Some(f) = *PACKAGE_INDEX_PRESENT_FN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
    {
        return f(tool);
    }
    package_index_present(tool)
}

/// Reports whether the package manager has a package index on disk at all: a
/// fresh container has none until it is updated.
///
/// Go: `packageIndexPresent`.
pub fn package_index_present(tool: &str) -> bool {
    let has = |pattern: &str| glob_has_file(pattern);
    match tool {
        "apt-get" => has("/var/lib/apt/lists/*_Packages*") || has("/var/lib/apt/lists/*_packages*"),
        "dnf" => has("/var/cache/dnf/*/repodata/*") || has("/var/cache/dnf/repodata/*"),
        "pacman" => has("/var/lib/pacman/sync/*.db"),
        "zypper" => has("/var/cache/zypp/solv/*/solv") || has("/var/cache/zypp/raw/*"),
        _ => false,
    }
}

/// Whether a glob pattern names a non-directory, non-empty file (Go's
/// `filepath.Glob` + `os.Stat`). Only `*` and `?` within a path component are
/// supported — the patterns [`package_index_present`] uses.
fn glob_has_file(pattern: &str) -> bool {
    fn wildcard(pat: &str, s: &str) -> bool {
        fn m(p: &[char], t: &[char]) -> bool {
            if p.is_empty() {
                return t.is_empty();
            }
            match p[0] {
                '*' => (0..=t.len()).any(|i| m(&p[1..], &t[i..])),
                '?' => !t.is_empty() && m(&p[1..], &t[1..]),
                c => !t.is_empty() && t[0] == c && m(&p[1..], &t[1..]),
            }
        }
        m(
            &pat.chars().collect::<Vec<_>>(),
            &s.chars().collect::<Vec<_>>(),
        )
    }
    fn walk(comps: &[&str], dir: &std::path::Path) -> bool {
        let Some((comp, rest)) = comps.split_first() else {
            return std::fs::metadata(dir)
                .map(|m| !m.is_dir() && m.len() > 0)
                .unwrap_or(false);
        };
        if comp.contains('*') || comp.contains('?') {
            let Ok(rd) = std::fs::read_dir(dir) else {
                return false;
            };
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                if wildcard(comp, &name) && walk(rest, &e.path()) {
                    return true;
                }
            }
            return false;
        }
        walk(rest, &dir.join(comp))
    }
    let (start, rest) = match pattern.strip_prefix('/') {
        Some(r) => (std::path::PathBuf::from("/"), r),
        None => (std::path::PathBuf::from("."), pattern),
    };
    let comps: Vec<&str> = rest.split('/').filter(|c| !c.is_empty()).collect();
    walk(&comps, &start)
}

/// The distribution's ID and ID_LIKE from `/etc/os-release`.
///
/// Go: `distroIdentity`.
pub fn distro_identity() -> (String, String) {
    let Ok(raw) = std::fs::read_to_string("/etc/os-release") else {
        return (String::new(), String::new());
    };
    let mut id = String::new();
    let mut like = String::new();
    for line in raw.split('\n') {
        let line = line.trim();
        if let Some(v) = line.strip_prefix("ID=") {
            id = v.trim_matches('"').to_lowercase();
        } else if let Some(v) = line.strip_prefix("ID_LIKE=") {
            like = v.trim_matches('"').to_lowercase();
        }
    }
    (id, like)
}

/// The package manager to fetch a package with on a distribution: the
/// distribution's own first (apt-get on Debian/Ubuntu, dnf on Fedora, pacman
/// on Arch, zypper on openSUSE), else any installed one. `has` says whether a
/// tool exists on this computer.
///
/// Go: `pickDownloadTool`.
pub fn pick_download_tool(id: &str, like: &str, has: &dyn Fn(&str) -> bool) -> String {
    let family = format!("{id} {like}");
    let has_family = |words: &[&str]| words.iter().any(|w| family.contains(w));
    if has_family(&["debian", "ubuntu"]) {
        if has("apt-get") {
            return "apt-get".to_string();
        }
    } else if has_family(&["fedora", "rhel", "centos"]) {
        if has("dnf") {
            return "dnf".to_string();
        }
    } else if has_family(&["arch", "manjaro"]) {
        if has("pacman") {
            return "pacman".to_string();
        }
    } else if has_family(&["suse"]) && has("zypper") {
        return "zypper".to_string();
    }
    for t in ["apt-get", "dnf", "pacman", "zypper"] {
        if has(t) {
            return t.to_string();
        }
    }
    String::new()
}

/// [`pick_download_tool`] for this computer.
///
/// Go: `downloadToolHere`.
pub fn download_tool_here() -> String {
    let (id, like) = distro_identity();
    pick_download_tool(&id, &like, &|t| tool_available(t))
}

/// The command that fetches a package into dir WITHOUT installing it, or ""
/// for an unknown package manager.
///
/// Go: `packageDownloadCommand`.
pub fn package_download_command(tool: &str, pkg: &str, dir: &str) -> String {
    if pkg.is_empty() || dir.is_empty() {
        return String::new();
    }
    let q = shell_quote(pkg);
    let c = match tool {
        "apt-get" => format!("apt-get download {q}"),
        "dnf" => format!("dnf download {q}"),
        "pacman" => format!("pacman -Sw --noconfirm {q}"),
        "zypper" => format!("zypper --non-interactive download {q}"),
        _ => return String::new(),
    };
    format!("cd {} && {c}", shell_quote(dir))
}

/// Reads `apt-cache show` output and reports whether it describes the package
/// pkg (a paragraph with a "Package: pkg" header).
///
/// Go: `aptCacheShowHasPackage`.
pub fn apt_cache_show_has_package(show: &str, pkg: &str) -> bool {
    let want = pkg.trim().to_lowercase();
    if want.is_empty() {
        return false;
    }
    for para in show.split("\n\n") {
        for line in para.split('\n') {
            let line = line.trim();
            let low = line.to_lowercase();
            if !low.starts_with("package:") {
                continue;
            }
            let name = line["package:".len()..].trim();
            if name.eq_ignore_ascii_case(&want) {
                return true;
            }
        }
    }
    false
}

/// The user's Downloads folder, made if it does not exist yet (a fresh account
/// may have none).
///
/// Go: `downloadsDirOrMake`.
pub fn downloads_dir_or_make() -> String {
    if let d = crate::downloads_dir()
        && !d.is_empty()
    {
        return d;
    }
    let home = home_dir();
    if home.is_empty() {
        return String::new();
    }
    let d = join_path(&home, "Downloads");
    if std::fs::create_dir_all(&d).is_err() {
        return String::new();
    }
    d
}

/// A folder's files with their modification times, taken before a download:
/// what is already there (and unchanged) is not this download.
///
/// Go: `downloadBaseline`.
pub type DownloadBaseline = std::collections::HashMap<String, std::time::SystemTime>;

/// Records the files in a folder and when they were changed.
///
/// Go: `downloadFiles`.
pub fn download_files(dir: &str) -> DownloadBaseline {
    let mut out = DownloadBaseline::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }
        if let Ok(st) = e.metadata()
            && let Ok(m) = st.modified()
        {
            out.insert(name, m);
        }
    }
    out
}

/// Finds the file a download added to dir: a new, non-empty, finished file
/// (not a ".part"/".crdownload" in progress) — or an existing one the download
/// replaced (its modification time moved) — preferring one named after pkg
/// (gimp_3.2.2_amd64.deb) and a package extension.
///
/// Go: `newDownloadFile`.
pub fn new_download_file(dir: &str, before: &DownloadBaseline, pkg: &str) -> String {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return String::new();
    };
    let low_pkg = pkg.to_lowercase();
    let mut best = String::new();
    let mut best_score = 0i32;
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }
        let low = name.to_lowercase();
        if [".part", ".crdownload", ".tmp", ".download"]
            .iter()
            .any(|ext| low.ends_with(ext))
        {
            continue;
        }
        let path = join_path(dir, &name);
        let Ok(st) = std::fs::metadata(&path) else {
            continue;
        };
        if st.len() == 0 {
            continue;
        }
        if let Some(prev) = before.get(&name)
            && let Ok(m) = st.modified()
            && m <= *prev
        {
            continue; // already here before the download and not written since
        }
        let mut score = 1i32;
        if !low_pkg.is_empty() && low.contains(&low_pkg) {
            score += 3;
        }
        for ext in PACKAGE_EXTS {
            if low.ends_with(ext) || low.contains(&format!("{ext}.")) {
                score += 2;
                break;
            }
        }
        if score > best_score {
            best = path;
            best_score = score;
        }
    }
    best
}

/// The package extensions a finished download carries.
const PACKAGE_EXTS: &[&str] = &[
    ".deb",
    ".rpm",
    ".pkg.tar",
    ".dmg",
    ".msi",
    ".exe",
    ".appimage",
    ".tar.xz",
    ".tar.gz",
    ".flatpak",
];

/// The package file a successful download left in dir: a new (or rewritten)
/// file, else a package file named after pkg that was already in Downloads —
/// `apt-get download` keeps the archive's own timestamp, so re-downloading the
/// same version leaves the file looking unchanged.
///
/// Go: `findPackageFile`.
pub fn find_package_file(dir: &str, before: &DownloadBaseline, pkg: &str) -> String {
    let f = new_download_file(dir, before, pkg);
    if !f.is_empty() {
        return f;
    }
    existing_package_file(dir, pkg)
}

/// A finished package file named after pkg in dir.
///
/// Go: `existingPackageFile`.
pub fn existing_package_file(dir: &str, pkg: &str) -> String {
    let low_pkg = pkg.to_lowercase();
    if low_pkg.is_empty() {
        return String::new();
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return String::new();
    };
    let mut best = String::new();
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }
        let low = name.to_lowercase();
        if !low.contains(&low_pkg) {
            continue;
        }
        let ok_ext = PACKAGE_EXTS
            .iter()
            .any(|ext| low.ends_with(ext) || low.contains(&format!("{ext}.")));
        if !ok_ext {
            continue;
        }
        let path = join_path(dir, &name);
        if let Ok(st) = std::fs::metadata(&path)
            && st.len() > 0
        {
            best = path;
        }
    }
    best
}

/// Waits for a file to land in dir (new since before, its size holding
/// between two polls).
///
/// Go: `waitForNewDownload`.
pub fn wait_for_new_download(
    ctx: &Ctx,
    dir: &str,
    before: &DownloadBaseline,
    since: chrono::DateTime<chrono::Utc>,
    timeout: Duration,
) -> String {
    let deadline = scaled_deadline(timeout);
    let mut sizes: std::collections::HashMap<String, u64> = std::collections::HashMap::new();
    while chrono::Utc::now() < deadline && ctx.is_live() {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                if name.starts_with('.') {
                    continue;
                }
                if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                    continue;
                }
                let low = name.to_lowercase();
                if [".part", ".crdownload", ".tmp", ".download"]
                    .iter()
                    .any(|ext| low.ends_with(ext))
                {
                    continue;
                }
                let path = join_path(dir, &name);
                let Ok(st) = std::fs::metadata(&path) else {
                    continue;
                };
                if st.len() == 0 {
                    continue;
                }
                let Ok(m) = st.modified() else {
                    continue;
                };
                if let Some(prev) = before.get(&name)
                    && m <= *prev
                {
                    continue;
                }
                if chrono::DateTime::<chrono::Utc>::from(m) < since {
                    continue;
                }
                if let Some(prev) = sizes.get(&name)
                    && *prev == st.len()
                {
                    return path;
                }
                sizes.insert(name, st.len());
            }
        }
        sleep_ctx(ctx, Duration::from_millis(500));
    }
    String::new()
}

/// The score of a page link for downloading the installer on this computer:
/// linux and the architecture, a file, a package extension, the word
/// "download"; another OS or architecture costs points.
///
/// Go: `downloadLinkScore`.
pub fn download_link_score(line: &str, word: &str, text: &str, is_file: bool, arch: &str) -> i32 {
    let hay = format!("{line} {word} {text}").to_lowercase();
    let mut score = 0i32;
    if hay.contains("linux") {
        score += 3;
    }
    for k in arch_keywords(arch) {
        if !k.is_empty() && hay.contains(&k) {
            score += 3;
            break;
        }
    }
    if is_file {
        score += 2;
    }
    for ext in [
        ".tar.xz",
        ".tar.gz",
        ".tar.bz2",
        ".appimage",
        ".deb",
        ".rpm",
        ".run",
        ".sh",
        ".flatpak",
    ] {
        if hay.contains(ext) {
            score += 2;
            break;
        }
    }
    if hay.contains("download") || hay.contains("installer") || hay.contains("binaries") {
        score += 1;
    }
    let fields: Vec<String> = hay.split_whitespace().map(str::to_string).collect();
    let mut other: Vec<&str> = vec![
        "windows", "macos", "mac", "dmg", "msi", ".exe", "win64", "win32",
    ];
    match arch {
        "amd64" => other.extend(["arm64", "aarch64", "armhf", "i386", "i686"]),
        "arm64" => other.extend(["amd64", "x86_64", "i386", "i686"]),
        _ => {}
    }
    if contains_any_token(&fields, &other) {
        score -= 4;
    }
    score
}

/// Picks the page link that downloads the installer for this computer (linux
/// + this architecture): the highest-scoring link, and only one that actually
/// names linux/the architecture or a package file (a bare "download" button is
/// not it — [`pick_generic_download_link`] is for that).
///
/// Go: `pickArchDownloadLink`.
pub fn pick_arch_download_link(
    evs: &[std::sync::Arc<Evidence>],
    arch: &str,
) -> Option<std::sync::Arc<Evidence>> {
    let mut best: Option<std::sync::Arc<Evidence>> = None;
    let mut best_score = 0i32;
    for e in evs {
        let s = download_link_score(
            &e.detail_string("line"),
            &e.detail_string("word"),
            &e.detail_string("text"),
            e.detail_bool("file"),
            arch,
        );
        if s > best_score {
            best_score = s;
            best = Some(e.clone());
        }
    }
    if best_score < 4 {
        return None;
    }
    best
}

/// Picks a "download" link on the page (the button that opens the downloads
/// page) when no architecture-specific link is shown.
///
/// Go: `pickGenericDownloadLink`.
pub fn pick_generic_download_link(
    evs: &[std::sync::Arc<Evidence>],
) -> Option<std::sync::Arc<Evidence>> {
    let mut best: Option<std::sync::Arc<Evidence>> = None;
    let mut best_score = 0i32;
    for e in evs {
        let s = download_link_score(
            &e.detail_string("line"),
            &e.detail_string("word"),
            &e.detail_string("text"),
            e.detail_bool("file"),
            "",
        );
        if s > best_score {
            best_score = s;
            best = Some(e.clone());
        }
    }
    if best_score < 1 {
        return None;
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn go_duration_string_matches_go() {
        // Go's `time.Duration.String()`: "1m15s" for indexUpdateBudget.
        assert_eq!(go_duration_string(INDEX_UPDATE_BUDGET), "1m15s");
        assert_eq!(go_duration_string(Duration::from_secs(20)), "20s");
        assert_eq!(go_duration_string(Duration::from_secs(3661)), "1h1m1s");
        assert_eq!(go_duration_string(Duration::from_millis(1500)), "1.5s");
        assert_eq!(go_duration_string(Duration::from_millis(500)), "500ms");
        assert_eq!(go_duration_string(Duration::ZERO), "0s");
    }

    #[test]
    fn wiki_json_readers() {
        let pageprops = br#"{"query":{"pages":{"123":{"pageprops":{"wikibase_item":"Q1234"}}}}}"#;
        assert_eq!(wikibase_item_of(pageprops), "Q1234");
        assert_eq!(wikibase_item_of(b"not json"), "");

        let wikidata = br#"{"entities":{"Q1234":{"claims":{"P856":[
            {"rank":"normal","mainsnak":{"datavalue":{"value":"https://fallback.example"}}},
            {"rank":"preferred","mainsnak":{"datavalue":{"value":"https://www.gimp.org/"}}},
            {"rank":"normal","mainsnak":{"datavalue":{"value":"ftp://ignored"}}}
        ]}}}}"#;
        assert_eq!(
            wikidata_official_website(wikidata, "Q1234"),
            "https://www.gimp.org/"
        );
        let normal_only = br#"{"entities":{"Q1":{"claims":{"P856":[
            {"rank":"normal","mainsnak":{"datavalue":{"value":"https://example.org"}}}
        ]}}}}"#;
        assert_eq!(
            wikidata_official_website(normal_only, "Q1"),
            "https://example.org"
        );
        assert_eq!(wikidata_official_website(b"{}", "Q1"), "");

        let parse = br#"{"parse":{"externallinks":["https://www.gimp.org/","https://en.wikipedia.org/wiki/GIMP"]}}"#;
        assert_eq!(
            parse_externallinks(parse),
            vec![
                "https://www.gimp.org/",
                "https://en.wikipedia.org/wiki/GIMP"
            ]
        );
    }

    #[test]
    fn official_site_picked_from_external_links() {
        let links: Vec<String> = [
            "https://en.wikipedia.org/wiki/GIMP",
            "https://www.gimp.org/downloads",
            "https://www.gimp.org/",
            "https://other.example/page",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(
            pick_official_from_extlinks("GIMP", &links),
            "https://gimp.org"
        );
        // No name match: the commonest domain named at least twice.
        let stray: Vec<String> = [
            "https://a.example",
            "https://b.example",
            "https://b.example/2",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(
            pick_official_from_extlinks("zzz", &stray),
            "https://b.example"
        );
        assert_eq!(
            pick_official_from_extlinks("zzz", &["https://a.example".to_string()]),
            ""
        );
        assert_eq!(pick_official_from_extlinks("GIMP", &[]), "");
    }

    #[test]
    fn url_and_domain_helpers() {
        assert_eq!(
            domain_of_url("https://www.gimp.org/downloads"),
            "www.gimp.org"
        );
        assert_eq!(
            domain_of_url("http://user@example.org:8080/x"),
            "example.org"
        );
        assert_eq!(domain_of_url("example.org."), "example.org");
        assert_eq!(domain_of_url(""), "");
        assert_eq!(registrable_domain("download.mozilla.org"), "mozilla.org");
        assert_eq!(registrable_domain("a.b.co.uk"), "b.co.uk");
        assert_eq!(registrable_domain("www.example.com"), "example.com");
        assert!(is_reference_domain("en.wikipedia.org"));
        assert!(!is_reference_domain("gimp.org"));
        assert!(is_search_engine_domain("duckduckgo.com"));
        assert!(!is_search_engine_domain("gimp.org"));
    }

    #[test]
    fn arch_keywords_match_go() {
        assert_eq!(
            arch_keywords("amd64"),
            vec!["amd64", "x86_64", "x86-64", "x64", "64-bit", "64bit"]
        );
        assert_eq!(arch_keywords("arm64"), vec!["arm64", "aarch64"]);
        assert_eq!(arch_keywords("riscv64"), vec!["riscv64"]);
        assert!(arch_keywords("").is_empty());
    }

    #[test]
    fn query_and_path_escape() {
        assert_eq!(query_escape("VLC media player"), "VLC+media+player");
        assert_eq!(query_escape("a&b=c"), "a%26b%3Dc");
        assert_eq!(path_escape("Q1234"), "Q1234");
        assert_eq!(path_escape("a/b"), "a%2Fb");
    }
}

/// The download_program_test.go cases of the Wikipedia/Wikidata answers.
#[cfg(test)]
mod download_program_tests {
    use super::*;

    /// The official website comes from Wikidata's P856 claim (preferred rank
    /// first), else from the article's external links — a lookalike domain is
    /// never taken for the official one.
    ///
    /// Go: `TestOfficialWebsiteFromWikipediaAnswers` (download_program_test.go).
    #[test]
    fn official_website_from_wikipedia_answers() {
        let props = br#"{"query":{"pages":{"12628":{"pageid":12628,"title":"GIMP","pageprops":{"wikibase_item":"Q8038"}}}}}"#;
        assert_eq!(wikibase_item_of(props), "Q8038");
        let entity = br#"{"entities":{"Q8038":{"claims":{"P856":[{"rank":"normal","mainsnak":{"datavalue":{"type":"string","value":"https://www.gimp.org/"}}},{"rank":"preferred","mainsnak":{"datavalue":{"type":"string","value":"https://gimp.org"}}}],"P1324":[{"rank":"normal","mainsnak":{"datavalue":{"value":"https://gitlab.gnome.org/GNOME/gimp"}}}]}}}}"#;
        assert_eq!(
            wikidata_official_website(entity, "Q8038"),
            "https://gimp.org"
        );
        let parse = br#"{"parse":{"externallinks":["https://www.gimp.org/news/","https://docs.gimp.org/2.10/","https://gitlab.gnome.org/GNOME/gimp","https://en.wikipedia.org/wiki/GIMP","https://web.archive.org/web/1/https://gimp.org"]}}"#;
        let links = parse_externallinks(parse);
        assert_eq!(links.len(), 5, "externallinks = {links:?}");
        assert_eq!(
            pick_official_from_extlinks("GIMP", &links),
            "https://gimp.org"
        );
        // A lookalike domain among the links is not the official one.
        let lookalike = [
            "https://gimp-download.com/",
            "https://www.gimp.org/",
            "https://www.gimp.org/docs/",
        ]
        .map(String::from);
        assert_eq!(
            pick_official_from_extlinks("GIMP", &lookalike),
            "https://gimp.org"
        );
    }
}

/// Go: `download_program_test.go` — the cases whose functions the Rust module
/// has (the download flow itself — `pickDownloadTool`, `packageDownloadCommand`,
/// `aptCacheShowHasPackage`, `newDownloadFile`, `pickArchDownloadLink`,
/// `downloadProgramStep`, `downloadProgramPackage` — is still to be ported).
#[cfg(test)]
mod download_flow_tests {
    use super::*;
    use crate::test_support::new_test_space;

    /// A program can be downloaded, not only a page link: the plans of
    /// `act.download` on a program include a package-manager way (`act.run`)
    /// and an official-site way (`act.click`), and the page-link way is still
    /// there (Go: `TestDownloadProgramResolutionAndPlans`).
    #[test]
    fn download_program_resolution_and_plans() {
        let g = crate::seed_graph();
        let res = resolve_local(&g, "download gimp installer");
        match &res {
            Some(r) => {
                assert_eq!(r.concept_id, "app.gimp", "download gimp installer → {r:?}");
                assert_eq!(
                    r.action_id, "act.download",
                    "download gimp installer → {r:?}"
                );
            }
            None => panic!("download gimp installer → nil"),
        }
        let s = new_test_space();
        let plans = s.plans("act.download", "app.gimp");
        assert!(
            !plans.is_empty(),
            "no way to download a program (only page links had ways)"
        );
        let mut run_way = false;
        let mut click_way = false;
        for p in &plans {
            if p.scope != "program" {
                continue;
            }
            if p.primitive == "act.run" {
                run_way = true;
            }
            if p.primitive == "act.click" {
                click_way = true;
            }
        }
        assert!(
            run_way,
            "no package-manager (act.run) way for a program: {plans:?}"
        );
        assert!(
            click_way,
            "no official-site (act.click) way for a program: {plans:?}"
        );
        // The page-link download way is still there.
        let link_plans = s.plans("act.download", "web.page.link");
        assert!(
            !link_plans.is_empty() && link_plans[0].primitive == "act.click",
            "page link download way lost: {link_plans:?}"
        );
    }

    /// A candidate domain is the official one when it is the same registrable
    /// domain (or a subdomain); a lookalike is not
    /// (Go: `TestDomainIsOfficial`).
    #[test]
    fn domain_is_official_matches_the_registrable_domain() {
        for (candidate, official, want) in [
            ("www.gimp.org", "gimp.org", true),
            ("gimp.org", "gimp.org", true),
            ("https://www.gimp.org/downloads/", "https://gimp.org", true),
            ("download.mozilla.org", "mozilla.org", true),
            ("gimp-download.com", "gimp.org", false),
            ("gimp.org.evil.com", "gimp.org", false),
            ("notgimp.org", "gimp.org", false),
            ("gimp.org", "example.com", false),
            ("", "gimp.org", false),
        ] {
            assert_eq!(
                domain_is_official(candidate, official),
                want,
                "domain_is_official({candidate:?}, {official:?})"
            );
        }
    }
}

/// Go: `download_program_test.go` — the package-manager helpers, the package
/// file finder and the architecture download link pick.
#[cfg(test)]
mod download_helpers_tests {
    use super::*;
    use crate::test_support::TempDir;
    use serde_json::json;
    use std::sync::Arc;

    /// Go: `TestPickDownloadTool`.
    #[test]
    fn pick_download_tool_picks_the_distributions_tool() {
        let cases: &[(&str, &str, &[&str], &str)] = &[
            ("ubuntu", "debian", &["apt-get", "dnf"], "apt-get"),
            ("debian", "debian", &["apt-get"], "apt-get"),
            ("fedora", "", &["dnf", "apt-get"], "dnf"),
            ("arch", "", &["pacman"], "pacman"),
            ("manjaro", "arch", &["pacman"], "pacman"),
            ("opensuse-leap", "opensuse suse", &["zypper"], "zypper"),
            ("ubuntu", "debian", &["dnf"], "dnf"), // apt missing: any installed one
            ("nixos", "", &["apt-get"], "apt-get"), // unknown family: any installed one
            ("nixos", "", &[], ""),                // nothing installed
        ];
        for (id, like, tools, want) in cases {
            let has = |t: &str| tools.iter().any(|x| x == &t);
            let got = pick_download_tool(id, like, &has);
            assert_eq!(
                got, *want,
                "pick_download_tool({id:?}, {like:?}, {tools:?}) = {got:?}, want {want:?}"
            );
        }
    }

    /// Go: `TestPackageDownloadCommands`.
    #[test]
    fn package_download_commands() {
        let dir = "/home/user/Downloads";
        let cases: &[(&str, &str, &str)] = &[
            (
                "apt-get",
                "gimp",
                "cd '/home/user/Downloads' && apt-get download 'gimp'",
            ),
            (
                "dnf",
                "gimp",
                "cd '/home/user/Downloads' && dnf download 'gimp'",
            ),
            (
                "pacman",
                "gimp",
                "cd '/home/user/Downloads' && pacman -Sw --noconfirm 'gimp'",
            ),
            (
                "zypper",
                "gimp",
                "cd '/home/user/Downloads' && zypper --non-interactive download 'gimp'",
            ),
            ("unknown", "gimp", ""),
        ];
        for (tool, pkg, want) in cases {
            let got = package_download_command(tool, pkg, dir);
            assert_eq!(got, *want, "package_download_command({tool:?}, {pkg:?})");
        }
        // An empty package must give no command.
        assert_eq!(package_download_command("apt-get", "", dir), "");
        // None of the commands installs the package.
        for tool in ["apt-get", "dnf", "pacman", "zypper"] {
            let cmd = package_download_command(tool, "gimp", dir);
            assert!(
                !cmd.contains(" install"),
                "{tool} command installs instead of downloading: {cmd:?}"
            );
        }
    }

    /// Go: `TestAptCacheShowHasPackage`.
    #[test]
    fn apt_cache_show_has_package_matches_the_package_name() {
        let show = "Package: gimp\nVersion: 3.2.2-1\nArchitecture: amd64\n\nPackage: gimp-data\nVersion: 3.2.2-1\n";
        assert!(
            apt_cache_show_has_package(show, "gimp"),
            "gimp not found in apt-cache show output"
        );
        assert!(
            !apt_cache_show_has_package(show, "firefox"),
            "firefox reported present"
        );
        assert!(
            !apt_cache_show_has_package("Package: gimp-data\nVersion: 1\n", "gimp"),
            "gimp-data must not count as gimp"
        );
        assert!(
            !apt_cache_show_has_package("", "gimp"),
            "empty output must not match"
        );
    }

    /// Go: `TestNewDownloadFile`.
    #[test]
    fn new_download_file_finds_the_finished_file() {
        let dir = TempDir::new("dl-newfile");
        let d = dir.str();
        std::fs::write(dir.join("old.deb"), b"old").expect("write");
        std::fs::write(dir.join("gimp_3.deb.part"), b"part").expect("write");
        std::fs::write(dir.join("empty"), b"").expect("write");
        let before = download_files(&d);
        assert_eq!(
            new_download_file(&d, &before, "gimp"),
            "",
            "nothing finished yet"
        );
        // Make sure the new file's mtime differs from "now" when the
        // filesystem has a coarse timestamp (the file is new anyway: it was
        // not in `before`).
        std::fs::write(dir.join("gimp_3.2_amd64.deb"), b"deb").expect("write");
        assert_eq!(
            new_download_file(&d, &before, "gimp"),
            dir.join("gimp_3.2_amd64.deb")
        );
        // A package already in Downloads is still found by its name (in a
        // folder without a ".part" in progress: that suffix is only filtered
        // by `new_download_file`, as in Go).
        assert_eq!(
            find_package_file(&d, &DownloadBaseline::new(), "gimp"),
            dir.join("gimp_3.2_amd64.deb")
        );
        let clean = TempDir::new("dl-existing");
        std::fs::write(clean.join("gimp_3.2_amd64.deb"), b"deb").expect("write");
        assert_eq!(
            existing_package_file(&clean.str(), "gimp"),
            clean.join("gimp_3.2_amd64.deb")
        );
    }

    /// Go: `TestArchDownloadLinkSelection`.
    #[test]
    fn arch_download_link_selection() {
        let ev = |word: &str, line: &str, file: bool| -> Arc<Evidence> {
            Arc::new(Evidence {
                concept_id: "web.page.link".into(),
                prober_id: "pixel.page-text".into(),
                conf: 0.85,
                details: std::collections::HashMap::from([
                    ("word".to_string(), json!(word)),
                    ("text".to_string(), json!(word)),
                    ("line".to_string(), json!(line)),
                    ("file".to_string(), json!(file)),
                ]),
                ..Default::default()
            })
        };
        let evs = vec![
            ev("Download", "Download GIMP 3.2.8 for Windows (x64)", false),
            ev("Download", "Download GIMP 3.2.8 for macOS (dmg)", false),
            ev(
                "gimp-3.2.8.tar.xz",
                "Download gimp-3.2.8.tar.xz (linux amd64) gitlab.gnome.org",
                true,
            ),
            ev(
                "gimp-3.2.8-aarch64.tar.xz",
                "Download gimp-3.2.8-aarch64.tar.xz for Linux arm64",
                true,
            ),
        ];
        let got = pick_arch_download_link(&evs, "amd64").expect("amd64 pick");
        assert_eq!(got.detail_string("word"), "gimp-3.2.8.tar.xz");
        let got = pick_arch_download_link(&evs, "arm64").expect("arm64 pick");
        assert_eq!(got.detail_string("word"), "gimp-3.2.8-aarch64.tar.xz");
        // Only Windows/macOS links: nothing is picked for a Linux machine.
        let win_only = vec![
            ev("Download", "Download GIMP for Windows (x64)", false),
            ev("Download", "Download GIMP for macOS (dmg)", false),
        ];
        assert!(
            pick_arch_download_link(&win_only, "amd64").is_none(),
            "picked a link on a Windows/macOS-only page"
        );
        // The arch keywords are the ones download pages use.
        let k = arch_keywords("amd64").join(",");
        assert!(
            k.contains("x86_64") && k.contains("amd64"),
            "amd64 keywords = {k}"
        );
        let k = arch_keywords("arm64").join(",");
        assert!(
            k.contains("aarch64") && k.contains("arm64"),
            "arm64 keywords = {k}"
        );
        // A generic download link (the button to the downloads page) is
        // picked when nothing architecture-specific is there.
        let generic = vec![ev("Download", "Download GIMP", false)];
        assert!(pick_arch_download_link(&generic, "amd64").is_none());
        let g = pick_generic_download_link(&generic).expect("generic pick");
        assert_eq!(g.detail_string("word"), "Download");
    }
}

/// Go: `download_program_test.go` — the apt-gated end-to-end cases (skipped on
/// a machine without apt-get or without the package in the apt index).
#[cfg(test)]
mod download_e2e_tests {
    use super::*;
    use crate::apps::terminalfs::test_harness::{
        FakeFsActuator, FakeFsDesktop, TempDir as HarnessTemp, TextDrawer,
    };
    use crate::test_support::{ENV_LOCK, FakeReporter, new_synth_screen, new_test_space};
    use std::path::Path;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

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

    struct HomeGuard(Option<std::ffi::OsString>);

    impl HomeGuard {
        fn set(dir: &str) -> HomeGuard {
            let old = std::env::var_os("HOME");
            // SAFETY: the test holds ENV_LOCK while HOME is replaced.
            unsafe { std::env::set_var("HOME", dir) };
            HomeGuard(old)
        }
    }

    impl Drop for HomeGuard {
        fn drop(&mut self) {
            // SAFETY: see HomeGuard::set.
            unsafe {
                match &self.0 {
                    Some(v) => std::env::set_var("HOME", v),
                    None => std::env::remove_var("HOME"),
                }
            }
        }
    }

    /// Whether `apt-cache show <pkg>` knows the package (the Go tests' gate).
    fn apt_knows(pkg: &str) -> bool {
        let Ok(out) = std::process::Command::new("apt-cache")
            .args(["show", pkg])
            .output()
        else {
            return false;
        };
        out.status.success()
            && String::from_utf8_lossy(&out.stdout).contains(&format!("Package: {pkg}"))
    }

    fn apt_get_installed() -> bool {
        tool_available("apt-get")
    }

    /// Go: `TestDownloadProgramViaPackageManager`.
    #[test]
    fn download_program_via_package_manager() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if !apt_get_installed() {
            eprintln!("skip: apt-get not installed");
            return;
        }
        if !apt_knows("gimp") {
            eprintln!("skip: apt index does not know gimp");
            return;
        }
        let home = HarnessTemp::short();
        let _home_guard = HomeGuard::set(&home.s());
        let dl = home.join("Downloads");
        std::fs::create_dir_all(&dl).expect("mkdir Downloads");
        let s = new_test_space();
        let d = desktop(&home.s());
        let dl_w = dl.clone();
        with_d(&d, |d| {
            d.on_run_sync = Some(Box::new(move |cmd: &str, _ctx: &Ctx| {
                // the package manager puts the .deb in Downloads
                if cmd.contains("apt-get download 'gimp'") {
                    std::fs::write(join_path(&dl_w, "gimp_3.2.2-1_amd64.deb"), b"!<arch>\ndeb")?;
                }
                Ok(())
            }));
        });
        let rep = FakeReporter::new();
        let img = new_synth_screen(1920, 1080).img;
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "dl-1".into(),
            request: "download gimp installer".into(),
            reporter: Some(rep.clone()),
            actuator: Some(Arc::new(FakeFsActuator { d: d.clone() })),
            no_sentinel: true,
            behind_the_scenes: true,
            capture: Some(Arc::new(move |_ctx: &Ctx| Ok(Arc::new(img.clone())))),
            max_time: Duration::from_secs(10),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(5),
            ..Default::default()
        });
        r.run(&Ctx::background()).expect("run");
        assert_eq!(
            r.episode().outcome,
            STATUS_COMPLETED,
            "outcome = {:?} ({})",
            r.episode().outcome,
            rep.detail()
        );
        let ran = with_d(&d, |d| d.commands.clone());
        assert!(
            ran.first()
                .map(|c| c.contains("apt-get download 'gimp'"))
                .unwrap_or(false),
            "the package was not downloaded with apt-get download: {ran:?}"
        );
        // With the lists present the download is tried directly: no
        // apt-get update.
        for c in &ran {
            assert!(
                !c.contains("update"),
                "the package index was updated although the lists were there: {ran:?}"
            );
        }
        assert!(
            !ran[0].contains(" install"),
            "the package was installed, not only downloaded: {:?}",
            ran[0]
        );
        let want_file = home.join("Downloads/gimp_3.2.2-1_amd64.deb");
        let fact = s
            .memory()
            .get_fact("last.downloaded")
            .map(|f| f.value.as_str().map(str::to_string).unwrap_or_default())
            .unwrap_or_default();
        assert_eq!(fact, want_file, "last.downloaded");
        let detail = rep.detail();
        assert!(
            detail.contains("downloaded") && detail.contains("gimp") && detail.contains(&want_file),
            "detail = {detail:?}, want the downloaded file named"
        );
    }

    /// Go: `TestDownloadProgramPackageEmptyIndexBoundedUpdate`.
    #[test]
    fn download_program_package_empty_index_bounded_update() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if !apt_get_installed() {
            eprintln!("skip: apt-get not installed");
            return;
        }
        let home = HarnessTemp::short();
        let _home_guard = HomeGuard::set(&home.s());
        let dl = home.join("Downloads");
        std::fs::create_dir_all(&dl).expect("mkdir Downloads");
        let s = new_test_space();
        let mut probe_r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "probe".into(),
            reporter: Some(FakeReporter::new()),
            actuator: Some(crate::test_support::FakeActuator::new()),
            no_sentinel: true,
            ..Default::default()
        });
        let pkg = probe_r.package_name_for("app.vscode");
        assert!(!pkg.is_empty(), "no package name for app.vscode");
        if apt_knows(&pkg) {
            eprintln!("skip: {pkg} is in the host's package index; cannot simulate an empty index");
            return;
        }
        // The package lists are empty (a fresh container).
        fn absent(_tool: &str) -> bool {
            false
        }
        set_package_index_present_fn(Some(absent));
        let d = desktop(&home.s());
        let dl_w = dl.clone();
        let pkg_w = pkg.clone();
        with_d(&d, |d| {
            d.on_run_sync = Some(Box::new(move |cmd: &str, _ctx: &Ctx| {
                if cmd.contains("apt-get update") {
                    return Ok(());
                }
                if cmd.contains("apt-get download") {
                    return std::fs::write(
                        join_path(&dl_w, &format!("{pkg_w}_1.0_amd64.deb")),
                        b"!<arch>\ndeb",
                    )
                    .map_err(|e| anyhow::anyhow!("{e}"));
                }
                Ok(())
            }));
        });
        let rep = FakeReporter::new();
        let img = new_synth_screen(1920, 1080).img;
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "dl-empty".into(),
            request: "download vscode".into(),
            reporter: Some(rep.clone()),
            actuator: Some(Arc::new(FakeFsActuator { d: d.clone() })),
            no_sentinel: true,
            behind_the_scenes: true,
            capture: Some(Arc::new(move |_ctx: &Ctx| Ok(Arc::new(img.clone())))),
            max_time: Duration::from_secs(10),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(5),
            ..Default::default()
        });
        let mut notes: Vec<String> = Vec::new();
        let (did, err) =
            r.download_program_package(&Ctx::background(), "app.vscode", "VS Code", &mut notes);
        assert!(
            err.is_ok() && did,
            "download_program_package = {did}, {:?} (notes {notes:?})",
            err.err().map(|e| e.to_string())
        );
        set_package_index_present_fn(None);
        let commands = with_d(&d, |d| d.commands.clone());
        // The order: the index was refreshed (bounded), then the package
        // fetched.
        let idx_update = commands.iter().position(|c| c.contains("apt-get update"));
        let pkg_dl = commands.iter().position(|c| c.contains("apt-get download"));
        match (idx_update, pkg_dl) {
            (Some(u), Some(p)) if u < p => {}
            _ => {
                panic!("commands = {commands:?}, want a bounded index refresh before the download")
            }
        }
        let fact = s
            .memory()
            .get_fact("last.downloaded")
            .map(|f| f.value.as_str().map(str::to_string).unwrap_or_default())
            .unwrap_or_default();
        assert!(
            fact.ends_with(&format!("{pkg}_1.0_amd64.deb")),
            "last.downloaded = {fact:?}, want {pkg}_1.0_amd64.deb"
        );
        assert_eq!(
            r.episode().outcome,
            STATUS_COMPLETED,
            "outcome = {:?} ({})",
            r.episode().outcome,
            rep.detail()
        );
    }

    /// Go: `TestUpdatePackageIndexBoundedTimesOut`.
    #[test]
    fn update_package_index_bounded_times_out() {
        let s = new_test_space();
        let home = HarnessTemp::short();
        let d = desktop(&home.s());
        with_d(&d, |d| {
            d.on_run_sync = Some(Box::new(move |_cmd: &str, ctx: &Ctx| {
                // a slow mirror: never finishes in time
                while ctx.is_live() {
                    std::thread::sleep(Duration::from_millis(10));
                }
                anyhow::bail!("context canceled")
            }));
        });
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "upd".into(),
            request: "update".into(),
            reporter: Some(FakeReporter::new()),
            actuator: Some(Arc::new(FakeFsActuator { d: d.clone() })),
            no_sentinel: true,
            ..Default::default()
        });
        let start = Instant::now();
        assert!(
            !r.update_package_index_bounded(&Ctx::background(), Duration::from_millis(200)),
            "a blocked index update reported success"
        );
        let took = start.elapsed();
        assert!(
            took <= Duration::from_secs(3),
            "the bounded index update took {took:?} (budget 200ms)"
        );
        // It ran on the host (not typed into a terminal).
        let (typed, commands) = with_d(&d, |d| (d.typed.clone(), d.commands.clone()));
        assert!(
            typed.is_empty() && !commands.is_empty(),
            "update commands = {commands:?} typed = {typed:?}"
        );
    }

    /// Go: `TestDownloadProgramPackageAcceptsAlreadyDownloadedFile`: apt-get
    /// download keeps the archive's own timestamp, so the package file in
    /// Downloads looks unchanged — it is still the thing asked for and the
    /// task completes.
    #[test]
    fn download_program_package_accepts_already_downloaded_file() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if !apt_get_installed() {
            eprintln!("skip: apt-get not installed");
            return;
        }
        if !apt_knows("gimp") {
            eprintln!("skip: apt index does not know gimp");
            return;
        }
        let home = HarnessTemp::short();
        let _home_guard = HomeGuard::set(&home.s());
        let dl = home.join("Downloads");
        std::fs::create_dir_all(&dl).expect("mkdir Downloads");
        let existing = home.join("Downloads/gimp_3.2.2-1_amd64.deb");
        std::fs::write(&existing, b"!<arch>\ndeb").expect("write");
        let s = new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| {
            // the download "rewrites" nothing
            d.on_run_sync = Some(Box::new(|_cmd: &str, _ctx: &Ctx| Ok(())));
        });
        let rep = FakeReporter::new();
        let img = new_synth_screen(1920, 1080).img;
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "dl-again".into(),
            request: "download gimp installer".into(),
            reporter: Some(rep.clone()),
            actuator: Some(Arc::new(FakeFsActuator { d: d.clone() })),
            no_sentinel: true,
            behind_the_scenes: true,
            capture: Some(Arc::new(move |_ctx: &Ctx| Ok(Arc::new(img.clone())))),
            max_time: Duration::from_secs(10),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(5),
            ..Default::default()
        });
        r.run(&Ctx::background()).expect("run");
        assert_eq!(
            r.episode().outcome,
            STATUS_COMPLETED,
            "outcome = {:?} ({})",
            r.episode().outcome,
            rep.detail()
        );
        let fact = s
            .memory()
            .get_fact("last.downloaded")
            .map(|f| f.value.as_str().map(str::to_string).unwrap_or_default())
            .unwrap_or_default();
        assert_eq!(fact, existing, "last.downloaded");
        let _ = Path::new(&dl);
    }
}

/// Go: `download_program_test.go` — downloading with a terminal that runs
/// python3 (not a shell) and no fresh terminal to be had: the command runs on
/// the host instead, and nothing is typed into the python REPL.
#[cfg(test)]
mod download_repl_tests {
    use super::*;
    use crate::apps::terminalfs::test_harness::{
        FakeFsActuator, FakeFsDesktop, TempDir as HarnessTemp, TextDrawer,
    };
    use crate::test_support::{ENV_LOCK, FakeReporter, new_test_space};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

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

    /// Puts the fake terminal into a python3 REPL (Go: `pythonReplTerminal`).
    fn python_repl_terminal(d: &mut FakeFsDesktop) {
        let cwd = d.term.as_ref().map(|t| t.cwd.clone()).unwrap_or_default();
        if let Some(t) = d.term.as_mut() {
            t.lines = vec![
                format!("user@host:{cwd}$ python3"),
                "Python 3.14.3 (main, Aug 20 2026, 10:41:58) [GCC 15.2.0] on linux".to_string(),
                "Type \"help\", \"copyright\", \"credits\" or \"license\" for more information."
                    .to_string(),
                ">>> ".to_string(),
            ];
            t.repl = true;
        }
    }

    struct HomeGuard(Option<std::ffi::OsString>);

    impl HomeGuard {
        fn set(dir: &str) -> HomeGuard {
            let old = std::env::var_os("HOME");
            // SAFETY: the test holds ENV_LOCK while HOME is replaced.
            unsafe { std::env::set_var("HOME", dir) };
            HomeGuard(old)
        }
    }

    impl Drop for HomeGuard {
        fn drop(&mut self) {
            // SAFETY: see HomeGuard::set.
            unsafe {
                match &self.0 {
                    Some(v) => std::env::set_var("HOME", v),
                    None => std::env::remove_var("HOME"),
                }
            }
        }
    }

    /// Go: `TestDownloadProgramFallsBackToHostWithReplTerminal`.
    #[test]
    fn download_program_falls_back_to_host_with_repl_terminal() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if !tool_available("apt-get") {
            eprintln!("skip: apt-get not installed");
            return;
        }
        let has_gimp = std::process::Command::new("apt-cache")
            .args(["show", "gimp"])
            .output()
            .map(|o| {
                o.status.success() && String::from_utf8_lossy(&o.stdout).contains("Package: gimp")
            })
            .unwrap_or(false);
        if !has_gimp {
            eprintln!("skip: apt index does not know gimp");
            return;
        }
        let home = HarnessTemp::short();
        let _home_guard = HomeGuard::set(&home.s());
        let dl = home.join("Downloads");
        std::fs::create_dir_all(&dl).expect("mkdir Downloads");
        let s = new_test_space();
        let d = desktop(&home.s());
        let dl_w = dl.clone();
        with_d(&d, |d| {
            d.open_terminal(&home.s());
            python_repl_terminal(d);
            d.fail_terminal_run = true; // no fresh shell terminal can be opened
            d.on_run_sync = Some(Box::new(move |cmd: &str, _ctx: &Ctx| {
                if cmd.contains("apt-get download 'gimp'") {
                    std::fs::write(join_path(&dl_w, "gimp_3.2.2-1_amd64.deb"), b"!<arch>\ndeb")?;
                }
                Ok(())
            }));
        });
        let old_term = with_d(&d, |d| d.term.clone());
        let rep = FakeReporter::new();
        let d_cap = d.clone();
        let d_win = d.clone();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "dl-repl".into(),
            request: "download gimp installer".into(),
            reporter: Some(rep.clone()),
            actuator: Some(Arc::new(FakeFsActuator { d: d.clone() })),
            no_sentinel: true,
            capture: Some(Arc::new(move |_ctx: &Ctx| {
                Ok(Arc::new(
                    d_cap.lock().unwrap_or_else(|e| e.into_inner()).screen(),
                ))
            })),
            windows: Some(Arc::new(move |_ctx: &Ctx| {
                Ok(d_win
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .windows_json())
            })),
            cursor: Some(Arc::new(|| Some(Point::new(960, 540)))),
            max_time: Duration::from_secs(120),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(5),
            retry_delay: Duration::from_millis(1),
            ..Default::default()
        });
        r.run(&Ctx::background()).expect("run");
        assert_eq!(
            r.episode().outcome,
            STATUS_COMPLETED,
            "outcome = {:?} ({})",
            r.episode().outcome,
            rep.detail()
        );
        if let Some(t) = old_term {
            assert!(
                t.typed.is_empty(),
                "the command was typed into the python3 terminal: {:?}",
                t.typed
            );
        }
        let commands = with_d(&d, |d| d.commands.clone());
        assert!(
            commands
                .iter()
                .any(|c| c.contains("apt-get download 'gimp'")),
            "the download was not run on the host: {commands:?}"
        );
        let fact = s
            .memory()
            .get_fact("last.downloaded")
            .map(|f| f.value.as_str().map(str::to_string).unwrap_or_default())
            .unwrap_or_default();
        assert!(
            fact.ends_with("gimp_3.2.2-1_amd64.deb"),
            "last.downloaded = {fact:?}"
        );
    }
}
