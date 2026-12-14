package transcript

import (
	"bufio"
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"time"
)

// PromptEntry represents a single user prompt extracted from a CLI agent's native transcript.
type PromptEntry struct {
	Index     int       `json:"index"`
	Text      string    `json:"text"`
	Preview   string    `json:"preview"`
	Timestamp time.Time `json:"timestamp,omitempty"`
}

// SessionTelemetry holds zero-copy read-only metrics & prompt history parsed directly
// from the agent CLI's native on-disk transcript (L2 signal layer).
type SessionTelemetry struct {
	Agent             string        `json:"agent"`
	SessionID         string        `json:"session_id,omitempty"`
	Model             string        `json:"model,omitempty"`
	Prompts           []PromptEntry `json:"prompts,omitempty"`
	InputTokens       int64         `json:"input_tokens,omitempty"`
	CacheReadTokens   int64         `json:"cache_read_tokens,omitempty"`
	CacheCreateTokens int64         `json:"cache_create_tokens,omitempty"`
	OutputTokens      int64         `json:"output_tokens,omitempty"`
	ContextUsed       int64         `json:"context_used,omitempty"`
	ContextWindow     int64         `json:"context_window,omitempty"`
	ContextPct        float64       `json:"context_pct,omitempty"`
	CacheHitPct       float64       `json:"cache_hit_pct,omitempty"`
	SuggestHandoff    bool          `json:"suggest_handoff,omitempty"`
	UpdatedAt         time.Time     `json:"updated_at,omitempty"`
}

// InspectRun reads native on-disk transcript files (Claude Code / Codex / agy) without copying
// or modifying them, returning prompt history, model name, cache hit rate, and context fullness.
func InspectRun(userHome, agent, workDir, sessionID string) SessionTelemetry {
	if strings.TrimSpace(userHome) == "" {
		userHome, _ = os.UserHomeDir()
	}
	out := SessionTelemetry{
		Agent:     strings.ToLower(strings.TrimSpace(agent)),
		SessionID: strings.TrimSpace(sessionID),
	}
	if userHome == "" {
		return out
	}

	switch out.Agent {
	case "claude":
		path := findClaudeTranscriptPath(userHome, workDir, out.SessionID)
		if path != "" {
			parseClaudeJSONL(path, &out)
		}
	case "codex":
		path := findCodexRolloutPath(userHome, workDir, out.SessionID)
		if path != "" {
			parseCodexJSONL(path, &out)
		}
		if len(out.Prompts) == 0 && out.SessionID != "" {
			parseCodexHistoryFallback(userHome, out.SessionID, &out)
		}
	case "agy":
		path := findAgyTranscriptPath(userHome, out.SessionID)
		if path != "" {
			parseAgyJSONL(path, &out)
		}
	}

	finalizeTelemetry(&out)
	return out
}

func finalizeTelemetry(t *SessionTelemetry) {
	if t.ContextWindow <= 0 {
		t.ContextWindow = inferContextWindow(t.Agent, t.Model)
	}
	if t.ContextWindow > 0 && t.ContextUsed > 0 {
		pct := (float64(t.ContextUsed) / float64(t.ContextWindow)) * 100.0
		if pct > 100 {
			pct = 100
		}
		t.ContextPct = pct
		t.SuggestHandoff = pct >= 80.0
	}
	totalIn := t.InputTokens + t.CacheReadTokens + t.CacheCreateTokens
	if totalIn > 0 && t.CacheReadTokens > 0 {
		t.CacheHitPct = (float64(t.CacheReadTokens) / float64(totalIn)) * 100.0
	}
	for i := range t.Prompts {
		t.Prompts[i].Index = i + 1
	}
}

func inferContextWindow(agent, model string) int64 {
	m := strings.ToLower(model)
	switch {
	case strings.Contains(m, "gemini"):
		return 1_000_000
	case strings.Contains(m, "1m"):
		return 1_000_000
	case strings.Contains(m, "gpt-5"), strings.Contains(m, "o3"), strings.Contains(m, "codex"):
		return 256_000
	case strings.Contains(m, "claude"), agent == "claude":
		return 200_000
	case agent == "codex":
		return 256_000
	case agent == "agy":
		return 1_000_000
	default:
		return 200_000
	}
}

func encodeClaudeProjectDir(workDir string) string {
	clean := filepath.Clean(strings.TrimSpace(workDir))
	if clean == "" || clean == "." {
		return ""
	}
	// Claude encodes /home/user/proj -> -home-user-proj
	s := strings.ReplaceAll(clean, "\\", "/")
	s = strings.ReplaceAll(s, "/", "-")
	s = strings.ReplaceAll(s, "_", "-")
	return s
}

