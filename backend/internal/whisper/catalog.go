// Package whisper runs an open-source whisper.cpp engine locally to transcribe
// microphone audio sent by the browser.
//
// The engine is whisper.cpp's HTTP server (whisper-server), started lazily on
// a local unix socket in CPU-only, English-only mode. Models are English-only
// (.en) ggml files downloaded on demand from the official whisper.cpp
// HuggingFace repository into <data-dir>/models/whisper.
package whisper

import "fmt"

// modelBaseURL is the official whisper.cpp model repository on HuggingFace.
// The .en suffix marks the English-only models: the app only transcribes
// English, so multilingual variants are intentionally not offered.
const modelBaseURL = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/"

// Model describes one downloadable whisper.cpp model.
type Model struct {
	ID        string `json:"id"`
	Name      string `json:"name"`
	Filename  string `json:"filename"`
	SizeBytes int64  `json:"sizeBytes"`
	URL       string `json:"url"`
}

// Catalog lists the English-only models offered in Settings → Voice, from
// fastest/smallest to slowest/largest. DefaultModelID is the one picked on a
// fresh install.
var Catalog = []Model{
	{ID: "tiny.en", Name: "Tiny (English)", Filename: "ggml-tiny.en.bin", SizeBytes: 77704715, URL: modelBaseURL + "ggml-tiny.en.bin"},
	{ID: "base.en", Name: "Base (English)", Filename: "ggml-base.en.bin", SizeBytes: 147964211, URL: modelBaseURL + "ggml-base.en.bin"},
	{ID: "small.en", Name: "Small (English)", Filename: "ggml-small.en.bin", SizeBytes: 487614201, URL: modelBaseURL + "ggml-small.en.bin"},
	{ID: "medium.en", Name: "Medium (English)", Filename: "ggml-medium.en.bin", SizeBytes: 1533774781, URL: modelBaseURL + "ggml-medium.en.bin"},
}

// DefaultModelID is the model used until the user picks another one. base.en
// is the fast CPU default (about 5x smaller and several times faster than
// small.en, so transcription keeps up with live speech); pick small.en or
// medium.en in Settings → Voice for more accuracy at a slower pace.
const DefaultModelID = "base.en"

// FindModel returns the catalog entry with the given id.
func FindModel(id string) (Model, bool) {
	for _, m := range Catalog {
		if m.ID == id {
			return m, true
		}
	}
	return Model{}, false
}

// modelFileName is the filename of a model once downloaded.
func (m Model) fileName() string { return m.Filename }

// ErrUnknownModel is returned when a model id is not in Catalog.
func ErrUnknownModel(id string) error {
	return fmt.Errorf("unknown whisper model %q", id)
}
