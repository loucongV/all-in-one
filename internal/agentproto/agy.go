package agentproto

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"strings"
	"sync"
	"syscall"
	"time"

	"github.com/loucongV/all-in-one/internal/protocol"
)

// AgyDriver implements Driver using Antigravity's native `--output-format stream-json` NDJSON protocol.
// Each turn runs `agy --output-format stream-json [--conversation <id>] -p <prompt>`, which keeps
// conversation state natively in agy's store, allows instant mid-session permission/model switches,
// survives daemon reloads cleanly, and enables zero-conflict handoff to native PTY (`agy --conversation <id>`).
type AgyDriver struct{}

func (d *AgyDriver) Name() string { return "agy" }

func (d *AgyDriver) Open(cfg LaunchConfig, emit EventSink) (Session, error) {
	bin := strings.TrimSpace(cfg.Binary)
	if bin == "" {
		bin = "agy"
	}
	cfg.Binary = bin
	return &agySession{
		cfg:       cfg,
		emit:      emit,
		sessionID: strings.TrimSpace(cfg.SessionID),
		permMode:  cfg.PermMode,
		model:     strings.TrimSpace(cfg.Model),
	}, nil
}

type agySession struct {
	mu        sync.Mutex
	cfg       LaunchConfig
	emit      EventSink
	sessionID string
	permMode  protocol.PermMode
	model     string

	busy       bool
	closed     bool
	turnSeq    int64
	activeCmd  *exec.Cmd
	cancelTurn context.CancelFunc
}

func (s *agySession) ExternalSessionID() string {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.sessionID
}

func (s *agySession) IsBusy() bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.busy
}

func (s *agySession) UpdateConfig(permMode protocol.PermMode, model string) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if permMode != "" {
		s.permMode = permMode
	}
	s.model = strings.TrimSpace(model)
}

func (s *agySession) RespondApproval(_ context.Context, _ ApprovalResponse) error {
	return errors.New("agy stream-json mode does not use interactive approval callbacks")
}

func (s *agySession) SendTurn(_ context.Context, opts TurnOptions) error {
	prompt := strings.TrimSpace(opts.Prompt)
	if prompt == "" && len(opts.Images) == 0 {
		return errors.New("prompt cannot be empty")
	}

	s.mu.Lock()
	if s.closed {
		s.mu.Unlock()
		return errors.New("session is closed")
	}
	if s.busy {
		s.mu.Unlock()
		return errors.New("agent is currently running a turn; please wait or stop the active turn first")
	}
	if opts.PermMode != "" {
		s.permMode = opts.PermMode
	}
	if strings.TrimSpace(opts.Model) != "" {
		s.model = strings.TrimSpace(opts.Model)
	}
	s.busy = true
	s.turnSeq++
	turnID := fmt.Sprintf("turn-%d-%d", s.turnSeq, time.Now().UnixMilli())
	sessionID := s.sessionID
	permMode := s.permMode
	model := s.model
	cfg := s.cfg
	turnCtx, cancel := context.WithCancel(context.Background())
	s.cancelTurn = cancel
	s.mu.Unlock()

	// Format final prompt sent to agy, appending local image paths cleanly when attached.
	effectivePrompt := prompt
	if len(opts.Images) > 0 {
		var imgLines []string
		for _, img := range opts.Images {
			if p := strings.TrimSpace(img); p != "" {
				imgLines = append(imgLines, p)
			}
		}
		if len(imgLines) > 0 {
			if effectivePrompt != "" {
				effectivePrompt += "\n\nAttached image(s):\n" + strings.Join(imgLines, "\n")
			} else {
				effectivePrompt = "Please inspect the attached image(s):\n" + strings.Join(imgLines, "\n")
			}
		}
	}

	s.emit(Event{
		RunID:     cfg.RunID,
		TurnID:    turnID,
		Type:      EventUserMessage,
		Timestamp: time.Now(),
		Agent:     "agy",
		Text:      prompt,
		Images:    opts.Images,
	})
	s.emit(Event{
		RunID:     cfg.RunID,
		TurnID:    turnID,
		Type:      EventTurnStart,
		Timestamp: time.Now(),
		Agent:     "agy",
		Model:     model,
	})

	args := buildAgyStreamArgs(sessionID, model, permMode, effectivePrompt)
	cmd := exec.CommandContext(turnCtx, cfg.Binary, args...)
	cmd.Dir = cfg.WorkDir
	cmd.Env = mergeProcessEnv(os.Environ(), cfg.Env)
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		s.finishTurnWithError(turnID, cancel, fmt.Errorf("agy stdout pipe: %w", err))
		return err
	}
	var stderrBuf bytes.Buffer
	cmd.Stderr = &stderrBuf

	if err := cmd.Start(); err != nil {
		s.finishTurnWithError(turnID, cancel, fmt.Errorf("start agy: %w", err))
		return err
	}

	s.mu.Lock()
	s.activeCmd = cmd
	s.mu.Unlock()

	go s.streamTurn(turnCtx, cancel, cmd, stdout, &stderrBuf, turnID)
	return nil
}

