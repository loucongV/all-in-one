package transcript

import (
	"bufio"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"time"
)

// ChatToolCall represents a compact tool invocation rendered as a collapsible step in the Chat UI.
type ChatToolCall struct {
	Name    string `json:"name"`
	Summary string `json:"summary,omitempty"`
	Output  string `json:"output,omitempty"`
}

// ChatMessage represents one rendered turn (user or assistant) in the custom Chat UI.
type ChatMessage struct {
	ID        string         `json:"id"`
	Role      string         `json:"role"` // "user" | "assistant"
	Text      string         `json:"text"`
	Thinking  string         `json:"thinking,omitempty"`
	Tools     []ChatToolCall `json:"tools,omitempty"`
	Images    []string       `json:"images,omitempty"`
	Model     string         `json:"model,omitempty"`
	Timestamp time.Time      `json:"timestamp,omitempty"`
}

// ChatTranscript is the structured conversation snapshot returned by GET /api/runs/{id}/chat.
type ChatTranscript struct {
	Available  bool          `json:"available"`
	Agent      string        `json:"agent"`
	SessionID  string        `json:"session_id,omitempty"`
	Model      string        `json:"model,omitempty"`
	Messages   []ChatMessage `json:"messages"`
	TotalCount int           `json:"total_count"`
	UpdatedAt  time.Time     `json:"updated_at,omitempty"`
}

var (
	userRequestTagRe = regexp.MustCompile(`(?s)<USER_REQUEST>\s*(.*?)\s*</USER_REQUEST>`)
	clipImagePathRe  = regexp.MustCompile(`(?:'([^']*/\.aio/tmp/clip-[^']+\.(?:png|jpg|jpeg|webp|gif))'|"([^"]*/\.aio/tmp/clip-[^"]+\.(?:png|jpg|jpeg|webp|gif))"|(/[^\s'"<>]*/\.aio/tmp/clip-[^\s'"<>]+\.(?:png|jpg|jpeg|webp|gif)))`)
)

// ReadChat parses the agent's native on-disk JSONL transcript into clean structured chat messages.
// limit caps the returned tail (default 80 if <= 0).
func ReadChat(userHome, agent, workDir, sessionID string, limit int) ChatTranscript {
	if strings.TrimSpace(userHome) == "" {
		userHome, _ = os.UserHomeDir()
	}
	if limit <= 0 {
		limit = 80
	}
	ag := strings.ToLower(strings.TrimSpace(agent))
	sid := strings.TrimSpace(sessionID)
	out := ChatTranscript{
		Agent:     ag,
		SessionID: sid,
		Messages:  []ChatMessage{},
	}
	if userHome == "" {
		return out
	}

	var path string
	switch ag {
	case "agy":
		path = findAgyTranscriptPath(userHome, sid)
		if path != "" {
			out.Available = true
			parseAgyChat(path, &out)
		}
	case "codex":
		path = findCodexRolloutPath(userHome, workDir, sid)
		if path != "" {
			out.Available = true
			parseCodexChat(path, &out)
		}
	case "claude":
		path = findClaudeTranscriptPath(userHome, workDir, sid)
		if path != "" {
			out.Available = true
			parseClaudeChat(path, &out)
		}
	}

	out.Messages = coalesceAssistantTurns(out.Messages)
	out.TotalCount = len(out.Messages)
	if len(out.Messages) > limit {
		out.Messages = out.Messages[len(out.Messages)-limit:]
	}
	return out
}

func coalesceAssistantTurns(msgs []ChatMessage) []ChatMessage {
	if len(msgs) <= 1 {
		return msgs
	}
	out := make([]ChatMessage, 0, len(msgs))
	for _, m := range msgs {
		if m.Role == "assistant" && len(out) > 0 && out[len(out)-1].Role == "assistant" {
			prev := &out[len(out)-1]
			if m.Thinking != "" {
				if prev.Thinking != "" {
					prev.Thinking += "\n\n" + m.Thinking
				} else {
					prev.Thinking = m.Thinking
				}
			}
			if len(m.Tools) > 0 {
				prev.Tools = append(prev.Tools, m.Tools...)
			}
			if m.Text != "" {
				if prev.Text != "" {
					prev.Text += "\n\n" + m.Text
				} else {
					prev.Text = m.Text
				}
			}
			if m.Model != "" {
				prev.Model = m.Model
			}
			if !m.Timestamp.IsZero() {
				prev.Timestamp = m.Timestamp
			}
			continue
		}
		out = append(out, m)
	}
	return out
}

