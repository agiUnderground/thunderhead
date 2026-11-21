package config

import (
	"embed"
	"encoding/json"
	"flag"
	"fmt"
	"log"
	"os"
	"path/filepath"
	"sync"
)

//go:embed assets/fonts/JetBrainsMono-Regular.ttf
var Fonts embed.FS

var (
	BindIP   = flag.String("ip", "127.0.0.1", "server bind IP address")
	BindPORT = flag.Int("port", 8080, "server port")
	Display  = flag.String("display", ":0", "X11 display to use (e.g., :0, :1, :2)")
	DPI      = flag.Float64("dpi", 72, "screen resolution in Dots Per Inch")
	Fontfile = flag.String("fontfile", "internal/config/assets/fonts/JetBrainsMono-Regular.ttf", "filename of the ttf font")
	Hinting  = flag.String("hinting", "none", "none | full")
	Size     = flag.Float64("size", 9, "font size in points")
	Spacing  = flag.Float64("spacing", 1.5, "line spacing (e.g. 2 means double spaced)")
	Wonb     = flag.Bool("whiteonblack", false, "white text on a black background")

	// LLM Configuration (CLI args)
	Provider = flag.String("provider", "", "LLM provider to use (deepseek, zai, gemini, openai, anthropic, qwen, minimax)")
	APIKey   = flag.String("key", "", "LLM API key")
	Model    = flag.String("model", "", "LLM model name")
	BaseURL  = flag.String("base-url", "", "LLM base URL (optional, uses provider default if not specified)")

	// Persistent storage and config file
	ConfigPath  = flag.String("config", "", "Path to JSON config file (optional)")
	DataDir     = flag.String("data-dir", "", "Persistent data directory for config, logs, and artifacts")
	SessionLogs = flag.Bool("session-logs", true, "Enable writing streamed session logs to persistent storage")
)

// ProviderCredentials holds credentials and model list for a single provider
type ProviderCredentials struct {
	APIKey  string   `json:"apiKey"`
	BaseURL string   `json:"baseUrl,omitempty"`
	Models  []string `json:"models,omitempty"`
}

// LoggingConfig controls persistent session logging
type LoggingConfig struct {
	Enabled *bool  `json:"enabled,omitempty"`
	Dir     string `json:"dir,omitempty"`
}

// ArtifactsConfig controls persistent artifact storage
type ArtifactsConfig struct {
	Dir string `json:"dir,omitempty"`
}

// FileConfig represents the optional JSON configuration file
type FileConfig struct {
	DefaultProvider string                         `json:"defaultProvider,omitempty"`
	DefaultModel    string                         `json:"defaultModel,omitempty"`
	Logging         LoggingConfig                  `json:"logging,omitempty"`
	Artifacts       ArtifactsConfig                `json:"artifacts,omitempty"`
	Providers       map[string]ProviderCredentials `json:"providers,omitempty"`
}

// ModelInfo describes a model and whether its provider has credentials configured
type ModelInfo struct {
	ID             string `json:"id"`
	Provider       string `json:"provider"`
	HasCredentials bool   `json:"hasCredentials"`
}

// LLMConfig holds the active/default LLM configuration
type LLMConfig struct {
	Provider string
	APIKey   string
	Model    string
	BaseURL  string
}

type runtimeConfig struct {
	mu              sync.RWMutex
	defaultProvider string
	defaultModel    string
	loggingEnabled  bool
	logsDir         string
	artifactsDir    string
	dataDir         string
	providers       map[string]ProviderCredentials
	providerOrder   []string
}

var rt = &runtimeConfig{
	loggingEnabled: true,
	providers:      make(map[string]ProviderCredentials),
	providerOrder:  []string{"deepseek", "zai", "gemini", "openai", "anthropic", "qwen", "minimax"},
}

