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
	"sync/atomic"
	"time"

	"github.com/loucongV/all-in-one/internal/protocol"
)

// CodexDriver implements Driver using Codex's official `codex app-server --listen stdio://` JSON-RPC 2.0 protocol.
// It provides live streaming token/thinking/command-output deltas, mid-turn steering (`turn/steer`),
// interactive approval cards (`requestApproval`), exact thread persistence (`thread/resume`),
// and clean handoff to native PTY (`codex --no-alt-screen resume <thread_id>`).
type CodexDriver struct{}

func (d *CodexDriver) Name() string { return "codex" }

func (d *CodexDriver) Open(cfg LaunchConfig, emit EventSink) (Session, error) {
	bin := strings.TrimSpace(cfg.Binary)
	if bin == "" {
		bin = "codex"
	}
	cfg.Binary = bin
	return &codexSession{
		cfg:              cfg,
		emit:             emit,
		threadID:         strings.TrimSpace(cfg.SessionID),
		permMode:         cfg.PermMode,
		model:            strings.TrimSpace(cfg.Model),
		pendingRPC:       make(map[int64]chan rpcResult),
		pendingApprovals: make(map[string]codexPendingApproval),
		streamedItems:    make(map[string]bool),
		completedTurns:   make(map[string]bool),
	}, nil
}

type rpcResult struct {
	Result json.RawMessage
	Err    error
}

type codexPendingApproval struct {
	Permissions json.RawMessage
	AutoAllowed bool
	Published   bool
	Questions   []protocol.InputQuestion
	Responding  bool
	ReqID       json.RawMessage
	Method      string
	TurnID      string
	ItemID      string
}

type codexSession struct {
	mu       sync.Mutex
	writeMu  sync.Mutex
	cfg      LaunchConfig
	emit     EventSink
	threadID string
	permMode protocol.PermMode
	model    string

	cmd            *exec.Cmd
	stdin          io.WriteCloser
	procAlive      bool
	threadModel    string
	threadEffort   string
	lastTurnModel  string
	lastTurnEffort string
	threadReady    bool
	closed         bool
	busy           bool
	activeTurnID   string
	turnStartedAt  time.Time
	turnText       strings.Builder
	lastTextItem   string
	questionItems  map[string]bool // async item ID -> question already emitted
	lastUsage      *Usage

	nextID           atomic.Int64
	pendingRPC       map[int64]chan rpcResult
	pendingApprovals map[string]codexPendingApproval
	streamedItems    map[string]bool
	completedTurns   map[string]bool
}

func (s *codexSession) ExternalSessionID() string {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.threadID
}

func (s *codexSession) IsBusy() bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.busy
}

func (s *codexSession) UpdateConfig(permMode protocol.PermMode, model string) {
	s.mu.Lock()
	if permMode != "" {
		s.permMode = permMode
	}
	s.model = strings.TrimSpace(model)
	var pending []string
	if s.permMode == protocol.PermYolo {
		for id, req := range s.pendingApprovals {
			if req.AutoAllowed && req.Published && !req.Responding {
				pending = append(pending, id)
			}
		}
	}
	s.mu.Unlock()
	for _, id := range pending {
		_ = s.respondApproval(ApprovalResponse{ApprovalID: id, Decision: "accept"}, true)
	}
}

func codexPolicyForPerm(perm protocol.PermMode) (approvalPolicy string, sandbox string) {
	switch perm {
	case protocol.PermYolo:
		return "never", "danger-full-access"
	case protocol.PermPlan:
		return "untrusted", "read-only"
	case protocol.PermAuto, protocol.PermDefault, "":
		return "on-request", "workspace-write"
	default:
		return "on-request", "workspace-write"
	}
}

func (s *codexSession) ensureReady(ctx context.Context) error {
	s.mu.Lock()
	if s.closed {
		s.mu.Unlock()
		return errors.New("codex session is closed")
	}
	if s.procAlive && s.threadReady && s.threadID != "" {
		s.mu.Unlock()
		return nil
	}
	needSpawn := !s.procAlive
	cfg := s.cfg
	s.mu.Unlock()

	if needSpawn {
		if err := s.spawnProcess(cfg); err != nil {
			return err
		}
		initCtx, cancel := context.WithTimeout(ctx, 20*time.Second)
		defer cancel()
		if _, err := s.callRPC(initCtx, "initialize", map[string]any{
			"clientInfo": map[string]any{
				"name":    "aio",
				"title":   "All-in-One Workspace",
				"version": "0.1.0",
			},
		}); err != nil {
			_ = s.killProcess()
			return fmt.Errorf("codex initialize: %w", err)
		}
		if err := s.sendNotification("initialized", nil); err != nil {
			_ = s.killProcess()
			return fmt.Errorf("codex initialized notify: %w", err)
		}
	}

	s.mu.Lock()
	existingThread := s.threadID
	permMode := s.permMode
	model := s.model
	cwd := s.cfg.WorkDir
	alreadyReady := s.threadReady && existingThread != ""
	s.mu.Unlock()
	if alreadyReady {
		return nil
	}

	approvalPolicy, sandbox := codexPolicyForPerm(permMode)
	threadCtx, cancel := context.WithTimeout(ctx, 25*time.Second)
	defer cancel()

	var raw json.RawMessage
	var err error
	if existingThread != "" {
		params := map[string]any{
			"threadId":       existingThread,
			"cwd":            cwd,
			"approvalPolicy": approvalPolicy,
			"sandbox":        sandbox,
		}
		raw, err = s.callRPC(threadCtx, "thread/resume", params)
		if err != nil {
			// If the saved thread no longer exists on disk, transparently start a fresh thread.
			existingThread = ""
		}
	}
	if existingThread == "" {
		params := map[string]any{
			"cwd":            cwd,
			"approvalPolicy": approvalPolicy,
			"sandbox":        sandbox,
		}
		raw, err = s.callRPC(threadCtx, "thread/start", params)
		if err != nil {
			return fmt.Errorf("codex thread/start: %w", err)
		}
	}

	var resp struct {
		Model           string
		ReasoningEffort string
		Thread          struct {
			ID string `json:"id"`
		} `json:"thread"`
	}
	if err := json.Unmarshal(raw, &resp); err != nil || strings.TrimSpace(resp.Thread.ID) == "" {
		return fmt.Errorf("codex thread init missing thread.id")
	}

	s.mu.Lock()
	s.threadID = resp.Thread.ID
	s.threadReady = true
	s.threadModel, s.threadEffort = resp.Model, resp.ReasoningEffort
	s.mu.Unlock()

	s.emit(Event{
		RunID:             s.cfg.RunID,
		Type:              EventSessionInit,
		Timestamp:         time.Now(),
		Agent:             "codex",
		ExternalSessionID: resp.Thread.ID,
		Model:             model,
	})
	return nil
}

