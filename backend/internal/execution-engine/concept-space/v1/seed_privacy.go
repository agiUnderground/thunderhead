package conceptspace

// ---- Privacy ------------------------------------------------------------------
//
// The engine values privacy by default: a program installed here must not
// hand the machine over to whatever it sends home. The concept space knows
// what a program collects (telemetry, AI features) and the program's own way
// to turn it off (its policy file); installing a program hardens it before it
// is ever opened. Only a request that explicitly asks for it ("in the
// background", "without a terminal") skips the visible way.

// firefoxPrivacyPolicies is Firefox's own policy file: the telemetry, studies,
// crash-report submission, sponsored content, new-tab widgets and AI features
// turned off and locked, DuckDuckGo the search engine, and "restore previous
// session" on startup. The policies named first are the documented ones; the
// rest are prefs set through the Preferences policy (the telemetry prefs that
// Firefox refuses for stability reasons are left to DisableTelemetry, which
// covers them). Crash reports have a documented CrashReportsSubmit policy,
// but it exists only in Firefox Enterprise (154+): in the Firefox release
// tree that is installed here an unknown policy is a policy error, so the
// prefs it would set — plus the hang, on-demand and SSL error report
// switches — are set directly.
const firefoxPrivacyPolicies = `{"policies":{` +
	`"DisableTelemetry":true,` +
	`"DisableFirefoxStudies":true,` +
	`"DisableFirefoxAccounts":true,` +
	`"DisableFeedbackCommands":true,` +
	`"DisableProfileImport":true,` +
	`"DisableDefaultBrowserAgent":true,` +
	`"DisableRemoteImprovements":true,` +
	`"SkipTermsOfUse":true,` +
	`"DontCheckDefaultBrowser":true,` +
	`"SearchSuggestEnabled":false,` +
	`"NetworkPrediction":false,` +
	`"AIControls":{"Default":{"Value":"blocked","Locked":true}},` +
	`"SearchEngines":{"Default":"DuckDuckGo","Remove":["Google","Bing","Yahoo","Amazon.com","eBay","Wikipedia (en)"],"PreventInstalls":true},` +
	`"FirefoxHome":{"Search":true,"TopSites":false,"SponsoredTopSites":false,"Highlights":false,"Pocket":false,"SponsoredPocket":false,"Stories":false,"SponsoredStories":false,"Snippets":false,"Locked":true},` +
	`"UserMessaging":{"ExtensionRecommendations":false,"FeatureRecommendations":false,"UrlbarInterventions":false,"SkipOnboarding":true,"MoreFromMozilla":false,"FirefoxLabs":false,"Locked":true},` +
	`"EnableTrackingProtection":{"Value":true,"Locked":true,"Cryptomining":true,"Fingerprinting":true},` +
	`"Preferences":{` +
	`"browser.ml.enable":{"Value":false,"Status":"locked"},` +
	`"browser.ml.chat.enabled":{"Value":false,"Status":"locked"},` +
	`"browser.ml.chat.menu":{"Value":false,"Status":"locked"},` +
	`"browser.ml.chat.page":{"Value":false,"Status":"locked"},` +
	`"browser.ml.chat.shortcuts":{"Value":false,"Status":"locked"},` +
	`"browser.ml.chat.sidebar":{"Value":false,"Status":"locked"},` +
	`"extensions.ml.enabled":{"Value":false,"Status":"locked"},` +
	`"browser.preferences.moreFromMozilla":{"Value":false,"Status":"locked"},` +
	`"browser.aboutwelcome.enabled":{"Value":false,"Status":"locked"},` +
	`"browser.tabs.groups.smart.enabled":{"Value":false,"Status":"locked"},` +
	`"browser.shopping.experience2023.enabled":{"Value":false,"Status":"locked"},` +
	`"datareporting.policy.dataSubmissionEnabled":{"Value":false,"Status":"locked"},` +
	`"browser.crashReports.unsubmittedCheck.enabled":{"Value":false,"Status":"locked"},` +
	`"browser.crashReports.unsubmittedCheck.autoSubmit2":{"Value":false,"Status":"locked"},` +
	`"browser.crashReports.requestedNeverShowAgain":{"Value":true,"Status":"locked"},` +
	`"browser.crashReports.onDemand":{"Value":false,"Status":"locked"},` +
	`"browser.tabs.crashReporting.sendReport":{"Value":false,"Status":"locked"},` +
	`"browser.tabs.crashReporting.includeURL":{"Value":false,"Status":"locked"},` +
	`"dom.ipc.reportProcessHangs":{"Value":false,"Status":"locked"},` +
	`"dom.reporting.crash.enabled":{"Value":false,"Status":"locked"},` +
	`"security.ssl.errorReporting.enabled":{"Value":false,"Status":"locked"},` +
	`"browser.ping-centre.telemetry":{"Value":false,"Status":"locked"},` +
	`"browser.discovery.enabled":{"Value":false,"Status":"locked"},` +
	`"browser.send_pings":{"Value":false,"Status":"locked"},` +
	`"network.prefetch-next":{"Value":false,"Status":"locked"},` +
	`"network.dns.disablePrefetch":{"Value":true,"Status":"locked"},` +
	`"browser.urlbar.suggest.searches":{"Value":false,"Status":"locked"},` +
	`"browser.search.suggest.enabled":{"Value":false,"Status":"locked"},` +
	`"browser.urlbar.quicksuggest.enabled":{"Value":false,"Status":"locked"},` +
	`"browser.urlbar.quicksuggest.online.enabled":{"Value":false,"Status":"locked"},` +
	`"browser.urlbar.quicksuggest.mlEnabled":{"Value":false,"Status":"locked"},` +
	`"browser.urlbar.suggest.quicksuggest.all":{"Value":false,"Status":"locked"},` +
	`"browser.urlbar.suggest.quicksuggest.sponsored":{"Value":false,"Status":"locked"},` +
	`"browser.urlbar.suggest.quicksuggest.nonsponsored":{"Value":false,"Status":"locked"},` +
	`"browser.urlbar.suggest.trending":{"Value":false,"Status":"locked"},` +
	`"browser.urlbar.trending.featureGate":{"Value":false,"Status":"locked"},` +
	`"browser.urlbar.suggest.weather":{"Value":false,"Status":"locked"},` +
	`"browser.urlbar.suggest.temporal":{"Value":false,"Status":"locked"},` +
	`"browser.urlbar.suggest.temporal.seasonal":{"Value":false,"Status":"locked"},` +
	`"browser.urlbar.suggest.mdn":{"Value":false,"Status":"locked"},` +
	`"browser.urlbar.suggest.yelp":{"Value":false,"Status":"locked"},` +
	`"browser.urlbar.suggest.addons":{"Value":false,"Status":"locked"},` +
	`"browser.newtabpage.activity-stream.showWeather":{"Value":false,"Status":"locked"},` +
	`"browser.newtabpage.activity-stream.showSponsored":{"Value":false,"Status":"locked"},` +
	`"browser.newtabpage.activity-stream.showSponsoredTopSites":{"Value":false,"Status":"locked"},` +
	`"browser.newtabpage.activity-stream.feeds.section.topstories":{"Value":false,"Status":"locked"},` +
	`"browser.newtabpage.activity-stream.asrouter.userprefs.cfr.addons":{"Value":false,"Status":"locked"},` +
	`"browser.newtabpage.activity-stream.asrouter.userprefs.cfr.features":{"Value":false,"Status":"locked"},` +
	`"browser.startup.page":{"Value":3,"Status":"locked"},` +
	`"browser.sessionstore.resume_from_crash":{"Value":true,"Status":"locked"},` +
	`"browser.newtabpage.activity-stream.widgets.system.enabled":{"Value":false,"Status":"locked"},` +
	`"browser.newtabpage.activity-stream.widgets.enabled":{"Value":false,"Status":"locked"},` +
	`"browser.newtabpage.activity-stream.widgets.clocks.enabled":{"Value":false,"Status":"locked"},` +
	`"browser.newtabpage.activity-stream.widgets.focusTimer.enabled":{"Value":false,"Status":"locked"},` +
	`"browser.newtabpage.activity-stream.widgets.lists.enabled":{"Value":false,"Status":"locked"},` +
	`"browser.newtabpage.activity-stream.widgets.weather.enabled":{"Value":false,"Status":"locked"},` +
	`"browser.newtabpage.activity-stream.widgets.privacy.enabled":{"Value":false,"Status":"locked"},` +
	`"browser.newtabpage.activity-stream.widgets.crossword.enabled":{"Value":false,"Status":"locked"},` +
	`"browser.newtabpage.activity-stream.widgets.stocks.enabled":{"Value":false,"Status":"locked"},` +
	`"browser.newtabpage.activity-stream.widgets.recentSearches.enabled":{"Value":false,"Status":"locked"},` +
	`"browser.newtabpage.activity-stream.widgets.horoscopes.enabled":{"Value":false,"Status":"locked"},` +
	`"browser.newtabpage.activity-stream.widgets.travel.enabled":{"Value":false,"Status":"locked"},` +
	`"browser.newtabpage.activity-stream.widgets.solitaire.enabled":{"Value":false,"Status":"locked"},` +
	`"browser.newtabpage.activity-stream.widgets.wrexhamAFC.enabled":{"Value":false,"Status":"locked"},` +
	`"browser.newtabpage.activity-stream.widgets.pictureOfTheDay.enabled":{"Value":false,"Status":"locked"}` +
	`}}}`

