package main

import (
	"os"
	"path/filepath"
	"testing"
)

// The pre-rename database is renamed (with its WAL files) to the new name, so
// existing data survives the rename.
func TestMigrateLegacyDB(t *testing.T) {
	dir := t.TempDir()
	legacy := filepath.Join(dir, "useless-agent.db")
	db := filepath.Join(dir, "thunderhead.db")
	if err := os.WriteFile(legacy, []byte("rows"), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(legacy+"-wal", []byte("wal"), 0o644); err != nil {
		t.Fatal(err)
	}

	migrateLegacyDB(legacy, db)

	if b, err := os.ReadFile(db); err != nil || string(b) != "rows" {
		t.Fatalf("db = %q, %v; want the migrated file", b, err)
	}
	if b, err := os.ReadFile(db + "-wal"); err != nil || string(b) != "wal" {
		t.Fatalf("wal = %q, %v; want the migrated WAL", b, err)
	}
	if _, err := os.Stat(legacy); !os.IsNotExist(err) {
		t.Fatalf("legacy file still exists: %v", err)
	}

	// Both exist: the new database wins and the legacy file is left alone.
	dir2 := t.TempDir()
	legacy2 := filepath.Join(dir2, "useless-agent.db")
	db2 := filepath.Join(dir2, "thunderhead.db")
	_ = os.WriteFile(legacy2, []byte("old"), 0o644)
	_ = os.WriteFile(db2, []byte("new"), 0o644)
	migrateLegacyDB(legacy2, db2)
	if b, _ := os.ReadFile(db2); string(b) != "new" {
		t.Fatalf("existing new db overwritten: %q", b)
	}
	if b, _ := os.ReadFile(legacy2); string(b) != "old" {
		t.Fatalf("legacy db touched while the new one exists: %q", b)
	}

	// Nothing to migrate: no database is created.
	dir3 := t.TempDir()
	db3 := filepath.Join(dir3, "thunderhead.db")
	migrateLegacyDB(filepath.Join(dir3, "useless-agent.db"), db3)
	if _, err := os.Stat(db3); !os.IsNotExist(err) {
		t.Fatalf("migrate created a db from nothing: %v", err)
	}
}