func (s *codexSession) spawnProcess(cfg LaunchConfig) error {
	cmd := exec.Command(cfg.Binary, "app-server", "-c", `model_reasoning_summary="detailed"`, "--listen", "stdio://")
	cmd.Dir = cfg.WorkDir
	cmd.Env = mergeProcessEnv(os.Environ(), cfg.Env)
	stdin, err := cmd.StdinPipe()
	if err != nil {
		return fmt.Errorf("codex app-server stdin: %w", err)
	}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		return fmt.Errorf("codex app-server stdout: %w", err)
	}
	var stderrBuf bytes.Buffer
	cmd.Stderr = &stderrBuf

	if err := cmd.Start(); err != nil {
		return fmt.Errorf("start codex app-server: %w", err)
	}

	s.mu.Lock()
	s.cmd = cmd
	s.stdin = stdin
	s.procAlive = true
	s.threadReady = false
	s.mu.Unlock()

	go s.readLoop(cmd, stdout, &stderrBuf)
	return nil
}

func (s *codexSession) killProcess() error {
	s.mu.Lock()
	cmd := s.cmd
	stdin := s.stdin
	s.procAlive = false
	s.threadReady = false
	s.cmd = nil
	s.stdin = nil
	s.mu.Unlock()

	if stdin != nil {
		_ = stdin.Close()
	}
	if cmd != nil && cmd.Process != nil {
		_ = cmd.Process.Kill()
	}
	return nil
}

func (s *codexSession) writeJSONLine(v any) error {
	data, err := json.Marshal(v)
	if err != nil {
		return err
	}
	data = append(data, '\n')
	s.writeMu.Lock()
	defer s.writeMu.Unlock()
	s.mu.Lock()
	stdin := s.stdin
	alive := s.procAlive
	s.mu.Unlock()
	if !alive || stdin == nil {
		return errors.New("codex app-server process is not running")
	}
	_, err = stdin.Write(data)
	return err
}

func (s *codexSession) sendNotification(method string, params any) error {
	payload := map[string]any{
		"jsonrpc": "2.0",
		"method":  method,
	}
	if params != nil {
		payload["params"] = params
	}
	return s.writeJSONLine(payload)
}

func (s *codexSession) callRPC(ctx context.Context, method string, params any) (json.RawMessage, error) {
	id := s.nextID.Add(1)
	ch := make(chan rpcResult, 1)
	s.mu.Lock()
	s.pendingRPC[id] = ch
	s.mu.Unlock()

	req := map[string]any{
		"jsonrpc": "2.0",
		"id":      id,
		"method":  method,
		"params":  params,
	}
	if err := s.writeJSONLine(req); err != nil {
		s.mu.Lock()
		delete(s.pendingRPC, id)
		s.mu.Unlock()
		return nil, err
	}

	select {
	case res := <-ch:
		return res.Result, res.Err
	case <-ctx.Done():
		s.mu.Lock()
		delete(s.pendingRPC, id)
		s.mu.Unlock()
		return nil, ctx.Err()
	}
}

func (s *codexSession) SendTurn(ctx context.Context, opts TurnOptions) error {
	prompt := strings.TrimSpace(opts.Prompt)
	if prompt == "" && len(opts.Images) == 0 {
		return errors.New("prompt cannot be empty")
	}

	s.mu.Lock()
	if opts.PermMode != "" {
		s.permMode = opts.PermMode
	}
	if strings.TrimSpace(opts.Model) != "" {
		s.model = strings.TrimSpace(opts.Model)
	}
	s.mu.Unlock()

	if err := s.ensureReady(ctx); err != nil {
		return err
	}

	input := make([]map[string]any, 0, 1+len(opts.Images))
	if prompt != "" {
		input = append(input, map[string]any{
			"type": "text",
			"text": prompt,
		})
	}
	for _, img := range opts.Images {
		if p := strings.TrimSpace(img); p != "" {
			input = append(input, map[string]any{
				"type": "localImage",
				"path": p,
			})
		}
	}

	s.mu.Lock()
	threadID := s.threadID
	activeTurn := s.activeTurnID
	isBusy := s.busy
	permMode := s.permMode
	model := s.model
	s.mu.Unlock()

	s.emit(Event{
		RunID:     s.cfg.RunID,
		TurnID:    activeTurn,
		Type:      EventUserMessage,
		Timestamp: time.Now(),
		Agent:     "codex",
		Text:      prompt,
		Images:    opts.Images,
	})

	rpcCtx, cancel := context.WithTimeout(ctx, 20*time.Second)
	defer cancel()

	// Native mid-turn steering when Codex is already executing a turn!
	if isBusy && activeTurn != "" {
		_, err := s.callRPC(rpcCtx, "turn/steer", map[string]any{
			"threadId":       threadID,
			"expectedTurnId": activeTurn,
			"input":          input,
		})
		if err == nil {
			return nil
		}
		// Never replay an ambiguous transport failure as a second turn.
		s.mu.Lock()
		completed := !s.busy && s.activeTurnID == ""
		s.mu.Unlock()
		if !completed || rpcCtx.Err() != nil {
			return fmt.Errorf("codex 插话失败: %w", err)
		}
	}

	approvalPolicy, _ := codexPolicyForPerm(permMode)
	// turn/start inherits the previous turn's sandbox unless explicitly reset.
	sandbox := "workspaceWrite"
	if permMode == protocol.PermPlan {
		sandbox = "readOnly"
	}
	if permMode == protocol.PermYolo {
		sandbox = "dangerFullAccess"
	}
	params := map[string]any{
		"sandboxPolicy":  map[string]string{"type": sandbox},
		"threadId":       threadID,
		"input":          input,
		"approvalPolicy": approvalPolicy,
		"summary":        "detailed",
	}
	// App-server carries turn overrides forward. Restore the native thread settings
	// when a member switches back to the CLI default.
	s.mu.Lock()
	baselineModel, baselineEffort := s.threadModel, s.threadEffort
	resetModel, resetEffort := s.lastTurnModel != "", s.lastTurnEffort != ""
	s.mu.Unlock()
	target := model
	if target == "" {
		target = baselineModel
	}
	if model != "" || (resetModel && target != "") {
		params["model"] = target
	}
	effort := opts.Effort
	if effort == "" && resetEffort {
		effort = baselineEffort
		if effort == "" && target != "" {
			// An unset thread effort delegates to this model's published default.
			var err error
			effort, err = s.defaultModelEffort(rpcCtx, target)
			if err != nil {
				return err
			}
		}
	}
	if effort != "" {
		params["effort"] = effort
	}

	raw, err := s.callRPC(rpcCtx, "turn/start", params)
	if err != nil {
		s.emit(Event{
			RunID:     s.cfg.RunID,
			Type:      EventError,
			Timestamp: time.Now(),
			Agent:     "codex",
			Error:     err.Error(),
		})
		return err
	}
	var resp struct {
		Turn struct {
			ID string `json:"id"`
		} `json:"turn"`
	}
	_ = json.Unmarshal(raw, &resp)

	s.mu.Lock()
	s.lastTurnModel, s.lastTurnEffort = model, opts.Effort
	// turn/started and even turn/completed can beat this RPC response.
	// Don't erase streamed output or mark an already finished turn busy again.
	if !s.completedTurns[resp.Turn.ID] && !s.busy {
		s.busy = true
		s.activeTurnID = resp.Turn.ID
		s.turnStartedAt = time.Now()
		s.resetTurnTextLocked()
	}
	s.mu.Unlock()
	return nil
}

