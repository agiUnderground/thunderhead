//! Port of `backend/internal/execution-engine/concept-space/v1/official_website.go`.
//!
//! ---- The official website of a program --------------------------------------
//!
//! "search what is vlc, go to its official website and download it" is a
//! chain: a web search, then the site of the program the search was about,
//! then its download. Each step names the program only through the step
//! before ("its official website", "download it"), so the subject of a web
//! search is the thing it was about ("vlc"), and a site request that names a
//! program is the program's official website — the site Wikipedia names for
//! it — never the program itself ("open the official website of vlc" must not
//! install VLC).

use crate::*;
use regex::Regex;
use serde_json::json;
use std::sync::LazyLock;
use std::time::Duration;

fn re_site_go_verb() -> &'static Regex {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:please\s+)?(?:go\s+to|open|visit|show(?:\s+me)?|navigate\s+to|take\s+me\s+to|bring\s+up|check\s+out|look\s+at)\s+")
            .expect("valid regex")
    });
    &RE
}

fn re_site_word() -> &'static Regex {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(?:official\s+)?(?:web\s*site|website|home\s*page|homepage|site|web\s*page|page)\b")
            .expect("valid regex")
    });
    &RE
}

fn re_possessive_it() -> &'static Regex {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(?:its|their)\s+((?:official\s+)?(?:website|web\s*site|site|home\s*page|homepage|page|download\s+page)\b)")
            .expect("valid regex")
    });
    &RE
}

/// Resolve "go to VLC's official website", "open the official website of
/// vlc", "visit the gimp website": the site of a program the space knows. The
/// program is a parameter (`officialOf`) of the site request; `None` when the
/// request is not about a known program's site.
pub fn official_website_request(g: &Graph, text: &str) -> Option<Resolution> {
    let text = text.trim();
    let m = re_site_go_verb().find(text)?;
    let rest = text[m.end()..].trim();
    let loc = re_site_word().find(rest)?;
    let before = rest[..loc.start()].trim();
    let after = rest[loc.end()..].trim();
    // What names the program: the possessive before the site word ("vlc's",
    // "the vlc"), or "of vlc" / "for vlc" after it.
    let mut named: Vec<String> = Vec::new();
    let mut b = before.to_string();
    b = b.strip_suffix("official").unwrap_or(&b).to_string();
    b = b
        .trim_matches(|c: char| " ,;:-'".contains(c))
        .trim()
        .to_string();
    if !b.is_empty() {
        named.push(b.strip_suffix("'s").unwrap_or(&b).to_string());
        named.push(b.strip_suffix("’s").unwrap_or(&b).to_string());
    }
    let mut a = after.to_string();
    a = a.strip_prefix("official").unwrap_or(&a).to_string();
    a = a.strip_prefix("of ").unwrap_or(&a).to_string();
    a = a.strip_prefix("for ").unwrap_or(&a).to_string();
    a = a.trim().to_string();
    if !a.is_empty() {
        named.push(a);
    }
    let vocab = vocabulary(g);
    for n in named {
        let n = n
            .trim()
            .trim_matches(|c: char| " ,;:".contains(c))
            .trim()
            .to_string();
        // Go: `strings.ContainsAny(n, "./")` — any one of the two characters.
        if n.is_empty() || n.contains('.') || n.contains('/') {
            continue; // an address ("videolan.org website") is the usual site request
        }
        let tokens = tokenize(&n);
        if tokens.is_empty() {
            continue;
        }
        let mut official_of = String::new();
        let mut name = String::new();
        let progs = programs_in_text(g, &tokens, &vocab);
        if progs.len() == 1
            && progs[0].at == 0
            && progs[0].end == tokens.len()
            && !not_a_program_word(&tokens, &progs[0])
        {
            // The whole name is a program the space knows ("vlc's", "the gimp").
            let Some(c) = g.get(&progs[0].id) else {
                continue;
            };
            official_of = progs[0].id.clone();
            name = c.name.clone();
            if name.is_empty() {
                name = n.clone();
            }
        } else if rest.to_lowercase().contains("official")
            && !tokens.is_empty()
            && tokens.len() <= 6
        {
            // "the official website of the linux kernel": a topic that is not
            // a program — the name is looked up on Wikipedia as written.
            official_of = "web.site".to_string();
            name = n.trim().to_string();
        } else {
            continue; // the whole name must be the program's
        }
        let mut params = std::collections::HashMap::new();
        params.insert("officialOf".to_string(), json!(official_of));
        params.insert("name".to_string(), json!(name));
        let res = Resolution {
            concept_id: "web.site".to_string(),
            concept_name: format!("the official website of {name}"),
            action_id: "act.open".to_string(),
            action_name: "open".to_string(),
            act_on: "web.site".to_string(),
            confidence: 0.9,
            tokens: tokenize(text),
            params,
            reason: format!("the official website of {name} (the site Wikipedia names for it)"),
            ..Default::default()
        };
        return with_semantics(g, text, Some(res));
    }
    None
}

