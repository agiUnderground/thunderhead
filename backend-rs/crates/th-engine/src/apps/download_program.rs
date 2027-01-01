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
//! scoring helpers below them and `Runner::run_sub_request`. The download
//! flow itself (`Runner::downloadProgramStep`, `waitForNewDownload`, ...) is
//! still to be ported.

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

#[cfg(test)]
mod tests {
    use super::*;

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