func extractUserTextAndImages(raw string) (string, []string) {
	text := strings.TrimSpace(raw)
	if m := userRequestTagRe.FindStringSubmatch(text); len(m) == 2 {
		text = strings.TrimSpace(m[1])
	}
	var images []string
	seen := map[string]struct{}{}
	cleaned := clipImagePathRe.ReplaceAllStringFunc(text, func(match string) string {
		sub := clipImagePathRe.FindStringSubmatch(match)
		p := ""
		for i := 1; i < len(sub); i++ {
			if sub[i] != "" {
				p = sub[i]
				break
			}
		}
		if p != "" {
			if _, ok := seen[p]; !ok {
				seen[p] = struct{}{}
				images = append(images, p)
			}
		}
		return ""
	})
	cleaned = strings.TrimSpace(cleaned)
	// Collapse redundant double spaces left behind after stripping inline clip paths.
	cleaned = strings.ReplaceAll(cleaned, "  ", " ")
	return cleaned, images
}

func summarizeToolArgs(name string, rawArgs any) string {
	m, ok := rawArgs.(map[string]any)
	if !ok {
		if s, ok := rawArgs.(string); ok {
			return compactOneLine(s, 96)
		}
		return ""
	}
	for _, key := range []string{
		"toolSummary", "Description", "Path", "path", "file_path",
		"CommandLine", "command", "cmd", "query", "pattern", "SearchPath",
	} {
		if v, exists := m[key]; exists {
			if s := stringifyCompact(v); s != "" {
				return compactOneLine(s, 96)
			}
		}
	}
	for k, v := range m {
		if s := stringifyCompact(v); s != "" {
			return compactOneLine(k+": "+s, 96)
		}
	}
	return ""
}

func stringifyCompact(v any) string {
	switch x := v.(type) {
	case string:
		return strings.TrimSpace(x)
	case []any:
		var parts []string
		for _, item := range x {
			if s, ok := item.(string); ok {
				parts = append(parts, s)
			}
		}
		return strings.Join(parts, " ")
	case float64, int, int64, bool:
		return fmt.Sprint(x)
	default:
		return ""
	}
}

func parseAgyChat(path string, out *ChatTranscript) {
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
	idx := 0
	for sc.Scan() {
		line := sc.Bytes()
		if len(line) == 0 {
			continue
		}
		var ev struct {
			StepIndex int             `json:"step_index"`
			Source    string          `json:"source"`
			Type      string          `json:"type"`
			CreatedAt string          `json:"created_at"`
			Model     string          `json:"model"`
			Content   string          `json:"content"`
			Thinking  string          `json:"thinking"`
			ToolCalls json.RawMessage `json:"tool_calls"`
		}
		if json.Unmarshal(line, &ev) != nil {
			continue
		}
		ts, _ := time.Parse(time.RFC3339Nano, ev.CreatedAt)
		if ev.Model != "" {
			out.Model = ev.Model
		}
		switch ev.Type {
		case "USER_INPUT":
			if ev.Source != "" && ev.Source != "USER_EXPLICIT" {
				continue
			}
			txt, imgs := extractUserTextAndImages(ev.Content)
			if txt == "" && len(imgs) == 0 {
				continue
			}
			if !isUsefulPrompt(txt) && len(imgs) == 0 {
				continue
			}
			idx++
			out.Messages = append(out.Messages, ChatMessage{
				ID:        fmt.Sprintf("agy-u-%d-%d", ev.StepIndex, idx),
				Role:      "user",
				Text:      txt,
				Images:    imgs,
				Timestamp: ts,
			})
		case "PLANNER_RESPONSE":
			var tools []ChatToolCall
			if len(ev.ToolCalls) > 0 {
				var parsedCalls []struct {
					Name string `json:"name"`
					Args any    `json:"args"`
				}
				if json.Unmarshal(ev.ToolCalls, &parsedCalls) == nil {
					for _, tc := range parsedCalls {
						if tc.Name == "" {
							continue
						}
						tools = append(tools, ChatToolCall{
							Name:    tc.Name,
							Summary: summarizeToolArgs(tc.Name, tc.Args),
						})
					}
				}
			}
			txt := strings.TrimSpace(ev.Content)
			think := strings.TrimSpace(ev.Thinking)
			if txt == "" && think == "" && len(tools) == 0 {
				continue
			}
			idx++
			out.Messages = append(out.Messages, ChatMessage{
				ID:        fmt.Sprintf("agy-a-%d-%d", ev.StepIndex, idx),
				Role:      "assistant",
				Text:      txt,
				Thinking:  think,
				Tools:     tools,
				Model:     ev.Model,
				Timestamp: ts,
			})
		}
	}
}