/// What a web search is about: the question words are dropped ("what is vlc"
/// → "vlc") and the words that name a program the space knows are that
/// program's name ("vlc" → "VLC"). `""` when nothing is left.
pub fn search_topic(g: Option<&Graph>, query: &str) -> String {
    let mut q = query.trim().to_lowercase();
    for pre in [
        "what is ",
        "what are ",
        "what's ",
        "who is ",
        "who was ",
        "tell me about ",
        "where can i find ",
        "where can i download ",
        "how to download ",
        "how do i download ",
        "how to install ",
        "how do i install ",
        "download ",
        "install ",
    ] {
        if let Some(rest) = q.strip_prefix(pre) {
            q = rest.trim().to_string();
        }
    }
    q = q.trim_matches(|c: char| " ?!.,".contains(c)).to_string();
    q = q.strip_prefix("the ").unwrap_or(&q).trim().to_string();
    if q.is_empty() {
        return String::new();
    }
    if let Some(g) = g {
        let vocab = vocabulary(g);
        let tokens = tokenize(&q);
        if !tokens.is_empty() {
            let progs = programs_in_text(g, &tokens, &vocab);
            if !progs.is_empty()
                && progs[0].at == 0
                && let Some(c) = g.get(&progs[0].id)
                && !c.name.is_empty()
            {
                return c.name.clone();
            }
        }
    }
    q
}

/// What a resolution is about — the subject a bare pronoun or a possessive
/// ("its") in the next clause stands for. A web search is about its topic
/// ("what is vlc" → "VLC"), anything else about its concept.
pub fn resolution_subject(g: Option<&Graph>, res: Option<&Resolution>) -> String {
    let Some(res) = res else { return String::new() };
    if res.params.contains_key("officialOf") {
        // The site of a program: "download it" after "go to VLC's official
        // website" is the program's download.
        if let Some(name) = res.params.get("name").and_then(|v| v.as_str())
            && !name.is_empty()
        {
            return name.to_string();
        }
    }
    if res
        .params
        .get("web")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        let q = res
            .params
            .get("query")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let t = search_topic(g, q);
        if !t.is_empty() {
            return t;
        }
    }
    res.concept_name.clone()
}

/// Put the subject in place of a possessive pronoun before a site word ("go
/// to its official website" → "go to VLC's official website"): `None` when
/// the request has no such pronoun.
pub fn possessive_request(request: &str, subject: &str) -> Option<String> {
    if subject.is_empty() {
        return None;
    }
    let caps = re_possessive_it().captures(request)?;
    let whole = caps.get(0)?;
    let word = caps.get(1)?;
    Some(
        format!(
            "{}{subject}'s {}",
            &request[..whole.start()],
            &request[word.start()..]
        )
        .trim()
        .to_string(),
    )
}

/// Reports whether a request asks for an official website without naming
/// whose ("open the official website"): after a web search the search's
/// subject is whose website is meant.
pub fn bare_official_site(request: &str) -> bool {
    let text = request.trim();
    let Some(m) = re_site_go_verb().find(text) else {
        return false;
    };
    let mut rest = text[m.end()..].trim().to_lowercase();
    rest = rest
        .strip_prefix("the ")
        .unwrap_or(&rest)
        .trim()
        .to_string();
    rest = rest.strip_suffix('.').unwrap_or(&rest).to_string();
    matches!(
        rest.as_str(),
        "official website"
            | "official web site"
            | "official site"
            | "official homepage"
            | "official home page"
    )
}