func buildAgyStreamArgs(sessionID, model string, permMode protocol.PermMode, prompt string) []string {
	args := []string{"--output-format", "stream-json"}
	if sessionID != "" {
		args = append(args, "--conversation", sessionID)
	}
	if model != "" {
		args = append(args, "--model", model)
	}
	switch permMode {
	case protocol.PermYolo:
		args = append(args, "--dangerously-skip-permissions")
	case protocol.PermPlan:
		args = append(args, "--mode", "plan")
	case protocol.PermAuto, protocol.PermDefault, "":
		// Print mode has no interactive TUI confirmation widget; --mode auto executes autonomously.
		args = append(args, "--mode", "auto")
	}
	args = append(args, "-p", prompt)
	return args
}

func (s *agySession) streamTurn(
	turnCtx context.Context,
	cancel context.CancelFunc,
	cmd *exec.Cmd,
	stdout io.ReadCloser,
	stderrBuf *bytes.Buffer,
	turnID string,
) {
	startedAt := time.Now()
	defer cancel()

	reader := bufio.NewReaderSize(stdout, 64*1024)
	var accText strings.Builder
	var completion *Event
	gotError := false
	var lastUsage *Usage

	for {
		lineBytes, err := reader.ReadBytes('\n')
		if len(lineBytes) > 0 {
			line := bytes.TrimSpace(lineBytes)
			if len(line) > 0 {
				res := s.handleAgyLine(line, turnID, &accText, &lastUsage)
				if res.completion != nil {
					completion = res.completion
				}
				if res.gotError {
					gotError = true
				}
			}
		}
		if err != nil {
			if !errors.Is(err, io.EOF) && turnCtx.Err() == nil {
				s.emit(Event{
					RunID:     s.cfg.RunID,
					TurnID:    turnID,
					Type:      EventError,
					Timestamp: time.Now(),
					Agent:     "agy",
					Error:     err.Error(),
				})
				gotError = true
			}
			break
		}
	}

	waitErr := cmd.Wait()
	// The CLI can emit "result" before it exits. Only publish completion when
	// the conversation is actually free to accept the next queued prompt.
	s.mu.Lock()
	if s.activeCmd == cmd {
		s.activeCmd, s.cancelTurn, s.busy = nil, nil, false
	}
	s.mu.Unlock()
	if completion != nil && turnCtx.Err() == nil {
		s.emit(*completion)
		return
	}
	if turnCtx.Err() != nil {
		s.emit(Event{
			RunID:      s.cfg.RunID,
			TurnID:     turnID,
			Type:       EventTurnComplete,
			Timestamp:  time.Now(),
			Agent:      "agy",
			Status:     "interrupted",
			Text:       strings.TrimSpace(accText.String()),
			DurationMs: time.Since(startedAt).Milliseconds(),
			Usage:      lastUsage,
		})
		return
	}
	if waitErr != nil && !gotError {
		errMsg := strings.TrimSpace(stderrBuf.String())
		if errMsg == "" {
			errMsg = waitErr.Error()
		}
		s.emit(Event{
			RunID:     s.cfg.RunID,
			TurnID:    turnID,
			Type:      EventError,
			Timestamp: time.Now(),
			Agent:     "agy",
			Error:     errMsg,
		})
		gotError = true
	}
	status := "success"
	if gotError {
		status = "error"
	}
	s.emit(Event{
		RunID:      s.cfg.RunID,
		TurnID:     turnID,
		Type:       EventTurnComplete,
		Timestamp:  time.Now(),
		Agent:      "agy",
		Status:     status,
		Text:       strings.TrimSpace(accText.String()),
		DurationMs: time.Since(startedAt).Milliseconds(),
		Usage:      lastUsage,
	})
}

