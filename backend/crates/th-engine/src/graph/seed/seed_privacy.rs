//! Port of `backend/internal/execution-engine/concept-space/v1/seed_privacy.go`.

use crate::*;
use serde_json::{Value, json};
use std::sync::Arc;

// The policy documents and commands that turn a browser's telemetry off.
pub const FIREFOX_PRIVACY_POLICIES: &str = r#"{"policies":{"DisableTelemetry":true,"DisableFirefoxStudies":true,"DisableFirefoxAccounts":true,"DisableFeedbackCommands":true,"DisableProfileImport":true,"DisableDefaultBrowserAgent":true,"DisableRemoteImprovements":true,"SkipTermsOfUse":true,"DontCheckDefaultBrowser":true,"SearchSuggestEnabled":false,"NetworkPrediction":false,"AIControls":{"Default":{"Value":"blocked","Locked":true}},"SearchEngines":{"Default":"DuckDuckGo","Remove":["Google","Bing","Yahoo","Amazon.com","eBay","Wikipedia (en)"],"PreventInstalls":true},"FirefoxHome":{"Search":true,"TopSites":false,"SponsoredTopSites":false,"Highlights":false,"Pocket":false,"SponsoredPocket":false,"Stories":false,"SponsoredStories":false,"Snippets":false,"Locked":true},"UserMessaging":{"ExtensionRecommendations":false,"FeatureRecommendations":false,"UrlbarInterventions":false,"SkipOnboarding":true,"MoreFromMozilla":false,"FirefoxLabs":false,"Locked":true},"EnableTrackingProtection":{"Value":true,"Locked":true,"Cryptomining":true,"Fingerprinting":true},"Preferences":{"browser.ml.enable":{"Value":false,"Status":"locked"},"browser.ml.chat.enabled":{"Value":false,"Status":"locked"},"browser.ml.chat.menu":{"Value":false,"Status":"locked"},"browser.ml.chat.page":{"Value":false,"Status":"locked"},"browser.ml.chat.shortcuts":{"Value":false,"Status":"locked"},"browser.ml.chat.sidebar":{"Value":false,"Status":"locked"},"extensions.ml.enabled":{"Value":false,"Status":"locked"},"browser.preferences.moreFromMozilla":{"Value":false,"Status":"locked"},"browser.aboutwelcome.enabled":{"Value":false,"Status":"locked"},"browser.tabs.groups.smart.enabled":{"Value":false,"Status":"locked"},"browser.shopping.experience2023.enabled":{"Value":false,"Status":"locked"},"datareporting.policy.dataSubmissionEnabled":{"Value":false,"Status":"locked"},"browser.crashReports.unsubmittedCheck.enabled":{"Value":false,"Status":"locked"},"browser.crashReports.unsubmittedCheck.autoSubmit2":{"Value":false,"Status":"locked"},"browser.crashReports.requestedNeverShowAgain":{"Value":true,"Status":"locked"},"browser.crashReports.onDemand":{"Value":false,"Status":"locked"},"browser.tabs.crashReporting.sendReport":{"Value":false,"Status":"locked"},"browser.tabs.crashReporting.includeURL":{"Value":false,"Status":"locked"},"dom.ipc.reportProcessHangs":{"Value":false,"Status":"locked"},"dom.reporting.crash.enabled":{"Value":false,"Status":"locked"},"security.ssl.errorReporting.enabled":{"Value":false,"Status":"locked"},"browser.ping-centre.telemetry":{"Value":false,"Status":"locked"},"browser.discovery.enabled":{"Value":false,"Status":"locked"},"browser.send_pings":{"Value":false,"Status":"locked"},"network.prefetch-next":{"Value":false,"Status":"locked"},"network.dns.disablePrefetch":{"Value":true,"Status":"locked"},"browser.urlbar.suggest.searches":{"Value":false,"Status":"locked"},"browser.search.suggest.enabled":{"Value":false,"Status":"locked"},"browser.urlbar.quicksuggest.enabled":{"Value":false,"Status":"locked"},"browser.urlbar.quicksuggest.online.enabled":{"Value":false,"Status":"locked"},"browser.urlbar.quicksuggest.mlEnabled":{"Value":false,"Status":"locked"},"browser.urlbar.suggest.quicksuggest.all":{"Value":false,"Status":"locked"},"browser.urlbar.suggest.quicksuggest.sponsored":{"Value":false,"Status":"locked"},"browser.urlbar.suggest.quicksuggest.nonsponsored":{"Value":false,"Status":"locked"},"browser.urlbar.suggest.trending":{"Value":false,"Status":"locked"},"browser.urlbar.trending.featureGate":{"Value":false,"Status":"locked"},"browser.urlbar.suggest.weather":{"Value":false,"Status":"locked"},"browser.urlbar.suggest.temporal":{"Value":false,"Status":"locked"},"browser.urlbar.suggest.temporal.seasonal":{"Value":false,"Status":"locked"},"browser.urlbar.suggest.mdn":{"Value":false,"Status":"locked"},"browser.urlbar.suggest.yelp":{"Value":false,"Status":"locked"},"browser.urlbar.suggest.addons":{"Value":false,"Status":"locked"},"browser.newtabpage.activity-stream.showWeather":{"Value":false,"Status":"locked"},"browser.newtabpage.activity-stream.showSponsored":{"Value":false,"Status":"locked"},"browser.newtabpage.activity-stream.showSponsoredTopSites":{"Value":false,"Status":"locked"},"browser.newtabpage.activity-stream.feeds.section.topstories":{"Value":false,"Status":"locked"},"browser.newtabpage.activity-stream.asrouter.userprefs.cfr.addons":{"Value":false,"Status":"locked"},"browser.newtabpage.activity-stream.asrouter.userprefs.cfr.features":{"Value":false,"Status":"locked"},"browser.startup.page":{"Value":3,"Status":"locked"},"browser.sessionstore.resume_from_crash":{"Value":true,"Status":"locked"},"browser.newtabpage.activity-stream.widgets.system.enabled":{"Value":false,"Status":"locked"},"browser.newtabpage.activity-stream.widgets.enabled":{"Value":false,"Status":"locked"},"browser.newtabpage.activity-stream.widgets.clocks.enabled":{"Value":false,"Status":"locked"},"browser.newtabpage.activity-stream.widgets.focusTimer.enabled":{"Value":false,"Status":"locked"},"browser.newtabpage.activity-stream.widgets.lists.enabled":{"Value":false,"Status":"locked"},"browser.newtabpage.activity-stream.widgets.weather.enabled":{"Value":false,"Status":"locked"},"browser.newtabpage.activity-stream.widgets.privacy.enabled":{"Value":false,"Status":"locked"},"browser.newtabpage.activity-stream.widgets.crossword.enabled":{"Value":false,"Status":"locked"},"browser.newtabpage.activity-stream.widgets.stocks.enabled":{"Value":false,"Status":"locked"},"browser.newtabpage.activity-stream.widgets.recentSearches.enabled":{"Value":false,"Status":"locked"},"browser.newtabpage.activity-stream.widgets.horoscopes.enabled":{"Value":false,"Status":"locked"},"browser.newtabpage.activity-stream.widgets.travel.enabled":{"Value":false,"Status":"locked"},"browser.newtabpage.activity-stream.widgets.solitaire.enabled":{"Value":false,"Status":"locked"},"browser.newtabpage.activity-stream.widgets.wrexhamAFC.enabled":{"Value":false,"Status":"locked"},"browser.newtabpage.activity-stream.widgets.pictureOfTheDay.enabled":{"Value":false,"Status":"locked"}}}}"#;
pub const CHROMIUM_PRIVACY_POLICIES: &str = r#"{"DefaultSearchProviderEnabled":true,"DefaultSearchProviderName":"DuckDuckGo","DefaultSearchProviderSearchURL":"https://duckduckgo.com/?q={searchTerms}","DefaultSearchProviderSuggestURL":"https://duckduckgo.com/ac/?q={searchTerms}","SearchSuggestEnabled":false,"MetricsReportingEnabled":false,"URLKeyedAnonymizedDataCollectionEnabled":false,"FeedbackSurveysEnabled":false,"SpellCheckServiceEnabled":false,"TranslateEnabled":false,"AlternateErrorPagesEnabled":false,"BrowserSignin":0,"SigninAllowed":false,"SyncDisabled":true,"UserFeedbackAllowed":false,"PromotionalTabsEnabled":false,"PromotionsEnabled":false,"PrivacySandboxPromptEnabled":false,"PrivacySandboxAdTopicsEnabled":false,"PrivacySandboxSiteEnabledAdsEnabled":false,"PrivacySandboxAdMeasurementEnabled":false,"GenAiDefaultSettings":2,"GeminiSettings":1,"AIModeSettings":1,"DevToolsGenAiSettings":2,"OptimizationGuideModelDownloading":2,"HelpMeWriteSettings":2,"ComposeSettings":2,"TabCompareSettings":2,"LensOverlaySettings":2,"CreateThemesSettings":2,"AutofillPredictionSettings":2,"SearchContentSharingSettings":2,"NetworkPredictionOptions":2,"RestoreOnStartup":1,"NTPContentSuggestionsEnabled":false,"NTPCardsVisible":false,"NTPCustomBackgroundEnabled":false,"ShowAppsShortcutInBookmarkBar":false,"BookmarkBarEnabled":false,"DefaultBrowserSettingEnabled":false,"BlockThirdPartyCookies":true,"ChromeVariations":2,"EnableMediaRouter":false,"MediaRouterCastAllowAllIPs":false,"PasswordLeakDetectionEnabled":false,"PasswordManagerEnabled":false,"AutofillCreditCardEnabled":false,"SafeBrowsingExtendedReportingEnabled":false,"SafeBrowsingSurveysEnabled":false,"RemoteDebuggingAllowed":false,"BackgroundModeEnabled":false,"DefaultGeolocationSetting":2,"DefaultNotificationsSetting":2,"DefaultSensorsSetting":2,"DefaultWebBluetoothGuardSetting":2}"#;
pub const CHROMIUM_PRIVACY_CMD: &str = r#"mkdir -p /etc/chromium/policies/managed /etc/opt/chrome/policies/managed && install -m 644 {policy} /etc/chromium/policies/managed/thunderhead-privacy.json && install -m 644 {policy} /etc/opt/chrome/policies/managed/thunderhead-privacy.json"#;
pub const FIREFOX_PRIVACY_CMD: &str = r#"mkdir -p /opt/firefox/distribution /etc/firefox/policies && install -m 644 {policy} /opt/firefox/distribution/policies.json && install -m 644 {policy} /etc/firefox/policies/policies.json"#;