/// Put the subject into a bare official-website request: "open the official
/// website" → "open linux kernel's official website".
pub fn with_official_site_of(request: &str, subject: &str) -> String {
    if subject.is_empty() || !bare_official_site(request) {
        return request.to_string();
    }
    let text = request.trim();
    let Some(m) = re_site_go_verb().find(text) else {
        return request.to_string();
    };
    let rest = text[m.end()..].trim();
    let lower = rest.to_lowercase();
    let Some(i) = lower.find("the ") else {
        return request.to_string();
    };
    format!(
        "{}{}{}'s {}",
        &text[..m.end()],
        &rest[..i],
        subject,
        &rest[i + "the ".len()..]
    )
    .trim()
    .to_string()
}

// ---- Opening the official website -------------------------------------------

impl Runner {
    /// Open the official website of a program: the domain Wikipedia names
    /// for it is the official one; the search results a browser shows now are
    /// clicked when one of them is that site, else the site is opened by its
    /// address. Returns whether the request was such a step.
    pub fn official_website_step(
        &mut self,
        ctx: &Ctx,
        res: &Resolution,
    ) -> (bool, anyhow::Result<()>) {
        let prog = res
            .params
            .get("officialOf")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if prog.is_empty() {
            return (false, Ok(()));
        }
        let mut name = res
            .params
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if name.is_empty() {
            name = res.concept_name.clone();
        }
        let official = match wikipedia_official_url(ctx, &name) {
            Ok(u) => u,
            Err(err) => {
                let msg = format!(
                    "the official website of {name} could not be looked up (Wikipedia: {err})"
                );
                return (true, Err(self.fail(ctx, &msg)));
            }
        };
        if official.is_empty() {
            let msg = format!(
                "Wikipedia names no official website for {name}: not opening an unverified site"
            );
            return (true, Err(self.fail(ctx, &msg)));
        }
        let official_domain = registrable_domain(&domain_of_url(&official));
        self.event(
            "plan",
            &prog,
            "wikipedia",
            &format!(
                "the official website of {name} on Wikipedia is {official} ({official_domain})"
            ),
        );
        if official_domain.is_empty() {
            let msg =
                format!("the official website {official:?} of {name} is not a usable address");
            return (true, Err(self.fail(ctx, &msg)));
        }
        let (_shown, site) = self.browser_shows_site(ctx);
        if !site.is_empty() && domain_is_official(&site, &official_domain) {
            // Already there: the search results step may have landed on it.
            self.event(
                "judge",
                &prog,
                "wikipedia",
                &format!("the browser already shows {site}, the official website of {name}"),
            );
            let msg = format!(
                "{name}'s official website {official_domain} is shown in the browser (the site Wikipedia names for it)"
            );
            return (true, self.finish(STATUS_COMPLETED, &msg));
        }
        // The search results on screen are candidates: the one on the official
        // domain is clicked — the way a person goes from the results to the site.
        if let Some(obs) = self.observe(ctx, true)
            && let Some(link) = official_result_link(&obs, &official_domain)
        {
            let (cx, cy) = link.rect.center();
            self.subtask(
                3,
                &format!("Opening the official website of {name} ({official_domain}) from the search results"),
                true,
                None,
            );
            self.event(
                "act",
                "web.page.link",
                "",
                &format!(
                    "click the search result {:?} at ({cx},{cy}): the official website of {name}",
                    link.detail_string("word")
                ),
            );
            let clicked = match self.deps.actuator.clone() {
                Some(act) => act.click(ctx, cx, cy).is_ok(),
                None => false,
            };
            if clicked {
                if self.wait_site_shown(ctx, &official_domain, Duration::from_secs(25)) {
                    let msg = format!(
                        "opened {name}'s official website {official_domain} (the search result on the domain Wikipedia names for it)"
                    );
                    return (true, self.finish(STATUS_COMPLETED, &msg));
                }
                self.event(
                    "explore",
                    "web.page.link",
                    "",
                    "the search result did not open the official site: the site is opened by its address",
                );
            }
        }
        let mut target = official.clone();
        if !target.contains("://") {
            target = format!("https://{target}");
        }
        self.subtask(
            3,
            &format!("Opening the official website of {name} ({official_domain})"),
            true,
            None,
        );
        if let Err(err) = self.run_sub_request(
            ctx,
            &format!("go to {target}"),
            &format!("opening the official website of {name}"),
        ) {
            let msg = format!("{name}'s official website {official_domain} did not open: {err}");
            return (true, Err(self.fail(ctx, &msg)));
        }
        let msg = format!(
            "opened {name}'s official website {official_domain} (the site Wikipedia names for it)"
        );
        (true, self.finish(STATUS_COMPLETED, &msg))
    }