// chromiumPrivacyPolicies is Chromium/Chrome's own policy file, hardened like
// Firefox's: telemetry, crash/metrics reporting, surveys, sign-in, sync,
// network prediction, safe-browsing reporting, the Privacy Sandbox and the
// generative-AI features off; no new-tab cards, suggestions or widgets; no
// sponsored/promotional content; third-party cookies blocked; no finch
// experiments; no media router/cast, no password-leak checks, no geolocation
// or notification prompts; DuckDuckGo the default search engine with
// suggestions off; and "restore last session" on startup.
const chromiumPrivacyPolicies = `{` +
	`"DefaultSearchProviderEnabled":true,` +
	`"DefaultSearchProviderName":"DuckDuckGo",` +
	`"DefaultSearchProviderSearchURL":"https://duckduckgo.com/?q={searchTerms}",` +
	`"DefaultSearchProviderSuggestURL":"https://duckduckgo.com/ac/?q={searchTerms}",` +
	`"SearchSuggestEnabled":false,` +
	`"MetricsReportingEnabled":false,` +
	`"URLKeyedAnonymizedDataCollectionEnabled":false,` +
	`"FeedbackSurveysEnabled":false,` +
	`"SpellCheckServiceEnabled":false,` +
	`"TranslateEnabled":false,` +
	`"AlternateErrorPagesEnabled":false,` +
	`"BrowserSignin":0,` +
	`"SigninAllowed":false,` +
	`"SyncDisabled":true,` +
	`"UserFeedbackAllowed":false,` +
	`"PromotionalTabsEnabled":false,` +
	`"PromotionsEnabled":false,` +
	`"PrivacySandboxPromptEnabled":false,` +
	`"PrivacySandboxAdTopicsEnabled":false,` +
	`"PrivacySandboxSiteEnabledAdsEnabled":false,` +
	`"PrivacySandboxAdMeasurementEnabled":false,` +
	`"GenAiDefaultSettings":2,` +
	`"GeminiSettings":1,` +
	`"AIModeSettings":1,` +
	`"DevToolsGenAiSettings":2,` +
	`"OptimizationGuideModelDownloading":2,` +
	`"HelpMeWriteSettings":2,` +
	`"ComposeSettings":2,` +
	`"TabCompareSettings":2,` +
	`"LensOverlaySettings":2,` +
	`"CreateThemesSettings":2,` +
	`"AutofillPredictionSettings":2,` +
	`"SearchContentSharingSettings":2,` +
	`"NetworkPredictionOptions":2,` +
	`"RestoreOnStartup":1,` +
	`"NTPContentSuggestionsEnabled":false,` +
	`"NTPCardsVisible":false,` +
	`"NTPCustomBackgroundEnabled":false,` +
	`"ShowAppsShortcutInBookmarkBar":false,` +
	`"BookmarkBarEnabled":false,` +
	`"DefaultBrowserSettingEnabled":false,` +
	`"BlockThirdPartyCookies":true,` +
	`"ChromeVariations":2,` +
	`"EnableMediaRouter":false,` +
	`"MediaRouterCastAllowAllIPs":false,` +
	`"PasswordLeakDetectionEnabled":false,` +
	`"PasswordManagerEnabled":false,` +
	`"AutofillCreditCardEnabled":false,` +
	`"SafeBrowsingExtendedReportingEnabled":false,` +
	`"SafeBrowsingSurveysEnabled":false,` +
	`"RemoteDebuggingAllowed":false,` +
	`"BackgroundModeEnabled":false,` +
	`"DefaultGeolocationSetting":2,` +
	`"DefaultNotificationsSetting":2,` +
	`"DefaultSensorsSetting":2,` +
	`"DefaultWebBluetoothGuardSetting":2` +
	`}`