func findClaudeTranscriptPath(userHome, workDir, sessionID string) string {
	base := filepath.Join(userHome, ".claude", "projects")
	if sessionID != "" {
		if enc := encodeClaudeProjectDir(workDir); enc != "" {
			p := filepath.Join(base, enc, sessionID+".jsonl")
			if _, err := os.Stat(p); err == nil {
				return p
			}
		}
		// Scan project subdirectories for exact <sessionID>.jsonl match.
		if dirs, err := os.ReadDir(base); err == nil {
			for _, d := range dirs {
				if !d.IsDir() {
					continue
				}
				p := filepath.Join(base, d.Name(), sessionID+".jsonl")
				if _, err := os.Stat(p); err == nil {
					return p
				}
			}
		}
	}
	// Fallback: newest jsonl in encoded workDir if sessionID wasn't bound yet.
	if enc := encodeClaudeProjectDir(workDir); enc != "" {
		dir := filepath.Join(base, enc)
		entries, err := os.ReadDir(dir)
		if err == nil {
			var bestPath string
			var bestMod time.Time
			for _, e := range entries {
				if e.IsDir() || !strings.HasSuffix(e.Name(), ".jsonl") {
					continue
				}
				if fi, err := e.Info(); err == nil && fi.ModTime().After(bestMod) {
					bestMod = fi.ModTime()
					bestPath = filepath.Join(dir, e.Name())
				}
			}
			return bestPath
		}
	}
	return ""
}

func parseClaudeJSONL(path string, out *SessionTelemetry) {
	f, err := os.Open(path)
	if err != nil {
		return
	}
	defer f.Close()
	if fi, err := f.Stat(); err == nil {
		out.UpdatedAt = fi.ModTime()
	}

	sc := bufio.NewScanner(f)
	sc.Buffer(make([]byte, 64*1024), 4*1024*1024)
	for sc.Scan() {
		line := sc.Bytes()
		if len(line) == 0 {
			continue
		}
		var ev struct {
			Type      string `json:"type"`
			IsMeta    bool   `json:"isMeta"`
			Timestamp string `json:"timestamp"`
			Message   struct {
				Role    string          `json:"role"`
				Model   string          `json:"model"`
				Content json.RawMessage `json:"content"`
				Usage   struct {
					InputTokens              int64 `json:"input_tokens"`
					CacheReadInputTokens     int64 `json:"cache_read_input_tokens"`
					CacheCreationInputTokens int64 `json:"cache_creation_input_tokens"`
					OutputTokens             int64 `json:"output_tokens"`
				} `json:"usage"`
			} `json:"message"`
		}
		if json.Unmarshal(line, &ev) != nil {
			continue
		}
		ts, _ := time.Parse(time.RFC3339Nano, ev.Timestamp)
		if ev.Type == "user" && !ev.IsMeta {
			txt := extractMessageText(ev.Message.Content)
			if isUsefulPrompt(txt) {
				out.Prompts = append(out.Prompts, PromptEntry{
					Text:      txt,
					Preview:   compactOneLine(txt, 76),
					Timestamp: ts,
				})
			}
		} else if ev.Type == "assistant" {
			if ev.Message.Model != "" && !strings.HasPrefix(ev.Message.Model, "<") {
				out.Model = ev.Message.Model
			}
			u := ev.Message.Usage
			if u.InputTokens > 0 || u.CacheReadInputTokens > 0 || u.CacheCreationInputTokens > 0 || u.OutputTokens > 0 {
				out.InputTokens += u.InputTokens
				out.CacheReadTokens += u.CacheReadInputTokens
				out.CacheCreateTokens += u.CacheCreationInputTokens
				out.OutputTokens += u.OutputTokens
				turnCtx := u.InputTokens + u.CacheReadInputTokens + u.CacheCreationInputTokens
				if turnCtx > 0 {
					out.ContextUsed = turnCtx
				}
			}
		}
	}
}

