package agentproto

import (
	"encoding/json"
	"strings"
	"time"

	"github.com/loucongV/all-in-one/internal/protocol"
)

// EventType enumerates every structured event emitted by native CLI protocol drivers.
type EventType string

// TurnIncomplete means the CLI ended without confirming completion. The
// conversation can be resumed, but no success-only action may follow.
const TurnIncomplete = "incomplete"

const (
	EventSessionInit      EventType = "session_init"
	EventUserMessage      EventType = "user_message"
	EventTurnStart        EventType = "turn_start"
	EventTextDelta        EventType = "text_delta"
	EventThinkingDelta    EventType = "thinking_delta"
	EventToolUse          EventType = "tool_use"
	EventToolOutputDelta  EventType = "tool_output_delta"
	EventToolResult       EventType = "tool_result"
	EventQuestion         EventType = "question"
	EventApprovalRequest  EventType = "approval_request"
	EventApprovalResolved EventType = "approval_resolved"
	EventUsage            EventType = "usage"
	EventTurnComplete     EventType = "turn_complete"
	EventStatus           EventType = "status"
	EventError            EventType = "error"
)

// Usage captures token consumption and current context-window occupancy telemetry.
type Usage struct {
	InputTokens    int64 `json:"input_tokens,omitempty"`
	OutputTokens   int64 `json:"output_tokens,omitempty"`
	CachedTokens   int64 `json:"cached_tokens,omitempty"`
	ThinkingTokens int64 `json:"thinking_tokens,omitempty"`
	TotalTokens    int64 `json:"total_tokens,omitempty"`
	ContextTokens  int64 `json:"context_tokens,omitempty"`
	ContextWindow  int64 `json:"context_window,omitempty"`
}

// Event is a single normalized, persisted structured event in a run's timeline.
type Event struct {
	Seq               int64                    `json:"seq"`
	RunID             string                   `json:"run_id"`
	TurnID            string                   `json:"turn_id,omitempty"`
	ItemID            string                   `json:"item_id,omitempty"`
	Type              EventType                `json:"type"`
	Timestamp         time.Time                `json:"timestamp"`
	Agent             string                   `json:"agent,omitempty"`
	ExternalSessionID string                   `json:"external_session_id,omitempty"`
	Model             string                   `json:"model,omitempty"`
	Text              string                   `json:"text,omitempty"`
	Images            []string                 `json:"images,omitempty"`
	ToolName          string                   `json:"tool_name,omitempty"`
	ToolSummary       string                   `json:"tool_summary,omitempty"`
	ToolInput         json.RawMessage          `json:"tool_input,omitempty"`
	ToolOutput        string                   `json:"tool_output,omitempty"`
	IsError           bool                     `json:"is_error,omitempty"`
	DurationMs        int64                    `json:"duration_ms,omitempty"`
	Questions         []protocol.InputQuestion `json:"questions,omitempty"`
	NonBlocking       bool                     `json:"nonblocking,omitempty"`
	ApprovalID        string                   `json:"approval_id,omitempty"`
	ApprovalKind      string                   `json:"approval_kind,omitempty"`
	ApprovalDetail    string                   `json:"approval_detail,omitempty"`
	ApprovalDecision  string                   `json:"approval_decision,omitempty"`
	Status            string                   `json:"status,omitempty"`
	Usage             *Usage                   `json:"usage,omitempty"`
	Error             string                   `json:"error,omitempty"`
}

// PendingApproval represents an unanswered interactive approval prompt from a driver.
type PendingApproval struct {
	Questions   []protocol.InputQuestion `json:"questions,omitempty"`
	NonBlocking bool                     `json:"nonblocking,omitempty"`
	ID          string                   `json:"id"`
	RunID       string                   `json:"run_id"`
	TurnID      string                   `json:"turn_id,omitempty"`
	ItemID      string                   `json:"item_id,omitempty"`
	Kind        string                   `json:"kind"` // command | file_change | permissions | user_input
	Title       string                   `json:"title"`
	Detail      string                   `json:"detail,omitempty"`
	CreatedAt   time.Time                `json:"created_at"`
}

// summarizeToolParams extracts a concise 1-line human-readable summary from raw tool arguments.
func summarizeToolParams(raw json.RawMessage) string {
	if len(raw) == 0 {
		return ""
	}
	var m map[string]any
	if err := json.Unmarshal(raw, &m); err != nil {
		return compactOneLine(strings.Trim(string(raw), `"`), 110)
	}
	for _, key := range []string{
		"toolSummary", "Description", "CommandLine", "command", "cmd",
		"Path", "path", "file_path", "TargetFile", "AbsolutePath",
		"Query", "query", "pattern", "SearchPath", "url", "Url",
	} {
		if v, ok := m[key]; ok {
			if s := compactAny(v); s != "" {
				return compactOneLine(s, 110)
			}
		}
	}
	for k, v := range m {
		if s := compactAny(v); s != "" {
			return compactOneLine(k+": "+s, 110)
		}
	}
	return ""
}

func compactAny(v any) string {
	switch x := v.(type) {
	case string:
		return strings.TrimSpace(x)
	case []any:
		var parts []string
		for _, item := range x {
			if s, ok := item.(string); ok && strings.TrimSpace(s) != "" {
				parts = append(parts, strings.TrimSpace(s))
			}
		}
		return strings.Join(parts, " ")
	default:
		return ""
	}
}

func compactOneLine(s string, maxRunes int) string {
	s = strings.TrimSpace(strings.ReplaceAll(strings.ReplaceAll(s, "\r\n", " "), "\n", " "))
	for strings.Contains(s, "  ") {
		s = strings.ReplaceAll(s, "  ", " ")
	}
	runes := []rune(s)
	if len(runes) <= maxRunes {
		return s
	}
	return strings.TrimSpace(string(runes[:maxRunes])) + "…"
}