func defaultProviderCatalog() map[string]ProviderCredentials {
	return map[string]ProviderCredentials{
		"deepseek": {
			BaseURL: "https://api.deepseek.com/v1",
			Models:  []string{"deepseek-flash", "deepseek-chat", "deepseek-reasoner"},
		},
		"zai": {
			BaseURL: "https://api.z.ai/api/paas/v4",
			Models:  []string{"glm-5.3", "glm-5.3-flash"},
		},
		"gemini": {
			BaseURL: "https://generativelanguage.googleapis.com/v1beta/openai/",
			Models:  []string{"gemini-4-neon", "gemini-2.5-pro", "gemini-2.5-flash"},
		},
		"openai": {
			BaseURL: "https://api.openai.com/v1",
			Models:  []string{"gpt-6.2-sol", "gpt-4o", "o3-mini"},
		},
		"anthropic": {
			BaseURL: "https://api.anthropic.com/v1/",
			Models:  []string{"claude-sonnet-5-5", "claude-opus-4-6"},
		},
		"qwen": {
			BaseURL: "https://dashscope-intl.aliyuncs.com/compatible-mode/v1",
			Models:  []string{"qwen4-max", "qwen-vl-max"},
		},
		"minimax": {
			BaseURL: "https://api.minimax.io/v1",
			Models:  []string{"MiniMax-M3.1-Flash", "MiniMax-M3.1"},
		},
	}
}

// LoadConfig loads the optional JSON config file and merges CLI arguments.
func LoadConfig() error {
	rt.mu.Lock()
	defer rt.mu.Unlock()

	rt.providers = defaultProviderCatalog()

	// Determine data directory
	dataDir := *DataDir
	if dataDir == "" {
		if envDir := os.Getenv("DATA_DIR"); envDir != "" {
			dataDir = envDir
		} else {
			dataDir = "./data"
		}
	}
	rt.dataDir = dataDir
	rt.logsDir = filepath.Join(dataDir, "logs")
	rt.artifactsDir = filepath.Join(dataDir, "artifacts")
	rt.loggingEnabled = *SessionLogs

	// Determine config file path
	cfgPath := *ConfigPath
	if cfgPath == "" {
		if envCfg := os.Getenv("CONFIG_PATH"); envCfg != "" {
			cfgPath = envCfg
		} else {
			candidate := filepath.Join(dataDir, "config.json")
			if _, err := os.Stat(candidate); err == nil {
				cfgPath = candidate
			}
		}
	}

	// Load optional config file if present
	if cfgPath != "" {
		data, err := os.ReadFile(cfgPath)
		if err != nil {
			if !os.IsNotExist(err) {
				return fmt.Errorf("failed to read config file %s: %w", cfgPath, err)
			}
			log.Printf("Config file %s not found; continuing with defaults/CLI flags", cfgPath)
		} else {
			var fc FileConfig
			if err := json.Unmarshal(data, &fc); err != nil {
				return fmt.Errorf("failed to parse config file %s: %w", cfgPath, err)
			}
			log.Printf("Loaded config file: %s", cfgPath)

			if fc.DefaultProvider != "" {
				rt.defaultProvider = fc.DefaultProvider
			}
			if fc.DefaultModel != "" {
				rt.defaultModel = fc.DefaultModel
			}
			if fc.Logging.Enabled != nil {
				rt.loggingEnabled = *fc.Logging.Enabled
			}
			if fc.Logging.Dir != "" {
				rt.logsDir = fc.Logging.Dir
			}
			if fc.Artifacts.Dir != "" {
				rt.artifactsDir = fc.Artifacts.Dir
			}

			for name, pcfg := range fc.Providers {
				existing, exists := rt.providers[name]
				if !exists {
					rt.providerOrder = append(rt.providerOrder, name)
				}
				if pcfg.APIKey != "" {
					existing.APIKey = pcfg.APIKey
				}
				if pcfg.BaseURL != "" {
					existing.BaseURL = pcfg.BaseURL
				}
				if len(pcfg.Models) > 0 {
					existing.Models = pcfg.Models
				}
				rt.providers[name] = existing
			}
		}
	}

	// Merge CLI flags (CLI args take precedence for the specified provider)
	cliProvider := *Provider
	if cliProvider == "" && (*APIKey != "" || *Model != "" || *BaseURL != "") {
		cliProvider = "deepseek"
	}
	if cliProvider != "" {
		existing, exists := rt.providers[cliProvider]
		if !exists {
			rt.providerOrder = append(rt.providerOrder, cliProvider)
		}
		if *APIKey != "" {
			existing.APIKey = *APIKey
		}
		if *BaseURL != "" {
			existing.BaseURL = *BaseURL
		}
		if *Model != "" {
			found := false
			for _, m := range existing.Models {
				if m == *Model {
					found = true
					break
				}
			}
			if !found {
				existing.Models = append([]string{*Model}, existing.Models...)
			}
			rt.defaultModel = *Model
		}
		rt.providers[cliProvider] = existing
		rt.defaultProvider = cliProvider
	}

	// Pick sensible default provider/model if still unset
	if rt.defaultProvider == "" {
		// Prefer first provider that has credentials
		for _, name := range rt.providerOrder {
			if p, ok := rt.providers[name]; ok && p.APIKey != "" {
				rt.defaultProvider = name
				break
			}
		}
		if rt.defaultProvider == "" {
			rt.defaultProvider = "deepseek"
		}
	}

	if rt.defaultModel == "" {
		if p, ok := rt.providers[rt.defaultProvider]; ok && len(p.Models) > 0 {
			rt.defaultModel = p.Models[0]
		}
	}

	return nil
}