type agyLineOutcome struct {
	completion *Event
	gotError   bool
}

type agyWireUsage struct {
	InputTokens     int64 `json:"input_tokens"`
	OutputTokens    int64 `json:"output_tokens"`
	ThinkingTokens  int64 `json:"thinking_tokens"`
	CacheReadTokens int64 `json:"cache_read_tokens"`
	TotalTokens     int64 `json:"total_tokens"`
}

func (u *agyWireUsage) toUsage() *Usage {
	if u == nil {
		return nil
	}
	if u.InputTokens == 0 && u.OutputTokens == 0 && u.TotalTokens == 0 && u.CacheReadTokens == 0 && u.ThinkingTokens == 0 {
		return nil
	}
	ctxTokens := u.InputTokens + u.OutputTokens
	if ctxTokens <= 0 {
		ctxTokens = u.TotalTokens
	}
	return &Usage{
		InputTokens:    u.InputTokens,
		OutputTokens:   u.OutputTokens,
		CachedTokens:   u.CacheReadTokens,
		ThinkingTokens: u.ThinkingTokens,
		TotalTokens:    u.TotalTokens,
		ContextTokens:  ctxTokens,
	}
}

type agyWireEnvelope struct {
	Event          string `json:"event"`
	ConversationID string `json:"conversation_id"`
	Init           *struct {
		Cwd            string `json:"cwd"`
		Model          string `json:"model"`
		PermissionMode string `json:"permission_mode"`
	} `json:"init"`
	StepUpdate *struct {
		ConversationID  string        `json:"conversation_id"`
		StepIndex       int           `json:"step_index"`
		State           string        `json:"state"`
		StepType        string        `json:"step_type"`
		TextDelta       string        `json:"text_delta"`
		ThinkingDelta   string        `json:"thinking_delta"`
		Thinking        string        `json:"thinking"`
		ToolName        string        `json:"tool_name"`
		DurationSeconds float64       `json:"duration_seconds"`
		Error           string        `json:"error"`
		Usage           *agyWireUsage `json:"usage"`
		ToolInfo        *struct {
			Name       string          `json:"name"`
			Parameters json.RawMessage `json:"parameters"`
			Output     string          `json:"output"`
			Error      string          `json:"error"`
		} `json:"tool_info"`
	} `json:"step_update"`
	Result *struct {
		ConversationID  string        `json:"conversation_id"`
		Status          string        `json:"status"`
		Response        string        `json:"response"`
		Error           string        `json:"error"`
		DurationSeconds float64       `json:"duration_seconds"`
		NumTurns        int           `json:"num_turns"`
		Usage           *agyWireUsage `json:"usage"`
	} `json:"result"`
}