func (s *codexSession) defaultModelEffort(ctx context.Context, model string) (string, error) {
	params := map[string]any{"includeHidden": true}
	for {
		raw, err := s.callRPC(ctx, "model/list", params)
		if err != nil {
			return "", err
		}
		var page struct {
			Data       []struct{ ID, Model, DefaultReasoningEffort string }
			NextCursor string
		}
		if err := json.Unmarshal(raw, &page); err != nil {
			return "", err
		}
		for _, entry := range page.Data {
			if entry.ID == model || entry.Model == model {
				return entry.DefaultReasoningEffort, nil
			}
		}
		if page.NextCursor == "" || page.NextCursor == params["cursor"] {
			return "", nil
		}
		params["cursor"] = page.NextCursor
	}
}

func (s *codexSession) Compact(ctx context.Context) error {
	if err := s.ensureReady(ctx); err != nil {
		return err
	}
	s.mu.Lock()
	threadID := s.threadID
	isBusy := s.busy
	s.mu.Unlock()
	if isBusy {
		return errors.New("当前正在回复中，请等待完成或停止后再压缩上下文")
	}
	if threadID == "" {
		return errors.New("当前尚未建立对话线程，无需压缩")
	}
	rpcCtx, cancel := context.WithTimeout(ctx, 45*time.Second)
	defer cancel()
	if _, err := s.callRPC(rpcCtx, "thread/compact/start", map[string]any{
		"threadId": threadID,
	}); err != nil {
		return fmt.Errorf("codex thread/compact/start: %w", err)
	}
	s.emit(Event{
		RunID:     s.cfg.RunID,
		Type:      EventStatus,
		Timestamp: time.Now(),
		Agent:     "codex",
		Status:    "compacted",
	})
	return nil
}

func (s *codexSession) Interrupt(ctx context.Context) error {
	s.mu.Lock()
	threadID := s.threadID
	turnID := s.activeTurnID
	alive := s.procAlive
	s.mu.Unlock()
	if !alive || threadID == "" || turnID == "" {
		return nil
	}
	rpcCtx, cancel := context.WithTimeout(ctx, 8*time.Second)
	defer cancel()
	_, err := s.callRPC(rpcCtx, "turn/interrupt", map[string]any{
		"threadId": threadID,
		"turnId":   turnID,
	})
	return err
}

func (s *codexSession) RespondApproval(_ context.Context, resp ApprovalResponse) error {
	return s.respondApproval(resp, false)
}

func (s *codexSession) respondApproval(resp ApprovalResponse, automatic bool) error {
	id := strings.TrimSpace(resp.ApprovalID)
	decision := strings.TrimSpace(resp.Decision)
	if id == "" {
		return errors.New("approval_id is required")
	}
	s.mu.Lock()
	pending, ok := s.pendingApprovals[id]
	if !ok || pending.Responding {
		s.mu.Unlock()
		return fmt.Errorf("approval request %q not found or already resolved", id)
	}
	if automatic && (s.permMode != protocol.PermYolo || !pending.AutoAllowed) {
		s.mu.Unlock()
		return errors.New("automatic approval disabled")
	}
	input := pending.Method == "item/tool/requestUserInput"
	if input {
		if decision != "" || !protocol.ValidAnswers(pending.Questions, resp.Answers) {
			s.mu.Unlock()
			return errors.New("请回答所有问题")
		}
	} else if resp.Answers != nil || (decision != "accept" && decision != "acceptForSession" && decision != "decline" && decision != "cancel") {
		s.mu.Unlock()
		return errors.New("invalid approval decision")
	}
	pending.Responding = true
	s.pendingApprovals[id] = pending
	s.mu.Unlock()

	var resultObj any
	switch pending.Method {
	case "item/tool/requestUserInput":
		answers := make(map[string]map[string][]string, len(pending.Questions))
		for _, q := range pending.Questions {
			answers[q.ID] = map[string][]string{"answers": {resp.Answers[q.ID]}}
		}
		resultObj = map[string]any{"answers": answers}
		decision = "answered"
	case "item/permissions/requestApproval":
		// PermissionsRequestApprovalResponse expects { permissions: ..., scope: "turn"|"session" } or decline.
		if decision == "decline" || decision == "cancel" {
			resultObj = map[string]any{"permissions": map[string]any{}, "scope": "turn"}
		} else {
			scope := "turn"
			if decision == "acceptForSession" {
				scope = "session"
			}
			resultObj = map[string]any{"permissions": pending.Permissions, "scope": scope}
		}
	default:
		// CommandExecutionRequestApprovalResponse & FileChangeRequestApprovalResponse
		resultObj = map[string]any{"decision": decision}
	}

	err := s.writeJSONLine(map[string]any{
		"jsonrpc": "2.0",
		"id":      pending.ReqID,
		"result":  resultObj,
	})
	s.mu.Lock()
	_, stillPending := s.pendingApprovals[id]
	if stillPending {
		if err != nil {
			pending.Responding = false
			s.pendingApprovals[id] = pending
		} else {
			delete(s.pendingApprovals, id)
		}
	}
	s.mu.Unlock()
	if err != nil || !stillPending {
		return err
	}
	// Never include user input, especially secrets, in the event log.
	s.emit(Event{
		RunID:            s.cfg.RunID,
		TurnID:           pending.TurnID,
		ItemID:           pending.ItemID,
		Type:             EventApprovalResolved,
		Timestamp:        time.Now(),
		Agent:            "codex",
		ApprovalID:       id,
		ApprovalDecision: decision,
	})
	return nil
}