/// seedPrivacy adds what the engine values (privacy) and knows about what
/// programs send home: telemetry, AI features, and how each program's own
/// settings turn them off.
pub fn seed_privacy(g: &Graph) {
    let e = |from: &str, to: &str, relation: &str, p: f64, meta: Option<Value>| {
        add_edge(g, from, to, relation, p, meta);
    };
    let add = |id: &str, name: &str, desc: &str, alias: &[&str]| -> Arc<Concept> {
        g.add_concept(&Concept {
            id: id.into(),
            name: name.into(),
            description: desc.into(),
            kind: KIND_ABSTRACT.into(),
            aliases: strs(alias),
            ..Default::default()
        })
    };
    add("value.privacy", "privacy", "what stays on this computer: nothing sent away, nothing watched, nothing profiled", &["privacy", "private", "confidential", "data protection", "privacy preserving"]);
    add("engine", "the engine", "the concept space engine that works for the user: it reasons in concepts, entropy and probability", &["the engine", "thunderhead", "concept space engine"]);
    add("telemetry", "telemetry", "the usage data, crash reports, studies and sponsored content a program sends to its maker", &["telemetry", "usage data", "analytics", "crash reports", "data collection", "tracking", "metrics", "sponsored content"]);
    add("ai.features", "AI features", "the built-in assistant, chatbot and generative features of a program", &["ai features", "ai", "assistant", "chatbot", "generative ai", "ml features"]);
    add("state.private", "private", "a program set to keep to itself: telemetry and AI features off", &["private", "privacy-preserving", "hardened", "telemetry off"]);
    add("search.engine", "search engine", "the service a browser sends what is typed in its search field to", &["search engine", "default search", "search provider"]);
    add("search.duckduckgo", "DuckDuckGo", "a search engine that does not track or profile the people who use it", &["duckduckgo", "ddg", "duck duck go"]);
    add("act.protect-privacy", "protect privacy", "turn off what a program sends home: telemetry, studies, AI features, tracking", &["protect privacy", "disable telemetry", "turn off telemetry", "disable ai", "turn off ai", "harden", "privatize", "stop telemetry"]);
    with_concept(g, "act.protect-privacy", |c| c.kind = KIND_ACTION.into());
    // The engine values privacy: it would rather leave a program unhardened
    // than open it with its data going home.
    e("engine", "value.privacy", REL_VALUES, 0.95, Some(json!({"note": "the engine values privacy by default"})));
    e("value.privacy", "telemetry", REL_EXCLUDES, 0.9, None);
    e("act.protect-privacy", "state.private", REL_CAUSES, 0.95, None);
    e("state.private", "telemetry", REL_EXCLUDES, 0.9, None);
    e("state.private", "ai.features", REL_EXCLUDES, 0.85, None);

    // What Firefox sends home, and how its own policies turn it off.
    e("app.firefox", "telemetry", REL_COLLECTS, 0.95, Some(json!({"note": "usage data, crash reports, studies, sponsored content"})));
    e("app.firefox", "ai.features", REL_COLLECTS, 0.9, Some(json!({"note": "the built-in assistant / chatbot"})));
    e("app.chromium", "telemetry", REL_COLLECTS, 0.95, Some(json!({"note": "usage data, crash reports and metrics"})));
    e("app.chromium", "ai.features", REL_COLLECTS, 0.85, Some(json!({"note": "the built-in generative features"})));
    e("app.google-chrome", "telemetry", REL_COLLECTS, 0.95, Some(json!({"note": "usage data, crash reports and metrics"})));
    e("app.google-chrome", "ai.features", REL_COLLECTS, 0.85, Some(json!({"note": "the built-in generative features"})));

    // What the engine values in a browser beyond silence: a search engine
    // that does not track the person — DuckDuckGo, not the ad-funded default.
    e("search.duckduckgo", "search.engine", REL_IS_A, 0.95, None);
    e("search.duckduckgo", "value.privacy", REL_VALUES, 0.95, Some(json!({"note": "does not track or profile its users"})));
    e("engine", "search.duckduckgo", REL_VALUES, 0.9, Some(json!({"note": "the engine prefers a search engine that does not profile the person"})));
    e("app.firefox", "search.duckduckgo", REL_USES, 0.9, Some(json!({"note": "its default search engine"})));
    e("app.chromium", "search.duckduckgo", REL_USES, 0.9, Some(json!({"note": "its default search engine"})));
    e("app.google-chrome", "search.duckduckgo", REL_USES, 0.9, Some(json!({"note": "its default search engine"})));
    e("app.chromium", "command", REL_DONE_BY, 0.9, Some(json!({ "action":  "act.protect-privacy", "cmd":     CHROMIUM_PRIVACY_CMD, "content": CHROMIUM_PRIVACY_POLICIES, "note":    "write Chromium's policy file: telemetry, sign-in, sync, Privacy Sandbox, generative AI, network prediction and new-tab suggestions off, DuckDuckGo the default search engine, and restore the last session on startup", })));
    e("app.google-chrome", "command", REL_DONE_BY, 0.9, Some(json!({ "action":  "act.protect-privacy", "cmd":     CHROMIUM_PRIVACY_CMD, "content": CHROMIUM_PRIVACY_POLICIES, "note":    "write Chrome's policy file (/etc/opt/chrome/policies/managed): telemetry, sign-in, sync, Privacy Sandbox, generative AI, network prediction and new-tab suggestions off, DuckDuckGo the default search engine, and restore the last session on startup", })));
    e("app.firefox", "command", REL_DONE_BY, 0.9, Some(json!({ "action":  "act.protect-privacy", "cmd":     FIREFOX_PRIVACY_CMD, "content": FIREFOX_PRIVACY_POLICIES, "note":    "write Firefox's policy file: telemetry, studies, crash reports, sponsored content, new-tab widgets and AI features off and locked, DuckDuckGo the search engine, and restore the previous tabs and windows on startup", })));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Firefox policy is one JSON document whose telemetry, crash-report
    /// and AI prefs are locked off (Go `TestFirefoxPrivacyPolicyCrashReports`).
    #[test]
    fn firefox_privacy_policy_crash_reports() {
        let doc: Value = serde_json::from_str(FIREFOX_PRIVACY_POLICIES)
            .expect("firefoxPrivacyPolicies is valid JSON");
        let prefs = doc["policies"]["Preferences"]
            .as_object()
            .expect("policies.Preferences is an object");
        let want: &[(&str, bool)] = &[
            ("browser.crashReports.unsubmittedCheck.enabled", false),
            ("browser.crashReports.unsubmittedCheck.autoSubmit2", false),
            ("browser.crashReports.requestedNeverShowAgain", true),
            ("browser.crashReports.onDemand", false),
            ("browser.tabs.crashReporting.sendReport", false),
            ("browser.tabs.crashReporting.includeURL", false),
            ("dom.ipc.reportProcessHangs", false),
            ("dom.reporting.crash.enabled", false),
            ("security.ssl.errorReporting.enabled", false),
        ];
        for (name, value) in want {
            let pref = prefs.get(*name).unwrap_or_else(|| panic!("{name} missing from the Firefox policy"));
            assert_eq!(pref["Value"], json!(value), "{name} = {}, want {}", pref["Value"], value);
            assert_eq!(pref["Status"], json!("locked"), "{name} status = {}, want locked", pref["Status"]);
        }
        // Firefox's Preferences policy refuses prefs outside these prefixes (and
        // refuses security prefs outside its own allowlist); a refused pref is a
        // policy error in about:policies and never takes effect.
        let allowed = ["browser.", "datareporting.policy.", "dom.", "extensions.", "network."];
        for name in prefs.keys() {
            if name.starts_with("security.") {
                assert_eq!(name, "security.ssl.errorReporting.enabled", "{name} is not in Firefox's Preferences policy allowlist");
                continue;
            }
            assert!(
                allowed.iter().any(|p| name.starts_with(p)),
                "{name} is outside Firefox's Preferences policy prefixes"
            );
        }
    }

    /// The Chromium policy is one JSON document that turns telemetry and the
    /// generative features off.
    #[test]
    fn chromium_privacy_policy_is_valid_json() {
        let doc: Value = serde_json::from_str(CHROMIUM_PRIVACY_POLICIES)
            .expect("chromiumPrivacyPolicies is valid JSON");
        let obj = doc.as_object().expect("policy is an object");
        assert!(!obj.is_empty());
    }
}