// chromiumPrivacyCmd installs the policy where Chromium and Chrome read it
// (the open-source build and the Google build).
const chromiumPrivacyCmd = `mkdir -p /etc/chromium/policies/managed /etc/opt/chrome/policies/managed && install -m 644 {policy} /etc/chromium/policies/managed/thunderhead-privacy.json && install -m 644 {policy} /etc/opt/chrome/policies/managed/thunderhead-privacy.json`

// firefoxPrivacyCmd installs the policy file where every Firefox install
// reads it: the release tree's distribution directory and the system
// policies directory (a package-manager install). The policy itself is
// staged by the engine (a person's editor file); the terminal command only
// puts it in place, so the long JSON never has to be typed key by key.
const firefoxPrivacyCmd = `mkdir -p /opt/firefox/distribution /etc/firefox/policies && install -m 644 {policy} /opt/firefox/distribution/policies.json && install -m 644 {policy} /etc/firefox/policies/policies.json`

// seedPrivacy adds what the engine values (privacy) and knows about what
// programs send home: telemetry, AI features, and how each program's own
// settings turn them off.
func seedPrivacy(g *Graph) {
	e := g.AddEdge
	add := func(id, name, desc string, alias ...string) *Concept {
		return g.AddConcept(&Concept{ID: id, Name: name, Description: desc, Kind: KindAbstract, Aliases: alias})
	}
	add("value.privacy", "privacy", "what stays on this computer: nothing sent away, nothing watched, nothing profiled", "privacy", "private", "confidential", "data protection", "privacy preserving")
	add("engine", "the engine", "the concept space engine that works for the user: it reasons in concepts, entropy and probability", "the engine", "thunderhead", "concept space engine")
	add("telemetry", "telemetry", "the usage data, crash reports, studies and sponsored content a program sends to its maker", "telemetry", "usage data", "analytics", "crash reports", "data collection", "tracking", "metrics", "sponsored content")
	add("ai.features", "AI features", "the built-in assistant, chatbot and generative features of a program", "ai features", "ai", "assistant", "chatbot", "generative ai", "ml features")
	add("state.private", "private", "a program set to keep to itself: telemetry and AI features off", "private", "privacy-preserving", "hardened", "telemetry off")
	add("search.engine", "search engine", "the service a browser sends what is typed in its search field to", "search engine", "default search", "search provider")
	add("search.duckduckgo", "DuckDuckGo", "a search engine that does not track or profile the people who use it", "duckduckgo", "ddg", "duck duck go")
	add("act.protect-privacy", "protect privacy", "turn off what a program sends home: telemetry, studies, AI features, tracking", "protect privacy", "disable telemetry", "turn off telemetry", "disable ai", "turn off ai", "harden", "privatize", "stop telemetry")
	if c, ok := g.Get("act.protect-privacy"); ok {
		c.Kind = KindAction
	}

	// The engine values privacy: it would rather leave a program unhardened
	// than open it with its data going home.
	e("engine", "value.privacy", RelValues, 0.95, map[string]any{"note": "the engine values privacy by default"})
	e("value.privacy", "telemetry", RelExcludes, 0.9, nil)
	e("act.protect-privacy", "state.private", RelCauses, 0.95, nil)
	e("state.private", "telemetry", RelExcludes, 0.9, nil)
	e("state.private", "ai.features", RelExcludes, 0.85, nil)

	// What Firefox sends home, and how its own policies turn it off.
	e("app.firefox", "telemetry", RelCollects, 0.95, map[string]any{"note": "usage data, crash reports, studies, sponsored content"})
	e("app.firefox", "ai.features", RelCollects, 0.9, map[string]any{"note": "the built-in assistant / chatbot"})
	e("app.chromium", "telemetry", RelCollects, 0.95, map[string]any{"note": "usage data, crash reports and metrics"})
	e("app.chromium", "ai.features", RelCollects, 0.85, map[string]any{"note": "the built-in generative features"})
	e("app.google-chrome", "telemetry", RelCollects, 0.95, map[string]any{"note": "usage data, crash reports and metrics"})
	e("app.google-chrome", "ai.features", RelCollects, 0.85, map[string]any{"note": "the built-in generative features"})

	// What the engine values in a browser beyond silence: a search engine
	// that does not track the person — DuckDuckGo, not the ad-funded default.
	e("search.duckduckgo", "search.engine", RelIsA, 0.95, nil)
	e("search.duckduckgo", "value.privacy", RelValues, 0.95, map[string]any{"note": "does not track or profile its users"})
	e("engine", "search.duckduckgo", RelValues, 0.9, map[string]any{"note": "the engine prefers a search engine that does not profile the person"})
	e("app.firefox", "search.duckduckgo", RelUses, 0.9, map[string]any{"note": "its default search engine"})
	e("app.chromium", "search.duckduckgo", RelUses, 0.9, map[string]any{"note": "its default search engine"})
	e("app.google-chrome", "search.duckduckgo", RelUses, 0.9, map[string]any{"note": "its default search engine"})
	e("app.chromium", "command", RelDoneBy, 0.9, map[string]any{
		"action":  "act.protect-privacy",
		"cmd":     chromiumPrivacyCmd,
		"content": chromiumPrivacyPolicies,
		"note":    "write Chromium's policy file: telemetry, sign-in, sync, Privacy Sandbox, generative AI, network prediction and new-tab suggestions off, DuckDuckGo the default search engine, and restore the last session on startup",
	})
	e("app.google-chrome", "command", RelDoneBy, 0.9, map[string]any{
		"action":  "act.protect-privacy",
		"cmd":     chromiumPrivacyCmd,
		"content": chromiumPrivacyPolicies,
		"note":    "write Chrome's policy file (/etc/opt/chrome/policies/managed): telemetry, sign-in, sync, Privacy Sandbox, generative AI, network prediction and new-tab suggestions off, DuckDuckGo the default search engine, and restore the last session on startup",
	})
	e("app.firefox", "command", RelDoneBy, 0.9, map[string]any{
		"action":  "act.protect-privacy",
		"cmd":     firefoxPrivacyCmd,
		"content": firefoxPrivacyPolicies,
		"note":    "write Firefox's policy file: telemetry, studies, crash reports, sponsored content, new-tab widgets and AI features off and locked, DuckDuckGo the search engine, and restore the previous tabs and windows on startup",
	})
}