func parseCodexChat(path string, out *ChatTranscript) {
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
	idx := 0
	lastUserText := ""
	callToMsgTool := make(map[string][2]int) // call_id -> [msgIdx, toolIdx]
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
				Item    *struct {
					Type    string `json:"type"`
					Kind    string `json:"kind"`
					Query   string `json:"query"`
					URL     string `json:"url"`
					Command any    `json:"command"`
					Path    string `json:"path"`
				} `json:"item"`
			}
			if json.Unmarshal(ev.Payload, &em) != nil {
				continue
			}
			if em.Type == "user_message" {
				txt, imgs := extractUserTextAndImages(em.Message)
				if (txt != "" && isUsefulPrompt(txt)) || len(imgs) > 0 {
					lastUserText = txt
					idx++
					out.Messages = append(out.Messages, ChatMessage{
						ID:        fmt.Sprintf("codex-u-%d", idx),
						Role:      "user",
						Text:      txt,
						Images:    imgs,
						Timestamp: ts,
					})
				}
			} else if em.Type == "item_completed" && em.Item != nil {
				name := strings.TrimSpace(em.Item.Type)
				switch name {
				case "", "AgentMessage", "Reasoning", "UserMessage", "ContextCompaction", "HookPrompt":
					continue
				case "Extension":
					if strings.TrimSpace(em.Item.Kind) != "" {
						name = strings.TrimSpace(em.Item.Kind)
					} else {
						continue
					}
				case "CommandExecution":
					name = "shell"
				}
				summary := stringifyCompact(em.Item.Command)
				if summary == "" {
					summary = strings.TrimSpace(em.Item.Query)
				}
				if summary == "" {
					summary = strings.TrimSpace(em.Item.URL)
				}
				if summary == "" {
					summary = strings.TrimSpace(em.Item.Path)
				}
				if summary == "" && strings.EqualFold(name, "Extension") {
					continue
				}
				idx++
				out.Messages = append(out.Messages, ChatMessage{
					ID:   fmt.Sprintf("codex-t-%d", idx),
					Role: "assistant",
					Tools: []ChatToolCall{{
						Name:    name,
						Summary: compactOneLine(summary, 96),
					}},
					Timestamp: ts,
				})
			}
		case "response_item":
			var ri struct {
				Type      string          `json:"type"`
				Role      string          `json:"role"`
				CallID    string          `json:"call_id"`
				Name      string          `json:"name"`
				Arguments string          `json:"arguments"`
				Input     string          `json:"input"`
				Output    json.RawMessage `json:"output"`
				Content   json.RawMessage `json:"content"`
				Summary   []struct {
					Text string `json:"text"`
				} `json:"summary"`
			}
			if json.Unmarshal(ev.Payload, &ri) != nil {
				continue
			}
			switch ri.Type {
			case "message":
				if ri.Role == "user" {
					rawTxt := extractMessageText(ri.Content)
					if isCodexSystemWrapper(rawTxt) {
						continue
					}
					txt, imgs := extractUserTextAndImages(rawTxt)
					if txt == lastUserText && len(imgs) == 0 {
						// Deduplicate when Codex emits both event_msg:user_message and response_item:message.
						continue
					}
					if (txt != "" && isUsefulPrompt(txt)) || len(imgs) > 0 {
						lastUserText = txt
						idx++
						out.Messages = append(out.Messages, ChatMessage{
							ID:        fmt.Sprintf("codex-ru-%d", idx),
							Role:      "user",
							Text:      txt,
							Images:    imgs,
							Timestamp: ts,
						})
					}
				} else if ri.Role == "assistant" {
					txt := extractCodexOutputText(ri.Content)
					if txt != "" {
						idx++
						out.Messages = append(out.Messages, ChatMessage{
							ID:        fmt.Sprintf("codex-a-%d", idx),
							Role:      "assistant",
							Text:      txt,
							Model:     out.Model,
							Timestamp: ts,
						})
					}
				}
			case "reasoning":
				var parts []string
				for _, s := range ri.Summary {
					if st := strings.TrimSpace(s.Text); st != "" {
						parts = append(parts, st)
					}
				}
				if len(parts) > 0 {
					idx++
					out.Messages = append(out.Messages, ChatMessage{
						ID:        fmt.Sprintf("codex-r-%d", idx),
						Role:      "assistant",
						Thinking:  strings.Join(parts, "\n"),
						Timestamp: ts,
					})
				}
			case "function_call", "custom_tool_call":
				if ri.Name != "" {
					rawArgStr := strings.TrimSpace(ri.Arguments)
					if rawArgStr == "" {
						rawArgStr = strings.TrimSpace(ri.Input)
					}
					var argObj any
					if rawArgStr != "" && json.Unmarshal([]byte(rawArgStr), &argObj) != nil {
						argObj = rawArgStr
					}
					idx++
					msgIdx := len(out.Messages)
					out.Messages = append(out.Messages, ChatMessage{
						ID:   fmt.Sprintf("codex-fc-%d", idx),
						Role: "assistant",
						Tools: []ChatToolCall{{
							Name:    ri.Name,
							Summary: summarizeToolArgs(ri.Name, argObj),
						}},
						Timestamp: ts,
					})
					if ri.CallID != "" {
						callToMsgTool[ri.CallID] = [2]int{msgIdx, 0}
					}
				}
			case "function_call_output", "custom_tool_call_output":
				if ri.CallID != "" {
					if pos, ok := callToMsgTool[ri.CallID]; ok && pos[0] < len(out.Messages) && pos[1] < len(out.Messages[pos[0]].Tools) {
						outTxt := strings.TrimSpace(extractMessageText(ri.Output))
						if len(outTxt) > 4000 {
							outTxt = outTxt[:4000] + "\n… [truncated]"
						}
						out.Messages[pos[0]].Tools[pos[1]].Output = outTxt
					}
				}
			}
		}
	}
}

