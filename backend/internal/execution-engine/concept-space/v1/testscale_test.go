package conceptspace

import (
	"os"
	"strconv"
	"testing"
)

// The tests' pictures change the moment the fake actuator acts (there is no
// real desktop to wait on), so the engine's expectation windows, pauses and
// polling deadlines are scaled down: a window that never confirms returns in
// a fraction of the time instead of holding the suite for seconds (the
// tests' fake captures change at once, so a shorter window sees the same
// thing — the polls inside it still run). Live runs (TH_LIVE_URL set) keep
// the real timings. TH_TEST_TIME_SCALE overrides the factor (e.g. 1 to run
// the suite with desktop timings).
func init() {
	if os.Getenv("TH_LIVE_URL") != "" {
		return
	}
	waitScale = 0.25
	if v := os.Getenv("TH_TEST_TIME_SCALE"); v != "" {
		if f, err := strconv.ParseFloat(v, 64); err == nil && f > 0 {
			waitScale = f
		}
	}
}

// setWaitScale lowers waitScale for the rest of one test and restores the
// suite's factor when the test ends. A test whose fake desktop never changes
// (a menu that never appears, a window that refuses to maximize) only waits
// out expectation windows that are known to miss: it does not depend on
// their length, so it can use a much shorter one than the rest of the suite.
func setWaitScale(t *testing.T, s float64) {
	t.Helper()
	old := waitScale
	waitScale = s
	t.Cleanup(func() { waitScale = old })
}
