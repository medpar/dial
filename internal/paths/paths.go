// Package paths resolves every filesystem location dial reads or writes,
// honouring the same environment overrides as the Claude, Codex and agy CLIs.
package paths

import (
	"os"
	"path/filepath"
	"runtime"
)

func Home() string {
	if h := os.Getenv("HOME"); h != "" {
		return h
	}
	if h, err := os.UserHomeDir(); err == nil {
		return h
	}
	return ""
}

// DialHome is dial's own state directory: $DIAL_HOME or ~/.dial.
func DialHome() string {
	if d := os.Getenv("DIAL_HOME"); d != "" {
		return d
	}
	return filepath.Join(Home(), ".dial")
}

// ClaudeConfigDir is where Claude Code keeps settings and (on Linux) .credentials.json.
func ClaudeConfigDir() string {
	if d := os.Getenv("CLAUDE_CONFIG_DIR"); d != "" {
		return d
	}
	return filepath.Join(Home(), ".claude")
}

// ClaudeGlobalConfig is the .claude.json file that holds oauthAccount.
func ClaudeGlobalConfig() string {
	if d := os.Getenv("CLAUDE_CONFIG_DIR"); d != "" {
		return filepath.Join(d, ".claude.json")
	}
	return filepath.Join(Home(), ".claude.json")
}

// CodexHome is $CODEX_HOME or ~/.codex.
func CodexHome() string {
	if d := os.Getenv("CODEX_HOME"); d != "" {
		return d
	}
	return filepath.Join(Home(), ".codex")
}

// GeminiDir is $GEMINI_HOME/.gemini (if $GEMINI_HOME set) or ~/.gemini.
func GeminiDir() string {
	if d := os.Getenv("DIAL_GEMINI_DIR"); d != "" {
		return d
	}
	return filepath.Join(Home(), ".gemini")
}

// AntigravityCLIDir is ~/.gemini/antigravity-cli (where agy stores file tokens and logs).
func AntigravityCLIDir() string {
	return filepath.Join(GeminiDir(), "antigravity-cli")
}

// AntigravityAppDir is ~/.gemini/antigravity (where Antigravity.app stores shared state).
func AntigravityAppDir() string {
	return filepath.Join(GeminiDir(), "antigravity")
}

// AntigravityUnifiedFlag is ~/.gemini/antigravity-unified-session; when present,
// agy 1.5.30+ reads the "antigravity-unified" keyring slot instead of "antigravity".
func AntigravityUnifiedFlag() string {
	return filepath.Join(GeminiDir(), "antigravity-unified-session")
}

// AntigravityTokenFile is the file-backed agy token path used when no keyring is available.
func AntigravityTokenFile(home string) string {
	return filepath.Join(home, ".gemini", "antigravity-cli", "antigravity-oauth-token")
}

func IsMac() bool   { return runtime.GOOS == "darwin" }
func IsLinux() bool { return runtime.GOOS == "linux" }

// ClaudeDesktopData is the Claude desktop app's Electron user-data dir.
func ClaudeDesktopData() string {
	if d := os.Getenv("DIAL_CLAUDE_DESKTOP_DATA"); d != "" {
		return d
	}
	if IsMac() {
		return filepath.Join(Home(), "Library", "Application Support", "Claude")
	}
	return filepath.Join(Home(), ".config", "Claude")
}

// CodexDesktopData is the Codex desktop app's Electron user-data dir.
func CodexDesktopData() string {
	if d := os.Getenv("DIAL_CODEX_DESKTOP_DATA"); d != "" {
		return d
	}
	if IsMac() {
		return filepath.Join(Home(), "Library", "Application Support", "Codex")
	}
	return filepath.Join(Home(), ".config", "Codex")
}

// AntigravityDesktopData is the Antigravity desktop app's Electron user-data dir.
func AntigravityDesktopData() string {
	if d := os.Getenv("DIAL_ANTIGRAVITY_DESKTOP_DATA"); d != "" {
		return d
	}
	if IsMac() {
		return filepath.Join(Home(), "Library", "Application Support", "Antigravity")
	}
	return filepath.Join(Home(), ".config", "Antigravity")
}