func (s *agySession) handleAgyLine(line []byte, turnID string, accText *strings.Builder, lastUsage **Usage) agyLineOutcome {
	var env agyWireEnvelope
	if err := json.Unmarshal(line, &env); err != nil {
		return agyLineOutcome{}
	}
	now := time.Now()
	runID := s.cfg.RunID

	convID := strings.TrimSpace(env.ConversationID)
	if convID == "" && env.StepUpdate != nil {
		convID = strings.TrimSpace(env.StepUpdate.ConversationID)
	}
	if convID == "" && env.Result != nil {
		convID = strings.TrimSpace(env.Result.ConversationID)
	}
	if convID != "" {
		s.mu.Lock()
		changed := s.sessionID != convID
		s.sessionID = convID
		s.mu.Unlock()
		if changed || env.Event == "init" {
			model := ""
			if env.Init != nil {
				model = env.Init.Model
			}
			s.emit(Event{
				RunID:             runID,
				TurnID:            turnID,
				Type:              EventSessionInit,
				Timestamp:         now,
				Agent:             "agy",
				ExternalSessionID: convID,
				Model:             model,
			})
		}
	}

	switch env.Event {
	case "step_update":
		su := env.StepUpdate
		if su == nil {
			return agyLineOutcome{}
		}
		itemID := fmt.Sprintf("step-%d", su.StepIndex)
		switch su.StepType {
		case "agent_response", "planner_response":
			think := su.ThinkingDelta
			if think == "" {
				think = su.Thinking
			}
			if think != "" {
				s.emit(Event{
					RunID:     runID,
					TurnID:    turnID,
					ItemID:    itemID,
					Type:      EventThinkingDelta,
					Timestamp: now,
					Agent:     "agy",
					Text:      think,
				})
			}
			if su.TextDelta != "" {
				accText.WriteString(su.TextDelta)
				s.emit(Event{
					RunID:     runID,
					TurnID:    turnID,
					ItemID:    itemID,
					Type:      EventTextDelta,
					Timestamp: now,
					Agent:     "agy",
					Text:      su.TextDelta,
				})
			}
			if u := su.Usage.toUsage(); u != nil {
				*lastUsage = u
				s.emit(Event{
					RunID:     runID,
					TurnID:    turnID,
					ItemID:    itemID,
					Type:      EventUsage,
					Timestamp: now,
					Agent:     "agy",
					Usage:     u,
				})
			}
		case "tool":
			toolName := su.ToolName
			var params json.RawMessage
			var output string
			var toolErr string
			if su.ToolInfo != nil {
				if toolName == "" {
					toolName = su.ToolInfo.Name
				}
				params = su.ToolInfo.Parameters
				output = su.ToolInfo.Output
				toolErr = su.ToolInfo.Error
			}
			if toolName == "" {
				toolName = "tool"
			}
			stateUpper := strings.ToUpper(strings.TrimSpace(su.State))
			if stateUpper == "ACTIVE" || stateUpper == "RUNNING" || stateUpper == "PENDING" {
				s.emit(Event{
					RunID:       runID,
					TurnID:      turnID,
					ItemID:      itemID,
					Type:        EventToolUse,
					Timestamp:   now,
					Agent:       "agy",
					ToolName:    toolName,
					ToolSummary: summarizeToolParams(params),
					ToolInput:   params,
				})
			} else if stateUpper == "DONE" || stateUpper == "ERROR" || stateUpper == "FAILED" {
				isErr := stateUpper == "ERROR" || stateUpper == "FAILED" || toolErr != "" || su.Error != ""
				if output == "" && toolErr != "" {
					output = toolErr
				}
				if output == "" && su.Error != "" {
					output = su.Error
				}
				s.emit(Event{
					RunID:       runID,
					TurnID:      turnID,
					ItemID:      itemID,
					Type:        EventToolResult,
					Timestamp:   now,
					Agent:       "agy",
					ToolName:    toolName,
					ToolSummary: summarizeToolParams(params),
					ToolOutput:  truncateToolOutput(output, 16000),
					IsError:     isErr,
					DurationMs:  int64(su.DurationSeconds * 1000),
				})
			}
		}
	case "result":
		res := env.Result
		if res == nil {
			return agyLineOutcome{gotError: true}
		}
		if u := res.Usage.toUsage(); u != nil {
			*lastUsage = u
			s.emit(Event{
				RunID:     runID,
				TurnID:    turnID,
				Type:      EventUsage,
				Timestamp: now,
				Agent:     "agy",
				Usage:     u,
			})
		}
		isErr := strings.EqualFold(res.Status, "ERROR") || strings.TrimSpace(res.Error) != ""
		if isErr {
			errMsg := strings.TrimSpace(res.Error)
			if errMsg == "" {
				errMsg = "agy returned status " + res.Status
			}
			s.emit(Event{
				RunID:     runID,
				TurnID:    turnID,
				Type:      EventError,
				Timestamp: now,
				Agent:     "agy",
				Error:     errMsg,
			})
		}
		finalText := strings.TrimSpace(accText.String())
		if finalText == "" && strings.TrimSpace(res.Response) != "" {
			finalText = strings.TrimSpace(res.Response)
			s.emit(Event{
				RunID:     runID,
				TurnID:    turnID,
				ItemID:    "result-final",
				Type:      EventTextDelta,
				Timestamp: now,
				Agent:     "agy",
				Text:      res.Response,
			})
		}
		status := "success"
		if isErr {
			status = "error"
		}
		durMs := int64(res.DurationSeconds * 1000)
		if durMs < 0 || durMs > int64(time.Hour/time.Millisecond) {
			durMs = 0
		}
		return agyLineOutcome{gotError: isErr, completion: &Event{
			RunID:             runID,
			TurnID:            turnID,
			Type:              EventTurnComplete,
			Timestamp:         now,
			Agent:             "agy",
			ExternalSessionID: convID,
			Status:            status,
			Text:              finalText,
			Error:             strings.TrimSpace(res.Error),
			DurationMs:        durMs,
			Usage:             *lastUsage,
		}}
	}
	return agyLineOutcome{}
}

