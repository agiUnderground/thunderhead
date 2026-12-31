package conceptspace

import "testing"

// r3ak: the site read off a Firefox address bar when the browser shows a
// subdomain is still the site asked for, even when the reader misreads a
// letter after the subdomain label too — live: "go to wikipedia.org" loaded
// www.wikipedia.org whose address bar read "warw.vikipedia.org" (www. read
// "warw.", the host's first w read "v"), siteShownMatches said no, the
// website was never confirmed and the engine fell back to `firefox
// https://wikipedia.org`, opening the site a second time (76 s, 6 tabs).
func TestSiteShownMatchesSubdomainMisread(t *testing.T) {
	for _, c := range []struct {
		shown, want string
		ok          bool
	}{
		// live: Firefox address bars misread "www." as "warw." / "w1arw."
		{"warw.vikipedia.org", "wikipedia.org", true},
		{"warw.videolan.org", "videolan.org", true},
		{"w1arw.videolan.org", "videolan.org", true},
		{"warw.freebsd.org", "freebsd.org", true},
		{"warw.vikipedia.ofg", "wikipedia.org", true},
		// a subdomain of another site is never the site
		{"warw.videolan.org", "gimp.org", false},
		{"docs.example.org", "example.com", false},
		{"notexample.com", "example.com", false},
		{"example.org", "example.com", false},
		{"warw.vikipedia.com", "wikipedia.org", false},
		{"", "wikipedia.org", false},
	} {
		if got := siteShownMatches(c.shown, c.want); got != c.ok {
			t.Errorf("siteShownMatches(%q, %q) = %v, want %v", c.shown, c.want, got, c.ok)
		}
	}
}