func (s *codexSession) Close() error {
	s.mu.Lock()
	s.closed = true
	s.mu.Unlock()
	return s.killProcess()
}

func (s *codexSession) readLoop(cmd *exec.Cmd, stdout io.ReadCloser, stderrBuf *bytes.Buffer) {
	reader := bufio.NewReaderSize(stdout, 64*1024)
	for {
		lineBytes, err := reader.ReadBytes('\n')
		if len(lineBytes) > 0 {
			line := bytes.TrimSpace(lineBytes)
			if len(line) > 0 {
				s.handleJSONRPCMessage(line)
			}
		}
		if err != nil {
			break
		}
	}
	waitErr := cmd.Wait()

	s.mu.Lock()
	wasBusy := s.busy
	activeTurn := s.activeTurnID
	wasClosed := s.closed
	text := strings.TrimSpace(s.turnText.String())
	startedAt := s.turnStartedAt
	s.procAlive = false
	s.threadReady = false
	s.busy = false
	s.activeTurnID = ""
	clear(s.pendingApprovals)
	for id, ch := range s.pendingRPC {
		ch <- rpcResult{Err: errors.New("codex app-server exited")}
		delete(s.pendingRPC, id)
	}
	s.mu.Unlock()

	if wasBusy && !wasClosed {
		errMsg := strings.TrimSpace(stderrBuf.String())
		if errMsg == "" && waitErr != nil {
			errMsg = waitErr.Error()
		}
		if errMsg != "" {
			s.emit(Event{
				RunID:     s.cfg.RunID,
				TurnID:    activeTurn,
				Type:      EventError,
				Timestamp: time.Now(),
				Agent:     "codex",
				Error:     errMsg,
			})
		}
		s.emit(Event{
			RunID:      s.cfg.RunID,
			TurnID:     activeTurn,
			Type:       EventTurnComplete,
			Timestamp:  time.Now(),
			Agent:      "codex",
			Status:     "error",
			Text:       text,
			Error:      errMsg,
			DurationMs: time.Since(startedAt).Milliseconds(),
		})
	}
}

type codexRPCEnvelope struct {
	ID     json.RawMessage `json:"id,omitempty"`
	Method string          `json:"method,omitempty"`
	Params json.RawMessage `json:"params,omitempty"`
	Result json.RawMessage `json:"result,omitempty"`
	Error  *struct {
		Code    int    `json:"code"`
		Message string `json:"message"`
	} `json:"error,omitempty"`
}

func (s *codexSession) handleJSONRPCMessage(line []byte) {
	var msg codexRPCEnvelope
	if err := json.Unmarshal(line, &msg); err != nil {
		return
	}

	// 1. Response to one of our outgoing client RPC requests
	if msg.Method == "" && len(msg.ID) > 0 {
		var numID int64
		if json.Unmarshal(msg.ID, &numID) == nil {
			s.mu.Lock()
			ch, ok := s.pendingRPC[numID]
			if ok {
				delete(s.pendingRPC, numID)
			}
			s.mu.Unlock()
			if ok {
				if msg.Error != nil {
					ch <- rpcResult{Err: fmt.Errorf("codex rpc error (%d): %s", msg.Error.Code, msg.Error.Message)}
				} else {
					ch <- rpcResult{Result: msg.Result}
				}
			}
		}
		return
	}

	// 2. Server-initiated request (interactive approval prompt)
	if msg.Method != "" && len(msg.ID) > 0 {
		s.handleServerRequest(msg)
		return
	}

	// 3. Server notification
	if msg.Method != "" {
		s.handleNotification(msg.Method, msg.Params)
	}
}