    /// Read the site the browser's address bar shows now (`""` when no
    /// browser is on screen or the bar shows no site).
    pub fn browser_shows_site(
        &mut self,
        ctx: &Ctx,
    ) -> (Option<std::sync::Arc<Observation>>, String) {
        let Some(obs) = self.observe(ctx, true) else {
            return (None, String::new());
        };
        if let Err(e) = self.s.ensure_evidence(ctx, &obs, "web.site", 0) {
            if ctx.is_done() {
                return (Some(obs), String::new());
            }
            let _ = e;
        }
        for e in obs.evidence("web.site") {
            let v = e.detail_string("site");
            if !v.is_empty() {
                return (Some(obs), v);
            }
        }
        (Some(obs), String::new())
    }

    /// Read the address the browser's address bar shows now (`""` when no
    /// browser is on screen or the bar shows no address).
    pub fn browser_address(&mut self, ctx: &Ctx) -> String {
        let Some(obs) = self.observe(ctx, true) else {
            return String::new();
        };
        if let Err(e) = self.s.ensure_evidence(ctx, &obs, "web.site", 0) {
            if ctx.is_done() {
                return String::new();
            }
            let _ = e;
        }
        for e in obs.evidence("web.site") {
            let v = e.detail_string("url");
            if !v.is_empty() {
                return v;
            }
            let v = e.detail_string("site");
            if !v.is_empty() {
                return v;
            }
        }
        for e in obs.evidence("browser.url-bar") {
            let v = e.detail_string("url");
            if !v.is_empty() {
                return v;
            }
            let v = e.detail_string("text");
            if !v.is_empty() {
                return v;
            }
        }
        String::new()
    }

    /// Wait until the browser's address bar shows the domain.
    pub fn wait_site_shown(&mut self, ctx: &Ctx, want: &str, timeout: Duration) -> bool {
        let deadline = scaled_deadline(timeout);
        while chrono::Utc::now() < deadline && !ctx.is_done() {
            let (_, site) = self.browser_shows_site(ctx);
            if !site.is_empty() && site_shown_matches(&site, want) {
                return true;
            }
            sleep_ctx(ctx, Duration::from_millis(700));
        }
        false
    }
}

/// Reports whether an address carries the search words (`duckduckgo.com/?q=what+is+vlc`
/// for "what is vlc"); spaces, plus signs and escapes are read alike, so a
/// lossy read of the small address text still matches.
pub fn address_has_query(address: &str, query: &str) -> bool {
    fn norm(s: &str) -> String {
        let mut s = percent_decode(s);
        s = s.to_lowercase();
        for c in [" ", "+", "%20"] {
            s = s.replace(c, "");
        }
        s
    }
    let q = norm(query.trim());
    if q.is_empty() {
        return false;
    }
    let a = address.to_lowercase();
    for sep in ["q=", "query=", "search="] {
        if let Some(i) = a.find(sep) {
            let mut rest = &a[i + sep.len()..];
            if let Some(j) = rest.find(|c| c == '&' || c == '#') {
                rest = &rest[..j];
            }
            return norm(rest) == q;
        }
    }
    false
}