func (s *agySession) finishTurnWithError(turnID string, cancel context.CancelFunc, err error) {
	cancel()
	s.mu.Lock()
	s.busy = false
	s.cancelTurn = nil
	s.activeCmd = nil
	s.mu.Unlock()
	now := time.Now()
	s.emit(Event{
		RunID:     s.cfg.RunID,
		TurnID:    turnID,
		Type:      EventError,
		Timestamp: now,
		Agent:     "agy",
		Error:     err.Error(),
	})
	s.emit(Event{
		RunID:     s.cfg.RunID,
		TurnID:    turnID,
		Type:      EventTurnComplete,
		Timestamp: now,
		Agent:     "agy",
		Status:    "error",
		Error:     err.Error(),
	})
}

func (s *agySession) Interrupt(_ context.Context) error {
	s.mu.Lock()
	cmd := s.activeCmd
	cancel := s.cancelTurn
	s.mu.Unlock()

	if cmd != nil && cmd.Process != nil {
		_ = cmd.Process.Signal(syscall.SIGINT)
		go func(p *os.Process) {
			time.Sleep(1500 * time.Millisecond)
			_ = p.Kill()
		}(cmd.Process)
	}
	if cancel != nil {
		cancel()
	}
	return nil
}

func (s *agySession) Close() error {
	s.mu.Lock()
	s.closed = true
	s.mu.Unlock()
	return s.Interrupt(context.Background())
}

func mergeProcessEnv(base []string, overrides []string) []string {
	if len(overrides) == 0 {
		return base
	}
	idx := make(map[string]int, len(base))
	out := make([]string, 0, len(base)+len(overrides))
	for _, kv := range base {
		k, _, ok := strings.Cut(kv, "=")
		if ok {
			idx[k] = len(out)
		}
		out = append(out, kv)
	}
	for _, kv := range overrides {
		k, _, ok := strings.Cut(kv, "=")
		if !ok {
			continue
		}
		if pos, exists := idx[k]; exists {
			out[pos] = kv
		} else {
			idx[k] = len(out)
			out = append(out, kv)
		}
	}
	return out
}

func truncateToolOutput(s string, maxBytes int) string {
	if maxBytes <= 0 || len(s) <= maxBytes {
		return s
	}
	half := maxBytes / 2
	return s[:half] + "\n... [output truncated] ...\n" + s[len(s)-half:]
}