func (s *codexSession) handleServerRequest(msg codexRPCEnvelope) {
	now := time.Now()
	approvalID := fmt.Sprintf("appr-%d", now.UnixNano())
	var turnID, itemID, kind, detail string
	var questions []protocol.InputQuestion
	var nonBlocking bool
	autoAllowed := false
	var permissions json.RawMessage

	switch msg.Method {
	case "item/tool/requestUserInput":
		var p struct {
			TurnID     string                   `json:"turnId"`
			ItemID     string                   `json:"itemId"`
			IsBlocking *bool                    `json:"isBlocking"`
			Questions  []protocol.InputQuestion `json:"questions"`
		}
		if json.Unmarshal(msg.Params, &p) != nil || !protocol.ValidQuestions(p.Questions) {
			_ = s.writeJSONLine(map[string]any{
				"jsonrpc": "2.0", "id": msg.ID,
				"error": map[string]any{"code": -32602, "message": "invalid questions"},
			})
			return
		}
		kind, turnID, itemID, questions = "user_input", p.TurnID, p.ItemID, p.Questions
		nonBlocking = p.IsBlocking != nil && !*p.IsBlocking
	case "item/commandExecution/requestApproval":
		kind = "command"
		var p struct {
			TurnID             string            `json:"turnId"`
			ItemID             string            `json:"itemId"`
			AvailableDecisions []json.RawMessage `json:"availableDecisions"`
			Command            string            `json:"command"`
			Cwd                string            `json:"cwd"`
			Reason             string            `json:"reason"`
		}
		if err := json.Unmarshal(msg.Params, &p); err != nil || p.TurnID == "" {
			_ = s.writeJSONLine(map[string]any{"id": msg.ID, "error": map[string]any{"code": -32602, "message": "invalid tool approval"}})
			return
		}
		turnID = p.TurnID
		itemID = p.ItemID
		// Respect an app-server decision list that excludes unconditional acceptance.
		autoAllowed = p.AvailableDecisions == nil
		for _, d := range p.AvailableDecisions {
			if string(d) == `"accept"` {
				autoAllowed = true
			}
		}
		detail = strings.TrimSpace(p.Command)
		if p.Reason != "" {
			if detail != "" {
				detail += "\n"
			}
			detail += p.Reason
		}
	case "item/fileChange/requestApproval":
		autoAllowed = true
		kind = "file_change"
		var p struct {
			TurnID    string `json:"turnId"`
			ItemID    string `json:"itemId"`
			GrantRoot string `json:"grantRoot"`
			Reason    string `json:"reason"`
		}
		if err := json.Unmarshal(msg.Params, &p); err != nil || p.TurnID == "" {
			_ = s.writeJSONLine(map[string]any{"id": msg.ID, "error": map[string]any{"code": -32602, "message": "invalid tool approval"}})
			return
		}
		turnID = p.TurnID
		itemID = p.ItemID
		detail = strings.TrimSpace(p.Reason)
		if detail == "" && p.GrantRoot != "" {
			detail = "Allow editing files under " + p.GrantRoot
		}
	case "item/permissions/requestApproval":
		kind = "permissions"
		var p struct {
			Permissions json.RawMessage `json:"permissions"`
			TurnID      string          `json:"turnId"`
			ItemID      string          `json:"itemId"`
			Cwd         string          `json:"cwd"`
			Reason      string          `json:"reason"`
		}
		if json.Unmarshal(msg.Params, &p) != nil || len(p.Permissions) == 0 || p.Permissions[0] != '{' {
			_ = s.writeJSONLine(map[string]any{"id": msg.ID, "error": map[string]any{"code": -32602, "message": "invalid permissions"}})
			return
		}
		permissions = p.Permissions
		autoAllowed = true
		turnID = p.TurnID
		itemID = p.ItemID
		detail = strings.TrimSpace(p.Reason)
		if detail == "" {
			detail = "Additional workspace permissions requested"
		}
	default:
		// Gracefully respond with error for unsupported server requests so codex doesn't hang.
		var rawID any
		_ = json.Unmarshal(msg.ID, &rawID)
		_ = s.writeJSONLine(map[string]any{
			"jsonrpc": "2.0",
			"id":      rawID,
			"error": map[string]any{
				"code":    -32601,
				"message": "unsupported request method: " + msg.Method,
			},
		})
		return
	}

	s.mu.Lock()
	s.pendingApprovals[approvalID] = codexPendingApproval{
		AutoAllowed: autoAllowed,
		Permissions: permissions,
		ReqID:       append(json.RawMessage(nil), msg.ID...),
		Questions:   questions,
		Method:      msg.Method,
		TurnID:      turnID,
		ItemID:      itemID,
	}
	auto := autoAllowed && s.permMode == protocol.PermYolo
	s.mu.Unlock()
	reply := ApprovalResponse{ApprovalID: approvalID, Decision: "accept"}
	if auto && s.respondApproval(reply, true) == nil {
		return
	}

	s.emit(Event{
		RunID:          s.cfg.RunID,
		TurnID:         turnID,
		ItemID:         itemID,
		Type:           EventApprovalRequest,
		Timestamp:      now,
		Agent:          "codex",
		ApprovalID:     approvalID,
		ApprovalKind:   kind,
		ApprovalDetail: detail,
		Questions:      questions, NonBlocking: nonBlocking,
	})
	// A mode change can race publication. Resolve only after the card exists.
	s.mu.Lock()
	req, exists := s.pendingApprovals[approvalID]
	if exists {
		req.Published = true
		s.pendingApprovals[approvalID] = req
	}
	retry := exists && !auto && autoAllowed && s.permMode == protocol.PermYolo
	s.mu.Unlock()
	if retry {
		_ = s.respondApproval(reply, true)
	}
}