/// Percent-decode a query fragment (`url.QueryUnescape`), keeping the input
/// on invalid escapes.
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(b) => {
                        out.push(b);
                        i += 3;
                        continue;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            b'+' => out.push(b' '),
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Pick among the page links on screen one whose text names the official
/// domain (a search result's displayed address "videolan.org"), the first one
/// on screen.
pub fn official_result_link(
    obs: &Observation,
    official_domain: &str,
) -> Option<std::sync::Arc<Evidence>> {
    let mut best: Option<std::sync::Arc<Evidence>> = None;
    for e in obs.evidence("web.page.link") {
        let hay = format!(
            "{} {} {} {}",
            e.detail_string("line"),
            e.detail_string("text"),
            e.detail_string("word"),
            e.detail_string("url")
        )
        .to_lowercase();
        for m in domain_token_re().find_iter(&hay) {
            let d = registrable_domain(&m.as_str().to_lowercase());
            if !d.is_empty() && domain_is_official(&d, official_domain) {
                let better = match &best {
                    None => true,
                    Some(b) => e.rect.y0 < b.rect.y0,
                };
                if better {
                    best = Some(e.clone());
                }
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn site_request_patterns_read_the_program() {
        // The verb and site-word patterns.
        assert!(re_site_go_verb().is_match("go to VLC's official website"));
        assert!(re_site_go_verb().is_match("Open the official website of vlc"));
        assert!(!re_site_go_verb().is_match("search what is vlc"));
        assert!(re_site_word().is_match("official website of vlc"));
        assert!(re_site_word().is_match("homepage"));

        // Possessive handling.
        let eff = possessive_request("go to its official website", "VLC").expect("possessive");
        assert_eq!(eff, "go to VLC's official website");
        assert!(possessive_request("go to the VLC website", "VLC").is_none());
        assert!(possessive_request("go to its website", "").is_none());
    }

    #[test]
    fn bare_official_site_and_with_subject() {
        assert!(bare_official_site("open the official website"));
        assert!(bare_official_site("visit the official homepage."));
        assert!(!bare_official_site("open the official website of vlc"));
        assert!(!bare_official_site("go to VLC's website"));
        assert_eq!(
            with_official_site_of("open the official website", "linux kernel"),
            "open linux kernel's official website"
        );
        assert_eq!(
            with_official_site_of("open the official website of vlc", "vlc"),
            "open the official website of vlc"
        );
    }

    #[test]
    fn search_topic_drops_question_words() {
        assert_eq!(search_topic(None, "what is vlc"), "vlc");
        assert_eq!(search_topic(None, "how to download gimp"), "gimp");
        assert_eq!(
            search_topic(None, "tell me about the linux kernel"),
            "linux kernel"
        );
        assert_eq!(search_topic(None, "what is the gimp?"), "gimp");
        assert_eq!(search_topic(None, "   "), "");
    }

    #[test]
    fn address_has_query_matches_words_not_escapes() {
        assert!(address_has_query(
            "https://duckduckgo.com/?q=what+is+vlc&ia=web",
            "what is vlc"
        ));
        assert!(address_has_query(
            "https://duckduckgo.com/?q=what%20is%20vlc",
            "what is vlc"
        ));
        assert!(!address_has_query(
            "https://duckduckgo.com/?q=what+is+gimp",
            "what is vlc"
        ));
        assert!(!address_has_query("https://example.org/", "what is vlc"));
        assert!(!address_has_query("https://duckduckgo.com/?q=anything", ""));
    }

    #[test]
    fn domains_match_what_is_official() {
        assert_eq!(
            domain_of_url("https://www.gimp.org/downloads"),
            "www.gimp.org"
        );
        assert_eq!(domain_of_url("gimp.org"), "gimp.org");
        assert_eq!(domain_of_url(""), "");
        assert_eq!(registrable_domain("www.gimp.org"), "gimp.org");
        assert_eq!(registrable_domain("a.b.co.uk"), "b.co.uk");
        assert_eq!(registrable_domain("videolan.org"), "videolan.org");
        assert_eq!(registrable_domain(""), "");
        assert!(domain_is_official("www.gimp.org", "https://www.gimp.org/"));
        assert!(domain_is_official("download.gimp.org", "gimp.org"));
        assert!(!domain_is_official("gimp-download.com", "gimp.org"));
        assert!(!domain_is_official("gimp.org.evil.com", "gimp.org"));
        assert!(!domain_is_official("", "gimp.org"));
    }
}

/// Go: `install_flows_test.go` — a program's official website, the web
/// search query, its topic carried into the next clause, the address bar's
/// search query and a browser window ruling out the lock screen.
#[cfg(test)]
mod install_flows_tests {
    use super::*;
    use crate::test_support::{fill, new_synth_screen, new_test_space, probe};
    use serde_json::json;
    use std::sync::Arc;

    /// "go to VLC's official website" is the program's website, never the
    /// program itself ("open the official website of vlc" used to resolve to
    /// opening VLC) (Go: `TestOfficialWebsiteOfProgramResolvesToSite`).
    #[test]
    fn official_website_of_program_resolves_to_site() {
        let s = new_test_space();
        for text in [
            "go to VLC's official website",
            "open the official website of vlc",
            "visit the vlc website",
            "show me the official website of gimp",
            "go to VLC official site",
        ] {
            let res = resolve_local(s.graph(), text).unwrap_or_else(|| panic!("{text:?} -> nil"));
            assert_eq!(
                res.concept_id, "web.site",
                "{text:?} -> {:?}, want web.site / act.open",
                res.concept_id
            );
            assert_eq!(
                res.action_id, "act.open",
                "{text:?} -> action {:?}",
                res.action_id
            );
            let prog = res
                .params
                .get("officialOf")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let want = if text.to_lowercase().contains("gimp") {
                "app.gimp"
            } else {
                "app.vlc"
            };
            assert_eq!(prog, want, "{text:?} -> officialOf {prog:?}, want {want}");
            let name = res
                .params
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            assert!(!name.is_empty(), "{text:?} names no program name");
        }
        // Not a program's site: the usual resolutions.
        let res = resolve_local(s.graph(), "go to videolan.org").expect("videolan.org resolves");
        assert!(
            res.params.get("domain").is_some(),
            "a site address must still resolve to the site: {:?}",
            res.params
        );
        let res = resolve_local(s.graph(), "open vlc").expect("open vlc resolves");
        assert_eq!(res.act_on, "app.vlc");
        assert_eq!(res.action_id, "act.open");
        assert!(
            res.params.get("officialOf").is_none(),
            "opening the program itself must be unchanged: {:?}",
            res.params
        );
        let res = resolve_local(s.graph(), "download vlc").expect("download vlc resolves");
        assert_eq!(res.act_on, "app.vlc");
        assert_eq!(res.action_id, "act.download");
    }

    /// A web search's query is the words after the verb: "search the web for
    /// vlc" searches for "vlc", not for "web for vlc"
    /// (Go: `TestWebSearchQueryDropsTheWebWords`).
    #[test]
    fn web_search_query_drops_the_web_words() {
        let s = new_test_space();
        for (text, want) in [
            ("search the web for vlc", "vlc"),
            ("search online for gimp", "gimp"),
            ("search what is vlc", "what is vlc"),
            ("google what is thunar", "what is thunar"),
            ("search the web for slack", "slack"),
        ] {
            let res = resolve_local(s.graph(), text).unwrap_or_else(|| panic!("{text:?} -> nil"));
            assert_eq!(
                res.params.get("web"),
                Some(&json!(true)),
                "{text:?} -> {:?}, want a web search",
                res.params
            );
            let q = res
                .params
                .get("query")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            assert_eq!(q, want, "{text:?} -> query {q:?}, want {want:?}");
        }
        // A disk search is still a disk search.
        let res = resolve_local(s.graph(), "find config.json in file system")
            .expect("find in file system resolves");
        assert_ne!(
            res.params.get("web"),
            Some(&json!(true)),
            "a file search became a web search: {:?}",
            res.params
        );
    }

    /// The subject of a web search is its topic: "go to its official website"
    /// after "search what is vlc" is VLC's website, and "download it" after
    /// that is VLC's download (Go: `TestSearchTopicCarriesToNextClause`).
    #[test]
    fn search_topic_carries_to_next_clause() {
        let s = new_test_space();
        assert_eq!(search_topic(Some(s.graph()), "what is vlc"), "VLC");
        assert_eq!(search_topic(Some(s.graph()), "how to install gimp"), "GIMP");
        assert_eq!(
            search_topic(None, "what is the united nations"),
            "united nations"
        );
        let eff = possessive_request("go to its official website", "VLC");
        assert_eq!(
            eff.as_deref(),
            Some("go to VLC's official website"),
            "possessiveRequest"
        );
        assert!(
            possessive_request("go to its window", "VLC").is_none(),
            "its window is not a website request"
        );
        // A web search resolution is about its topic; a program's website
        // about the program; anything else about its concept.
        let search = resolve_local(s.graph(), "search what is vlc");
        assert_eq!(
            resolution_subject(Some(s.graph()), search.as_ref()),
            "VLC",
            "subject of the web search"
        );
        let site = resolve_local(s.graph(), "go to VLC's official website");
        assert_eq!(
            resolution_subject(None, site.as_ref()),
            "VLC",
            "subject of the website request"
        );
        let term =
            resolve_local(s.graph(), "open the terminal").expect("open the terminal resolves");
        assert_eq!(
            resolution_subject(Some(s.graph()), Some(&term)),
            term.concept_name,
            "subject of a program request"
        );
        // As a follow-up message: "go to its official website" after the search.
        let eff = complete_followup(
            s.graph(),
            "go to its official website",
            "search what is vlc",
        );
        assert_eq!(
            eff.as_deref(),
            Some("go to VLC's official website"),
            "CompleteFollowup"
        );
        let eff2 = complete_followup(s.graph(), "download it", "go to VLC's official website");
        assert_eq!(
            eff2.as_deref(),
            Some("download VLC"),
            "download it after the website request"
        );
        let res = resolve_local(s.graph(), eff2.as_deref().unwrap_or("")).expect("resolves");
        assert_eq!(res.act_on, "app.vlc");
        assert_eq!(res.action_id, "act.download");
        // The whole chain splits into its three steps.
        let clauses = clauses("search what is vlc, go to its official website and download it");
        assert_eq!(clauses.len(), 3, "clauses = {clauses:?}");
        assert_eq!(clauses[1], "go to its official website");
        assert_eq!(clauses[2], "download it");
    }

    /// The address bar's reading of a search address is lossy (small text):
    /// the query is recognised whatever its spacing
    /// (Go: `TestAddressCarriesSearchQuery`).
    #[test]
    fn address_carries_search_query() {
        for (addr, query, want) in [
            ("https://duckduckgo.com/?q=what+is+vlc", "what is vlc", true),
            (
                "duckduckgo.com/?q=what%20is%20vlc&ia=web",
                "what is vlc",
                true,
            ),
            ("duckduckgo.com/?q=what is vlc", "what is vlc", true),
            ("duckduckgo.com/?q=vlc", "what is vlc", false),
            ("https://www.videolan.org/vlc/", "what is vlc", false),
            (
                "https://duckduckgo.com/?q=vls+media+player&t=hl_kenak",
                "vlc media player",
                false,
            ),
        ] {
            assert_eq!(
                address_has_query(addr, query),
                want,
                "address_has_query({addr:?}, {query:?})"
            );
        }
    }

    /// A maximised browser's New Tab page (a white page with a search field in
    /// its middle) is not a lock screen: an application window the window
    /// manager lists covering a good part of the screen rules the lock screen
    /// out (Go: `TestAppWindowRulesOutLockScreen`).
    #[test]
    fn app_window_rules_out_lock_screen() {
        let s = new_test_space();
        let img = new_synth_screen(1920, 1080).img;
        let firefox = r#"{"windows":[{"id":7,"title":"Mozilla Firefox","class":"firefox","instance":"firefox","type":"normal","x":0,"y":27,"width":1920,"height":1053,"active":true,"state":[]}]}"#;
        let obs = s.new_observation(
            Some(Arc::new(img)),
            firefox,
            Point::default(),
            true,
            Duration::ZERO,
        );
        // A centred text field and no pixel window: what the lock-screen
        // prober reads on a sparse white page.
        obs.add(Evidence {
            concept_id: "desktop.text-field".into(),
            prober_id: "pixel.text-field".into(),
            conf: 0.8,
            rect: Rect::new(534, 478, 1384, 522),
            ..Default::default()
        });
        let scope = Scope {
            space: Some(s.clone()),
            concept_id: "de.lock-screen".into(),
            ..Default::default()
        };
        let evs = probe(&LockScreenProber, &obs, scope.clone());
        assert!(
            evs.is_empty(),
            "a browser window was taken for a lock screen: {evs:?}"
        );
        // A small window does not rule it out: a lock screen with a small
        // window listed over it is still a lock screen.
        let small = r#"{"windows":[{"id":7,"title":"galculator","class":"galculator","instance":"galculator","type":"normal","x":800,"y":400,"width":300,"height":200,"active":true,"state":[]}]}"#;
        let mut locked = new_synth_screen(1920, 1080).img;
        fill(
            &mut locked,
            Rect::new(0, 0, 1920, 1080),
            [0x2c, 0x4a, 0x3a, 255],
        );
        let obs2 = s.new_observation(
            Some(Arc::new(locked)),
            small,
            Point::default(),
            true,
            Duration::ZERO,
        );
        obs2.add(Evidence {
            concept_id: "desktop.text-field".into(),
            prober_id: "pixel.text-field".into(),
            conf: 0.8,
            rect: Rect::new(534, 478, 1384, 522),
            ..Default::default()
        });
        let evs = probe(&LockScreenProber, &obs2, scope);
        assert!(
            !evs.is_empty(),
            "a centred text field over the bare desktop with only a small window listed was not taken for a lock screen"
        );
    }
}
