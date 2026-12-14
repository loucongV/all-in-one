package agentproto

import (
	"context"
	"fmt"
	"strings"

	"github.com/loucongV/all-in-one/internal/protocol"
)

// LaunchConfig defines the static/initial parameters for opening a structured protocol session.
type LaunchConfig struct {
	RunID        string
	Agent        string
	Binary       string
	WorkDir      string
	Env          []string
	Model        string
	PermMode     protocol.PermMode
	SessionID    string // optional existing native conversation/thread ID to resume
	TaskID       string
	TaskDir      string
	ArtifactsDir string
}

// TurnOptions defines a single user message or mid-turn steering payload.
type TurnOptions struct {
	Prompt   string
	Images   []string
	PermMode protocol.PermMode
	Model    string
	Effort   string
}

// ApprovalResponse answers a driver-issued approval prompt.
type ApprovalResponse struct {
	Answers    map[string]string
	ApprovalID string
	Decision   string // "accept" | "acceptForSession" | "decline"
}

// EventSink receives normalized events emitted by a structured Session.
type EventSink func(Event)

// Session is an active structured protocol session for a single agent run.
type Session interface {
	SendTurn(ctx context.Context, opts TurnOptions) error
	Interrupt(ctx context.Context) error
	RespondApproval(ctx context.Context, resp ApprovalResponse) error
	UpdateConfig(permMode protocol.PermMode, model string)
	ExternalSessionID() string
	IsBusy() bool
	Close() error
}

// CompactableSession is optionally implemented by drivers that support native server-side
// context compaction (e.g., Codex app-server's thread/compact/start RPC).
type CompactableSession interface {
	Compact(ctx context.Context) error
}

// Driver creates structured protocol Sessions for one specific Agent CLI (e.g. agy, codex).
type Driver interface {
	Name() string
	Open(cfg LaunchConfig, emit EventSink) (Session, error)
}

// SupportsAgent reports whether the given agent name has a native structured protocol driver.
func SupportsAgent(agent string) bool {
	switch strings.ToLower(strings.TrimSpace(agent)) {
	case "agy", "codex":
		return true
	default:
		return false
	}
}

// DefaultDrivers returns the built-in native structured protocol drivers (agy + codex).
func DefaultDrivers() map[string]Driver {
	return map[string]Driver{
		"agy":   &AgyDriver{},
		"codex": &CodexDriver{},
	}
}

func formatUnsupportedDriverErr(agent string) error {
	return fmt.Errorf("agent %q does not support structured native protocol yet", agent)
}