func (s *codexSession) handleNotification(method string, params json.RawMessage) {
	now := time.Now()
	runID := s.cfg.RunID

	switch method {
	case "serverRequest/resolved":
		var p struct {
			RequestID json.RawMessage `json:"requestId"`
		}
		if json.Unmarshal(params, &p) != nil || len(p.RequestID) == 0 {
			return
		}
		s.mu.Lock()
		for id, req := range s.pendingApprovals {
			if bytes.Equal(p.RequestID, req.ReqID) {
				delete(s.pendingApprovals, id)
				s.mu.Unlock()
				s.emit(Event{RunID: runID, Type: EventApprovalResolved, TurnID: req.TurnID, ItemID: req.ItemID,
					Agent: "codex", Timestamp: now, ApprovalID: id, ApprovalDecision: "resolved"})
				return
			}
		}
		s.mu.Unlock()
	case "turn/started":
		var p struct {
			ThreadID string `json:"threadId"`
			Turn     struct {
				ID string `json:"id"`
			} `json:"turn"`
		}
		if json.Unmarshal(params, &p) != nil {
			return
		}
		s.mu.Lock()
		s.busy = true
		if p.Turn.ID != "" {
			s.activeTurnID = p.Turn.ID
		}
		s.turnStartedAt = now
		s.resetTurnTextLocked()
		model := s.model
		s.mu.Unlock()

		s.emit(Event{
			RunID:     runID,
			TurnID:    p.Turn.ID,
			Type:      EventTurnStart,
			Timestamp: now,
			Agent:     "codex",
			Model:     model,
		})

	case "item/agentMessage/delta":
		var p struct {
			TurnID string `json:"turnId"`
			ItemID string `json:"itemId"`
			Delta  string `json:"delta"`
		}
		if json.Unmarshal(params, &p) != nil || p.Delta == "" {
			return
		}
		s.mu.Lock()
		if _, question := s.questionItems[p.ItemID]; question {
			s.mu.Unlock()
			return
		}
		s.streamedItems[p.ItemID] = true
		p.Delta = s.appendAgentTextLocked(p.ItemID, p.Delta)
		s.mu.Unlock()
		s.emit(Event{
			RunID:     runID,
			TurnID:    p.TurnID,
			ItemID:    p.ItemID,
			Type:      EventTextDelta,
			Timestamp: now,
			Agent:     "codex",
			Text:      p.Delta,
		})

	case "item/reasoning/summaryPartAdded":
		var p struct {
			TurnID       string `json:"turnId"`
			ItemID       string `json:"itemId"`
			SummaryIndex int64  `json:"summaryIndex"`
		}
		if json.Unmarshal(params, &p) != nil || p.SummaryIndex <= 0 {
			return
		}
		s.mu.Lock()
		hadPrev := s.streamedItems[p.ItemID]
		s.mu.Unlock()
		if hadPrev {
			s.emit(Event{
				RunID:     runID,
				TurnID:    p.TurnID,
				ItemID:    p.ItemID,
				Type:      EventThinkingDelta,
				Timestamp: now,
				Agent:     "codex",
				Text:      "\n\n",
			})
		}

	case "item/reasoning/summaryTextDelta", "item/reasoning/textDelta", "item/plan/delta":
		var p struct {
			TurnID string `json:"turnId"`
			ItemID string `json:"itemId"`
			Delta  string `json:"delta"`
		}
		if json.Unmarshal(params, &p) != nil || p.Delta == "" {
			return
		}
		s.mu.Lock()
		s.streamedItems[p.ItemID] = true
		s.mu.Unlock()
		s.emit(Event{
			RunID:     runID,
			TurnID:    p.TurnID,
			ItemID:    p.ItemID,
			Type:      EventThinkingDelta,
			Timestamp: now,
			Agent:     "codex",
			Text:      p.Delta,
		})

	case "item/commandExecution/outputDelta", "item/fileChange/outputDelta":
		var p struct {
			TurnID string `json:"turnId"`
			ItemID string `json:"itemId"`
			Delta  string `json:"delta"`
		}
		if json.Unmarshal(params, &p) != nil || p.Delta == "" {
			return
		}
		s.emit(Event{
			RunID:     runID,
			TurnID:    p.TurnID,
			ItemID:    p.ItemID,
			Type:      EventToolOutputDelta,
			Timestamp: now,
			Agent:     "codex",
			Text:      p.Delta,
		})

	case "item/started":
		var p struct {
			TurnID string          `json:"turnId"`
			Item   json.RawMessage `json:"item"`
		}
		if json.Unmarshal(params, &p) != nil {
			return
		}
		s.handleCodexItemStarted(p.TurnID, p.Item, now)

	case "item/completed":
		var p struct {
			TurnID string          `json:"turnId"`
			Item   json.RawMessage `json:"item"`
		}
		if json.Unmarshal(params, &p) != nil {
			return
		}
		s.handleCodexItemCompleted(p.TurnID, p.Item, now)

	case "thread/compacted":
		s.emit(Event{
			RunID:     runID,
			Type:      EventStatus,
			Timestamp: now,
			Agent:     "codex",
			Status:    "compacted",
		})

	case "thread/tokenUsage/updated":
		var p struct {
			TurnID     string `json:"turnId"`
			TokenUsage struct {
				ModelContextWindow int64 `json:"modelContextWindow"`
				Last               struct {
					TotalTokens           int64 `json:"totalTokens"`
					InputTokens           int64 `json:"inputTokens"`
					CachedInputTokens     int64 `json:"cachedInputTokens"`
					OutputTokens          int64 `json:"outputTokens"`
					ReasoningOutputTokens int64 `json:"reasoningOutputTokens"`
				} `json:"last"`
				Total struct {
					TotalTokens           int64 `json:"totalTokens"`
					InputTokens           int64 `json:"inputTokens"`
					CachedInputTokens     int64 `json:"cachedInputTokens"`
					OutputTokens          int64 `json:"outputTokens"`
					ReasoningOutputTokens int64 `json:"reasoningOutputTokens"`
				} `json:"total"`
			} `json:"tokenUsage"`
		}
		if json.Unmarshal(params, &p) != nil {
			return
		}
		// Keep BOTH:
		// - `ContextTokens`: from `last` (actual live context-window occupancy for % & auto-compaction)
		// - `TotalTokens` / `InputTokens` / `OutputTokens` / `CachedTokens`: from `total` (cumulative session usage)
		ctxTokens := p.TokenUsage.Last.TotalTokens
		if ctxTokens <= 0 {
			ctxTokens = p.TokenUsage.Last.InputTokens + p.TokenUsage.Last.OutputTokens
		}
		tot := p.TokenUsage.Total
		if tot.TotalTokens == 0 && tot.InputTokens == 0 {
			tot = p.TokenUsage.Last
		}
		u := &Usage{
			InputTokens:    tot.InputTokens,
			OutputTokens:   tot.OutputTokens,
			CachedTokens:   tot.CachedInputTokens,
			ThinkingTokens: tot.ReasoningOutputTokens,
			TotalTokens:    tot.TotalTokens,
			ContextTokens:  ctxTokens,
			ContextWindow:  p.TokenUsage.ModelContextWindow,
		}
		s.mu.Lock()
		s.lastUsage = u
		s.mu.Unlock()
		s.emit(Event{
			RunID:     runID,
			TurnID:    p.TurnID,
			Type:      EventUsage,
			Timestamp: now,
			Agent:     "codex",
			Usage:     u,
		})

	case "turn/completed":
		var p struct {
			ThreadID string `json:"threadId"`
			Turn     struct {
				ID         string `json:"id"`
				Status     string `json:"status"`
				DurationMs int64  `json:"durationMs"`
				Error      *struct {
					Message string `json:"message"`
				} `json:"error"`
			} `json:"turn"`
		}
		if json.Unmarshal(params, &p) != nil {
			return
		}
		errMsg := ""
		if p.Turn.Error != nil {
			errMsg = strings.TrimSpace(p.Turn.Error.Message)
		}
		s.completeCodexTurn(p.Turn.ID, p.Turn.Status, errMsg, p.Turn.DurationMs, now)

	case "thread/status/changed":
		var p struct {
			ThreadID string `json:"threadId"`
			Status   struct {
				Type string `json:"type"`
			} `json:"status"`
		}
		if json.Unmarshal(params, &p) != nil {
			return
		}
		if p.Status.Type == "idle" {
			s.mu.Lock()
			busy := s.busy
			turnID := s.activeTurnID
			s.mu.Unlock()
			if busy && turnID != "" {
				s.completeCodexTurn(turnID, "completed", "", 0, now)
			}
		}

	case "error":
		var p struct {
			TurnID    string `json:"turnId"`
			WillRetry bool   `json:"willRetry"`
			Error     struct {
				Message string `json:"message"`
			} `json:"error"`
		}
		if json.Unmarshal(params, &p) != nil {
			return
		}
		if !p.WillRetry && strings.TrimSpace(p.Error.Message) != "" {
			s.emit(Event{
				RunID:     runID,
				TurnID:    p.TurnID,
				Type:      EventError,
				Timestamp: now,
				Agent:     "codex",
				Error:     p.Error.Message,
			})
		}
	}
}

