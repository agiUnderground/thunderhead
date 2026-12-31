package conceptspace

import (
	"os"
	"strconv"
)

// The tests' pictures change the moment the fake actuator acts (there is no
// real desktop to wait on), so the engine's expectation windows and pauses
// are scaled down: a window that never confirms returns in a fraction of the
// time instead of holding the suite for seconds (the tests' fake captures
// change at once, so a shorter window sees the same thing). Live runs
// (TH_LIVE_URL set) keep the real timings. TH_TEST_TIME_SCALE overrides the
// factor (e.g. 1 to run the suite with desktop timings).
func init() {
	if os.Getenv("TH_LIVE_URL") != "" {
		return
	}
	waitScale = 0.5
	if v := os.Getenv("TH_TEST_TIME_SCALE"); v != "" {
		if f, err := strconv.ParseFloat(v, 64); err == nil && f > 0 {
			waitScale = f
		}
	}
}