// GetLLMConfig returns the current default LLM configuration
func GetLLMConfig() LLMConfig {
	rt.mu.RLock()
	defer rt.mu.RUnlock()

	p := rt.providers[rt.defaultProvider]
	return LLMConfig{
		Provider: rt.defaultProvider,
		APIKey:   p.APIKey,
		Model:    rt.defaultModel,
		BaseURL:  p.BaseURL,
	}
}

// GetProviderConfig returns credentials/config for a specific provider
func GetProviderConfig(provider string) (ProviderCredentials, bool) {
	rt.mu.RLock()
	defer rt.mu.RUnlock()
	p, ok := rt.providers[provider]
	return p, ok
}

// ResolveProviderForModel finds the provider name for a given model ID
func ResolveProviderForModel(model string) (string, bool) {
	rt.mu.RLock()
	defer rt.mu.RUnlock()

	for _, name := range rt.providerOrder {
		p := rt.providers[name]
		for _, m := range p.Models {
			if m == model {
				return name, true
			}
		}
	}
	return "", false
}

// GetDefaultProviderAndModel returns the default provider and model
func GetDefaultProviderAndModel() (string, string) {
	rt.mu.RLock()
	defer rt.mu.RUnlock()
	return rt.defaultProvider, rt.defaultModel
}

// GetAvailableModels returns all known models with their credential status,
// with models that have credentials listed first.
func GetAvailableModels() []ModelInfo {
	rt.mu.RLock()
	defer rt.mu.RUnlock()

	withCreds := make([]ModelInfo, 0)
	withoutCreds := make([]ModelInfo, 0)
	for _, name := range rt.providerOrder {
		p, ok := rt.providers[name]
		if !ok {
			continue
		}
		hasCreds := p.APIKey != ""
		for _, m := range p.Models {
			info := ModelInfo{
				ID:             m,
				Provider:       name,
				HasCredentials: hasCreds,
			}
			if hasCreds {
				withCreds = append(withCreds, info)
			} else {
				withoutCreds = append(withoutCreds, info)
			}
		}
	}
	return append(withCreds, withoutCreds...)
}

// IsSessionLoggingEnabled returns whether persistent session log files are enabled
func IsSessionLoggingEnabled() bool {
	rt.mu.RLock()
	defer rt.mu.RUnlock()
	return rt.loggingEnabled
}

// GetLogsDir returns the directory for persistent session logs
func GetLogsDir() string {
	rt.mu.RLock()
	defer rt.mu.RUnlock()
	return rt.logsDir
}

// GetArtifactsDir returns the directory for persistent task artifacts
func GetArtifactsDir() string {
	rt.mu.RLock()
	defer rt.mu.RUnlock()
	return rt.artifactsDir
}