func (s *codexSession) completeCodexTurn(turnID, status, errMsg string, durationMs int64, now time.Time) {
	s.mu.Lock()
	if turnID == "" {
		turnID = s.activeTurnID
	}
	if turnID != "" && s.completedTurns[turnID] {
		s.mu.Unlock()
		return
	}
	if turnID != "" {
		s.completedTurns[turnID] = true
	}
	for id, request := range s.pendingApprovals {
		if request.TurnID == "" || request.TurnID == turnID {
			delete(s.pendingApprovals, id)
		}
	}
	text := strings.TrimSpace(s.turnText.String())
	if durationMs <= 0 && !s.turnStartedAt.IsZero() {
		durationMs = time.Since(s.turnStartedAt).Milliseconds()
	}
	usage := s.lastUsage
	threadID := s.threadID
	s.busy = false
	if s.activeTurnID == turnID {
		s.activeTurnID = ""
	}
	s.mu.Unlock()

	normStatus := "success"
	switch strings.ToLower(strings.TrimSpace(status)) {
	case "failed", "error":
		normStatus = "error"
	case "interrupted", "cancelled":
		normStatus = "interrupted"
	}

	s.emit(Event{
		RunID:             s.cfg.RunID,
		TurnID:            turnID,
		Type:              EventTurnComplete,
		Timestamp:         now,
		Agent:             "codex",
		ExternalSessionID: threadID,
		Status:            normStatus,
		Text:              text,
		Error:             errMsg,
		DurationMs:        durationMs,
		Usage:             usage,
	})
}

func (s *codexSession) resetTurnTextLocked() {
	s.turnText.Reset()
	s.lastTextItem = ""
	clear(s.streamedItems)
	clear(s.questionItems)
}

// Deltas within an item are contiguous. Separate commentary and final messages.
func (s *codexSession) appendAgentTextLocked(itemID, delta string) string {
	if s.lastTextItem != "" && itemID != "" && s.lastTextItem != itemID {
		delta = "\n\n" + delta
	}
	s.lastTextItem = itemID
	s.turnText.WriteString(delta)
	return delta
}

func (s *codexSession) handleCodexItemStarted(turnID string, raw json.RawMessage, now time.Time) {
	var base struct {
		Delivery  string          `json:"delivery"`
		Questions []asyncQuestion `json:"questions"`
		ID        string          `json:"id"`
		Type      string          `json:"type"`
		Command   string          `json:"command"`
		Server    string          `json:"server"`
		Tool      string          `json:"tool"`
		Query     string          `json:"query"`
		Path      string          `json:"path"`
		Args      json.RawMessage `json:"arguments"`
		Changes   []struct {
			Path string `json:"path"`
			Kind string `json:"kind"`
		} `json:"changes"`
	}
	if json.Unmarshal(raw, &base) != nil {
		return
	}
	runID := s.cfg.RunID
	switch base.Type {
	case "agentMessage":
		if len(base.Questions) > 0 {
			s.emitQuestions(turnID, base.ID, base.Questions, now)
		} else if base.Delivery == "async" {
			// Some versions send the structured options only on item/completed.
			// Defer the fallback text until we know whether this is a question.
			s.mu.Lock()
			if s.questionItems == nil {
				s.questionItems = make(map[string]bool)
			}
			if !s.questionItems[base.ID] {
				s.questionItems[base.ID] = false
			}
			s.mu.Unlock()
		}
	case "commandExecution":
		s.emit(Event{
			RunID:       runID,
			TurnID:      turnID,
			ItemID:      base.ID,
			Type:        EventToolUse,
			Timestamp:   now,
			Agent:       "codex",
			ToolName:    "shell",
			ToolSummary: compactOneLine(base.Command, 110),
		})
	case "fileChange":
		var paths []string
		for _, c := range base.Changes {
			if c.Path != "" {
				paths = append(paths, c.Path)
			}
		}
		summary := strings.Join(paths, ", ")
		if summary == "" {
			summary = "Edit workspace files"
		}
		s.emit(Event{
			RunID:       runID,
			TurnID:      turnID,
			ItemID:      base.ID,
			Type:        EventToolUse,
			Timestamp:   now,
			Agent:       "codex",
			ToolName:    "file_change",
			ToolSummary: compactOneLine(summary, 110),
		})
	case "mcpToolCall":
		name := base.Tool
		if base.Server != "" && name != "" {
			name = base.Server + "." + name
		}
		if name == "" {
			name = "mcp_tool"
		}
		s.emit(Event{
			RunID:       runID,
			TurnID:      turnID,
			ItemID:      base.ID,
			Type:        EventToolUse,
			Timestamp:   now,
			Agent:       "codex",
			ToolName:    name,
			ToolSummary: summarizeToolParams(base.Args),
			ToolInput:   base.Args,
		})
	case "dynamicToolCall":
		name := base.Tool
		if name == "" {
			name = "tool"
		}
		s.emit(Event{
			RunID:       runID,
			TurnID:      turnID,
			ItemID:      base.ID,
			Type:        EventToolUse,
			Timestamp:   now,
			Agent:       "codex",
			ToolName:    name,
			ToolSummary: summarizeToolParams(base.Args),
			ToolInput:   base.Args,
		})
	case "webSearch":
		s.emit(Event{
			RunID:       runID,
			TurnID:      turnID,
			ItemID:      base.ID,
			Type:        EventToolUse,
			Timestamp:   now,
			Agent:       "codex",
			ToolName:    "web_search",
			ToolSummary: compactOneLine(base.Query, 110),
		})
	case "imageView":
		s.emit(Event{
			RunID:       runID,
			TurnID:      turnID,
			ItemID:      base.ID,
			Type:        EventToolUse,
			Timestamp:   now,
			Agent:       "codex",
			ToolName:    "image_view",
			ToolSummary: compactOneLine(base.Path, 110),
		})
	}
}

