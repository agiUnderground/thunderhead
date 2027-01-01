package conceptspace

import (
	"os"
	"path/filepath"
	"time"
)

func writeFileForTest(p string, n int) error {
	if err := os.MkdirAll(filepath.Dir(p), 0o755); err != nil {
		return err
	}
	return os.WriteFile(p, make([]byte, n), 0o644)
}

func timeNowMinus(d time.Duration) time.Time { return time.Now().Add(-d) }