func findCodexRolloutPath(userHome, workDir, sessionID string) string {
	root := filepath.Join(userHome, ".codex", "sessions")
	var bestPath string
	var bestMod time.Time
	now := time.Now()
	// Check last 14 days quickly before full walk.
	for i := 0; i < 14; i++ {
		day := now.AddDate(0, 0, -i)
		dir := filepath.Join(root, day.Format("2006"), day.Format("01"), day.Format("02"))
		entries, err := os.ReadDir(dir)
		if err != nil {
			continue
		}
		for _, e := range entries {
			if e.IsDir() || !strings.HasPrefix(e.Name(), "rollout-") || !strings.HasSuffix(e.Name(), ".jsonl") {
				continue
			}
			full := filepath.Join(dir, e.Name())
			if sessionID != "" && strings.Contains(e.Name(), sessionID) {
				return full
			}
			if sessionID == "" && workDir != "" {
				if fi, err := e.Info(); err == nil && fi.ModTime().After(bestMod) {
					if codexRolloutMatchesCWD(full, workDir) {
						bestMod = fi.ModTime()
						bestPath = full
					}
				}
			}
		}
	}
	if bestPath != "" {
		return bestPath
	}
	// Fallback walk for older resumed sessions outside the 14-day fast window.
	var found string
	_ = filepath.WalkDir(root, func(p string, d os.DirEntry, err error) error {
		if err != nil || d.IsDir() {
			return nil
		}
		name := d.Name()
		if !strings.HasPrefix(name, "rollout-") || !strings.HasSuffix(name, ".jsonl") {
			return nil
		}
		if sessionID != "" && strings.Contains(name, sessionID) {
			found = p
			return filepath.SkipAll
		}
		if sessionID == "" && workDir != "" {
			if fi, infoErr := d.Info(); infoErr == nil && fi.ModTime().After(bestMod) {
				if codexRolloutMatchesCWD(p, workDir) {
					bestMod = fi.ModTime()
					bestPath = p
				}
			}
		}
		return nil
	})
	if found != "" {
		return found
	}
	return bestPath
}

func codexRolloutMatchesCWD(path, workDir string) bool {
	f, err := os.Open(path)
	if err != nil {
		return false
	}
	defer f.Close()
	sc := bufio.NewScanner(f)
	sc.Buffer(make([]byte, 32*1024), 512*1024)
	if !sc.Scan() {
		return false
	}
	var meta struct {
		Type    string `json:"type"`
		Payload struct {
			CWD string `json:"cwd"`
		} `json:"payload"`
	}
	if json.Unmarshal(sc.Bytes(), &meta) != nil || meta.Type != "session_meta" {
		return false
	}
	return filepath.Clean(meta.Payload.CWD) == filepath.Clean(workDir)
}

func parseCodexJSONL(path string, out *SessionTelemetry) {
	f, err := os.Open(path)
	if err != nil {
		return
	}
	defer f.Close()
	if fi, err := f.Stat(); err == nil {
		out.UpdatedAt = fi.ModTime()
	}

	sc := bufio.NewScanner(f)
	sc.Buffer(make([]byte, 64*1024), 4*1024*1024)
	for sc.Scan() {
		var ev struct {
			Timestamp string          `json:"timestamp"`
			Type      string          `json:"type"`
			Payload   json.RawMessage `json:"payload"`
		}
		if json.Unmarshal(sc.Bytes(), &ev) != nil {
			continue
		}
		ts, _ := time.Parse(time.RFC3339Nano, ev.Timestamp)
		switch ev.Type {
		case "turn_context":
			var tc struct {
				Model string `json:"model"`
			}
			if json.Unmarshal(ev.Payload, &tc) == nil && tc.Model != "" {
				out.Model = tc.Model
			}
		case "event_msg":
			var em struct {
				Type    string `json:"type"`
				Message string `json:"message"`
				Info    *struct {
					ModelContextWindow int64 `json:"model_context_window"`
					TotalTokenUsage    struct {
						InputTokens       int64 `json:"input_tokens"`
						CachedInputTokens int64 `json:"cached_input_tokens"`
						OutputTokens      int64 `json:"output_tokens"`
					} `json:"total_token_usage"`
					LastTokenUsage struct {
						InputTokens       int64 `json:"input_tokens"`
						CachedInputTokens int64 `json:"cached_input_tokens"`
						TotalTokens       int64 `json:"total_tokens"`
					} `json:"last_token_usage"`
				} `json:"info"`
			}
			if json.Unmarshal(ev.Payload, &em) != nil {
				continue
			}
			if em.Type == "user_message" && isUsefulPrompt(em.Message) {
				out.Prompts = append(out.Prompts, PromptEntry{
					Text:      strings.TrimSpace(em.Message),
					Preview:   compactOneLine(em.Message, 76),
					Timestamp: ts,
				})
			} else if em.Type == "token_count" && em.Info != nil {
				if em.Info.ModelContextWindow > 0 {
					out.ContextWindow = em.Info.ModelContextWindow
				}
				tot := em.Info.TotalTokenUsage
				if tot.InputTokens > 0 || tot.OutputTokens > 0 {
					out.InputTokens = tot.InputTokens
					out.CacheReadTokens = tot.CachedInputTokens
					out.OutputTokens = tot.OutputTokens
				}
				last := em.Info.LastTokenUsage
				if last.TotalTokens > 0 {
					out.ContextUsed = last.TotalTokens
				} else if last.InputTokens > 0 {
					out.ContextUsed = last.InputTokens
				}
			}
		}
	}
}