func isCodexSystemWrapper(s string) bool {
	t := strings.TrimSpace(s)
	for _, prefix := range []string{
		"<environment_context>",
		"<permissions instructions>",
		"<collaboration_mode>",
		"<turn_aborted>",
		"# AGENTS.md instructions",
		"<INSTRUCTIONS>",
	} {
		if strings.HasPrefix(t, prefix) {
			return true
		}
	}
	return false
}

func extractCodexOutputText(raw json.RawMessage) string {
	if len(raw) == 0 {
		return ""
	}
	var blocks []struct {
		Type string `json:"type"`
		Text string `json:"text"`
	}
	if json.Unmarshal(raw, &blocks) == nil {
		var parts []string
		for _, b := range blocks {
			if (b.Type == "output_text" || b.Type == "text") && strings.TrimSpace(b.Text) != "" {
				parts = append(parts, strings.TrimSpace(b.Text))
			}
		}
		return strings.Join(parts, "\n\n")
	}
	return extractMessageText(raw)
}

func parseClaudeChat(path string, out *ChatTranscript) {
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
	idx := 0
	for sc.Scan() {
		var ev struct {
			Type      string `json:"type"`
			IsMeta    bool   `json:"isMeta"`
			Timestamp string `json:"timestamp"`
			Message   struct {
				Role    string          `json:"role"`
				Model   string          `json:"model"`
				Content json.RawMessage `json:"content"`
			} `json:"message"`
		}
		if json.Unmarshal(sc.Bytes(), &ev) != nil {
			continue
		}
		ts, _ := time.Parse(time.RFC3339Nano, ev.Timestamp)
		if ev.Type == "user" && !ev.IsMeta {
			rawTxt := extractMessageText(ev.Message.Content)
			txt, imgs := extractUserTextAndImages(rawTxt)
			if (txt == "" || !isUsefulPrompt(txt)) && len(imgs) == 0 {
				continue
			}
			idx++
			out.Messages = append(out.Messages, ChatMessage{
				ID:        fmt.Sprintf("claude-u-%d", idx),
				Role:      "user",
				Text:      txt,
				Images:    imgs,
				Timestamp: ts,
			})
		} else if ev.Type == "assistant" {
			if ev.Message.Model != "" && !strings.HasPrefix(ev.Message.Model, "<") {
				out.Model = ev.Message.Model
			}
			var blocks []struct {
				Type     string `json:"type"`
				Text     string `json:"text"`
				Thinking string `json:"thinking"`
				Name     string `json:"name"`
				Input    any    `json:"input"`
			}
			if json.Unmarshal(ev.Message.Content, &blocks) != nil {
				if txt := extractMessageText(ev.Message.Content); txt != "" {
					idx++
					out.Messages = append(out.Messages, ChatMessage{
						ID:        fmt.Sprintf("claude-a-%d", idx),
						Role:      "assistant",
						Text:      txt,
						Model:     out.Model,
						Timestamp: ts,
					})
				}
				continue
			}
			var texts []string
			var thinkings []string
			var tools []ChatToolCall
			for _, b := range blocks {
				switch b.Type {
				case "text":
					if t := strings.TrimSpace(b.Text); t != "" {
						texts = append(texts, t)
					}
				case "thinking":
					if t := strings.TrimSpace(b.Thinking); t != "" {
						thinkings = append(thinkings, t)
					}
				case "tool_use":
					if b.Name != "" {
						tools = append(tools, ChatToolCall{
							Name:    b.Name,
							Summary: summarizeToolArgs(b.Name, b.Input),
						})
					}
				}
			}
			if len(texts) == 0 && len(thinkings) == 0 && len(tools) == 0 {
				continue
			}
			idx++
			out.Messages = append(out.Messages, ChatMessage{
				ID:        fmt.Sprintf("claude-a-%d", idx),
				Role:      "assistant",
				Text:      strings.Join(texts, "\n\n"),
				Thinking:  strings.Join(thinkings, "\n\n"),
				Tools:     tools,
				Model:     out.Model,
				Timestamp: ts,
			})
		}
	}
}

// FindTranscriptFile is exported for diagnostics & testing.
func FindTranscriptFile(userHome, agent, workDir, sessionID string) string {
	switch strings.ToLower(strings.TrimSpace(agent)) {
	case "agy":
		return findAgyTranscriptPath(userHome, sessionID)
	case "codex":
		return findCodexRolloutPath(userHome, workDir, sessionID)
	case "claude":
		return findClaudeTranscriptPath(userHome, workDir, sessionID)
	default:
		return ""
	}
}

// CleanClipImagePath verifies that p is a clip-* image inside the given aio tmp dir.
func CleanClipImagePath(aioHome, p string) (string, bool) {
	if aioHome == "" || strings.TrimSpace(p) == "" {
		return "", false
	}
	tmpDir := filepath.Clean(filepath.Join(aioHome, "tmp"))
	cleaned := filepath.Clean(strings.TrimSpace(p))
	base := filepath.Base(cleaned)
	if filepath.Dir(cleaned) != tmpDir || !strings.HasPrefix(base, "clip-") {
		return "", false
	}
	return cleaned, true
}