// Async questions are notifications. There is no JSON-RPC request to resolve.
type asyncQuestion struct {
	Title   string   `json:"title"`
	Options []string `json:"options"`
}

func (s *codexSession) emitQuestions(turnID, itemID string, raw []asyncQuestion, now time.Time) bool {
	questions := make([]protocol.InputQuestion, 0, len(raw))
	for i, q := range raw {
		question := protocol.InputQuestion{ID: fmt.Sprintf("q%d", i), Question: q.Title, IsOther: true}
		for _, label := range q.Options {
			if strings.TrimSpace(label) != "" {
				question.Options = append(question.Options, protocol.InputOption{Label: label})
			}
		}
		questions = append(questions, question)
	}
	if !protocol.ValidQuestions(questions) {
		return false
	}
	s.mu.Lock()
	if s.questionItems == nil {
		s.questionItems = make(map[string]bool)
	}
	alreadySent := s.questionItems[itemID]
	s.questionItems[itemID] = true
	s.mu.Unlock()
	if !alreadySent {
		s.emit(Event{Type: EventQuestion, RunID: s.cfg.RunID, Agent: "codex", Timestamp: now,
			TurnID: turnID, ItemID: itemID, Questions: questions, NonBlocking: true})
	}
	return true
}

func (s *codexSession) handleCodexItemCompleted(turnID string, raw json.RawMessage, now time.Time) {
	var item struct {
		Questions        []asyncQuestion `json:"questions"`
		ID               string          `json:"id"`
		Type             string          `json:"type"`
		Text             string          `json:"text"`
		Command          string          `json:"command"`
		AggregatedOutput string          `json:"aggregatedOutput"`
		ExitCode         *int            `json:"exitCode"`
		DurationMs       int64           `json:"durationMs"`
		Status           string          `json:"status"`
		Server           string          `json:"server"`
		Tool             string          `json:"tool"`
		Query            string          `json:"query"`
		Summary          []string        `json:"summary"`
		Result           json.RawMessage `json:"result"`
		Error            json.RawMessage `json:"error"`
		Changes          []struct {
			Path string `json:"path"`
			Kind string `json:"kind"`
			Diff string `json:"diff"`
		} `json:"changes"`
	}
	if json.Unmarshal(raw, &item) != nil {
		return
	}
	runID := s.cfg.RunID

	switch item.Type {
	case "agentMessage":
		if len(item.Questions) > 0 && s.emitQuestions(turnID, item.ID, item.Questions, now) {
			return
		}
		s.mu.Lock()
		alreadyStreamed := s.streamedItems[item.ID] || s.questionItems[item.ID]
		if !alreadyStreamed && item.Text != "" {
			item.Text = s.appendAgentTextLocked(item.ID, item.Text)
		}
		s.mu.Unlock()
		if !alreadyStreamed && item.Text != "" {
			s.emit(Event{
				RunID:     runID,
				TurnID:    turnID,
				ItemID:    item.ID,
				Type:      EventTextDelta,
				Timestamp: now,
				Agent:     "codex",
				Text:      item.Text,
			})
		}
	case "reasoning":
		s.mu.Lock()
		alreadyStreamed := s.streamedItems[item.ID]
		s.mu.Unlock()
		if !alreadyStreamed && len(item.Summary) > 0 {
			s.emit(Event{
				RunID:     runID,
				TurnID:    turnID,
				ItemID:    item.ID,
				Type:      EventThinkingDelta,
				Timestamp: now,
				Agent:     "codex",
				Text:      strings.Join(item.Summary, "\n"),
			})
		}
	case "commandExecution":
		isErr := (item.ExitCode != nil && *item.ExitCode != 0) || strings.EqualFold(item.Status, "failed")
		out := item.AggregatedOutput
		if out == "" && item.ExitCode != nil {
			out = fmt.Sprintf("exit code %d", *item.ExitCode)
		}
		s.emit(Event{
			RunID:       runID,
			TurnID:      turnID,
			ItemID:      item.ID,
			Type:        EventToolResult,
			Timestamp:   now,
			Agent:       "codex",
			ToolName:    "shell",
			ToolSummary: compactOneLine(item.Command, 110),
			ToolOutput:  truncateToolOutput(out, 16000),
			IsError:     isErr,
			DurationMs:  item.DurationMs,
		})
	case "fileChange":
		var lines []string
		for _, c := range item.Changes {
			label := c.Path
			if c.Kind != "" {
				label = fmt.Sprintf("[%s] %s", c.Kind, c.Path)
			}
			lines = append(lines, label)
			if strings.TrimSpace(c.Diff) != "" {
				lines = append(lines, c.Diff)
			}
		}
		isErr := strings.EqualFold(item.Status, "failed") || strings.EqualFold(item.Status, "declined")
		s.emit(Event{
			RunID:      runID,
			TurnID:     turnID,
			ItemID:     item.ID,
			Type:       EventToolResult,
			Timestamp:  now,
			Agent:      "codex",
			ToolName:   "file_change",
			ToolOutput: truncateToolOutput(strings.Join(lines, "\n"), 16000),
			IsError:    isErr,
		})
	case "mcpToolCall", "dynamicToolCall":
		name := item.Tool
		if item.Server != "" && name != "" {
			name = item.Server + "." + name
		}
		if name == "" {
			name = "tool"
		}
		isErr := strings.EqualFold(item.Status, "failed") || (len(item.Error) > 0 && string(item.Error) != "null")
		out := string(item.Result)
		if isErr && len(item.Error) > 0 && string(item.Error) != "null" {
			out = string(item.Error)
		}
		s.emit(Event{
			RunID:      runID,
			TurnID:     turnID,
			ItemID:     item.ID,
			Type:       EventToolResult,
			Timestamp:  now,
			Agent:      "codex",
			ToolName:   name,
			ToolOutput: truncateToolOutput(out, 16000),
			IsError:    isErr,
			DurationMs: item.DurationMs,
		})
	case "webSearch":
		s.emit(Event{
			RunID:       runID,
			TurnID:      turnID,
			ItemID:      item.ID,
			Type:        EventToolResult,
			Timestamp:   now,
			Agent:       "codex",
			ToolName:    "web_search",
			ToolSummary: compactOneLine(item.Query, 110),
			ToolOutput:  "completed",
		})
	}
}