func parseCodexHistoryFallback(userHome, sessionID string, out *SessionTelemetry) {
	f, err := os.Open(filepath.Join(userHome, ".codex", "history.jsonl"))
	if err != nil {
		return
	}
	defer f.Close()
	sc := bufio.NewScanner(f)
	sc.Buffer(make([]byte, 64*1024), 1024*1024)
	for sc.Scan() {
		var h struct {
			SessionID string `json:"session_id"`
			TS        int64  `json:"ts"`
			Text      string `json:"text"`
		}
		if json.Unmarshal(sc.Bytes(), &h) == nil && h.SessionID == sessionID && isUsefulPrompt(h.Text) {
			var ts time.Time
			if h.TS > 0 {
				ts = time.Unix(h.TS, 0)
			}
			out.Prompts = append(out.Prompts, PromptEntry{
				Text:      strings.TrimSpace(h.Text),
				Preview:   compactOneLine(h.Text, 76),
				Timestamp: ts,
			})
		}
	}
}

func findAgyTranscriptPath(userHome, sessionID string) string {
	if sessionID == "" {
		return ""
	}
	p := filepath.Join(userHome, ".gemini", "antigravity-cli", "brain", sessionID, ".system_generated", "logs", "transcript.jsonl")
	if _, err := os.Stat(p); err == nil {
		return p
	}
	return ""
}

func parseAgyJSONL(path string, out *SessionTelemetry) {
	f, err := os.Open(path)
	if err != nil {
		return
	}
	defer f.Close()
	if fi, err := f.Stat(); err == nil {
		out.UpdatedAt = fi.ModTime()
	}
	sc := bufio.NewScanner(f)
	sc.Buffer(make([]byte, 64*1024), 4*1024*1024)
	for sc.Scan() {
		var row struct {
			Type            string `json:"type"`
			Source          string `json:"source"`
			Role            string `json:"role"`
			Content         string `json:"content"`
			Model           string `json:"model"`
			CreatedAt       string `json:"created_at"`
			InputTokens     int64  `json:"input_tokens"`
			CacheReadTokens int64  `json:"cache_read_tokens"`
			OutputTokens    int64  `json:"output_tokens"`
		}
		if json.Unmarshal(sc.Bytes(), &row) != nil {
			continue
		}
		ts, _ := time.Parse(time.RFC3339Nano, row.CreatedAt)
		if row.Model != "" {
			out.Model = row.Model
		}
		if (row.Type == "USER_INPUT" && (row.Source == "" || row.Source == "USER_EXPLICIT")) || strings.EqualFold(row.Role, "user") {
			txt, _ := extractUserTextAndImages(row.Content)
			if isUsefulPrompt(txt) {
				out.Prompts = append(out.Prompts, PromptEntry{
					Text:      txt,
					Preview:   compactOneLine(txt, 76),
					Timestamp: ts,
				})
			}
		} else if row.Type == "PLANNER_RESPONSE" {
			if row.InputTokens > 0 || row.CacheReadTokens > 0 || row.OutputTokens > 0 {
				out.InputTokens += row.InputTokens
				out.CacheReadTokens += row.CacheReadTokens
				out.OutputTokens += row.OutputTokens
				turnCtx := row.InputTokens + row.CacheReadTokens
				if turnCtx > 0 {
					out.ContextUsed = turnCtx
				}
			}
		}
	}
}

func extractMessageText(raw json.RawMessage) string {
	if len(raw) == 0 {
		return ""
	}
	var s string
	if json.Unmarshal(raw, &s) == nil {
		return strings.TrimSpace(s)
	}
	var blocks []struct {
		Type string `json:"type"`
		Text string `json:"text"`
	}
	if json.Unmarshal(raw, &blocks) == nil {
		var parts []string
		for _, b := range blocks {
			if (b.Type == "text" || b.Type == "input_text") && strings.TrimSpace(b.Text) != "" {
				parts = append(parts, strings.TrimSpace(b.Text))
			}
		}
		return strings.Join(parts, "\n")
	}
	return ""
}

func isUsefulPrompt(s string) bool {
	s = strings.TrimSpace(s)
	if s == "" {
		return false
	}
	if strings.HasPrefix(s, "<command-name>") || strings.HasPrefix(s, "<local-command-") || strings.HasPrefix(s, "<system-") {
		return false
	}
	return true
}

func compactOneLine(s string, maxRunes int) string {
	s = strings.ReplaceAll(s, "\r", " ")
	s = strings.ReplaceAll(s, "\n", " ")
	s = strings.Join(strings.Fields(s), " ")
	runes := []rune(s)
	if len(runes) > maxRunes {
		return string(runes[:maxRunes-1]) + "…"
	}
	return s
}
