package agentproto

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"time"

	"github.com/loucongV/all-in-one/internal/protocol"
	"github.com/loucongV/all-in-one/internal/transcript"
)

// Callbacks wires structured session lifecycle events back into the daemon Server.
type Callbacks struct {
	OnQuestion     func(Event)
	OnSessionID    func(runID, externalSessionID string)
	OnStatus       func(runID string, status protocol.RunStatus, detail string)
	OnTurnComplete func(completion Event, prompt string) // Includes empty, failed and interrupted turns so waiting work can settle.
}

// Snapshot is returned by GET /api/runs/{id}/events for instant page load & replay.
type Snapshot struct {
	RunID            string            `json:"run_id"`
	Active           bool              `json:"active"`
	Busy             bool              `json:"busy"`
	ExternalSession  string            `json:"external_session_id,omitempty"`
	LastSeq          int64             `json:"last_seq"`
	Events           []Event           `json:"events"`
	PendingApprovals []PendingApproval `json:"pending_approvals"`
	Usage            *Usage            `json:"usage,omitempty"`
}

// Subscription streams live structured events to a WebSocket client.
type Subscription struct {
	ch     chan Event
	cancel func()
	once   sync.Once
}

func (sub *Subscription) Events() <-chan Event { return sub.ch }
func (sub *Subscription) Close()               { sub.once.Do(sub.cancel) }

type managedRun struct {
	mu               sync.Mutex
	runID            string
	agent            string
	logPath          string
	session          Session
	events           []Event
	loaded           bool
	nextSeq          int64
	currentPrompt    string
	externalSession  string
	usage            *Usage
	pendingApprovals map[string]PendingApproval
	subs             map[chan Event]struct{}
}

// Manager coordinates all structured native-protocol agent sessions, event persistence, and live WS fan-out.
type Manager struct {
	mu      sync.Mutex
	homeDir string
	drivers map[string]Driver
	cb      Callbacks
	runs    map[string]*managedRun
}

func NewManager(homeDir string, cb Callbacks) *Manager {
	return &Manager{
		homeDir: homeDir,
		drivers: DefaultDrivers(),
		cb:      cb,
		runs:    make(map[string]*managedRun),
	}
}

// RegisterDriver overrides or adds a Driver (also useful in tests).
func (m *Manager) RegisterDriver(d Driver) {
	if d == nil {
		return
	}
	m.mu.Lock()
	m.drivers[strings.ToLower(strings.TrimSpace(d.Name()))] = d
	m.mu.Unlock()
}

func (m *Manager) Supports(agent string) bool {
	m.mu.Lock()
	_, ok := m.drivers[strings.ToLower(strings.TrimSpace(agent))]
	m.mu.Unlock()
	return ok
}

func (m *Manager) runEventsPath(runID string) string {
	clean := sanitizeRunID(runID)
	return filepath.Join(m.homeDir, "runs", clean, "events.jsonl")
}

func sanitizeRunID(id string) string {
	var b strings.Builder
	for _, r := range strings.TrimSpace(id) {
		if (r >= 'a' && r <= 'z') || (r >= 'A' && r <= 'Z') || (r >= '0' && r <= '9') || r == '-' || r == '_' {
			b.WriteRune(r)
		}
	}
	if b.Len() == 0 {
		return "unknown"
	}
	return b.String()
}

func (m *Manager) getOrCreateRecord(runID, agent string) *managedRun {
	m.mu.Lock()
	defer m.mu.Unlock()
	rec, ok := m.runs[runID]
	if !ok {
		rec = &managedRun{
			runID:            runID,
			agent:            strings.ToLower(strings.TrimSpace(agent)),
			logPath:          m.runEventsPath(runID),
			pendingApprovals: make(map[string]PendingApproval),
			subs:             make(map[chan Event]struct{}),
		}
		m.runs[runID] = rec
	} else if agent != "" && rec.agent == "" {
		rec.agent = strings.ToLower(strings.TrimSpace(agent))
	}
	return rec
}

func (rec *managedRun) loadFromDiskLocked() {
	if rec.loaded {
		return
	}
	rec.loaded = true
	f, err := os.Open(rec.logPath)
	if err != nil {
		return
	}
	defer f.Close()

	reader := bufio.NewReaderSize(f, 64*1024)
	for {
		line, err := reader.ReadBytes('\n')
		if len(line) > 0 {
			var ev Event
			if json.Unmarshal(line, &ev) == nil && ev.Type != "" {
				if ev.Seq > rec.nextSeq {
					rec.nextSeq = ev.Seq
				}
				if ev.ExternalSessionID != "" {
					rec.externalSession = ev.ExternalSessionID
				}
				if ev.Usage != nil {
					u := *ev.Usage
					rec.usage = &u
				}
				rec.events = append(rec.events, ev)
			}
		}
		if err != nil {
			break
		}
	}
}

// Open starts (or re-opens) a structured protocol Session for a run.
func (m *Manager) Open(cfg LaunchConfig) error {
	ag := strings.ToLower(strings.TrimSpace(cfg.Agent))
	m.mu.Lock()
	drv, ok := m.drivers[ag]
	m.mu.Unlock()
	if !ok {
		return formatUnsupportedDriverErr(cfg.Agent)
	}

	rec := m.getOrCreateRecord(cfg.RunID, ag)
	rec.mu.Lock()
	rec.loadFromDiskLocked()
	if cfg.SessionID == "" && rec.externalSession != "" {
		cfg.SessionID = rec.externalSession
	}
	oldSess := rec.session
	rec.mu.Unlock()

	if oldSess != nil {
		_ = oldSess.Close()
	}

	sess, err := drv.Open(cfg, func(ev Event) {
		m.ingestEvent(rec, ev)
	})
	if err != nil {
		return err
	}

	rec.mu.Lock()
	rec.session = sess
	if cfg.SessionID != "" && rec.externalSession == "" {
		rec.externalSession = cfg.SessionID
	}
	rec.mu.Unlock()
	return nil
}

// EnsureOpen ensures a live Session exists for the run (lazily opening it if needed).
func (m *Manager) EnsureOpen(cfg LaunchConfig) error {
	rec := m.getOrCreateRecord(cfg.RunID, cfg.Agent)
	rec.mu.Lock()
	sess := rec.session
	rec.mu.Unlock()
	if sess != nil {
		sess.UpdateConfig(cfg.PermMode, cfg.Model)
		return nil
	}
	return m.Open(cfg)
}

// SendTurn dispatches a user prompt (and optional image attachments) to a structured run.
func (m *Manager) SendTurn(ctx context.Context, cfg LaunchConfig, opts TurnOptions) error {
	if err := m.EnsureOpen(cfg); err != nil {
		return err
	}
	rec := m.getOrCreateRecord(cfg.RunID, cfg.Agent)
	rec.mu.Lock()
	sess := rec.session
	rec.mu.Unlock()
	if sess == nil {
		return errors.New("structured session unavailable")
	}
	return sess.SendTurn(ctx, opts)
}

// Interrupt cancels the active turn on a structured run without closing the session.
func (m *Manager) Interrupt(ctx context.Context, runID string) error {
	m.mu.Lock()
	rec, ok := m.runs[runID]
	m.mu.Unlock()
	if !ok {
		return nil
	}
	rec.mu.Lock()
	sess := rec.session
	rec.mu.Unlock()
	if sess == nil {
		return nil
	}
	return sess.Interrupt(ctx)
}

// RespondApproval resolves an interactive approval prompt on a structured run.
func (m *Manager) RespondApproval(ctx context.Context, runID string, resp ApprovalResponse) error {
	m.mu.Lock()
	rec, ok := m.runs[runID]
	m.mu.Unlock()
	if !ok {
		return errors.New("structured run not found")
	}
	rec.mu.Lock()
	sess := rec.session
	rec.mu.Unlock()
	if sess == nil {
		return errors.New("structured session not active")
	}
	return sess.RespondApproval(ctx, resp)
}

// UpdateConfig dynamically updates permission mode or model for subsequent turns.
func (m *Manager) UpdateConfig(runID string, permMode protocol.PermMode, model string) {
	m.mu.Lock()
	rec, ok := m.runs[runID]
	m.mu.Unlock()
	if !ok {
		return
	}
	rec.mu.Lock()
	sess := rec.session
	rec.mu.Unlock()
	if sess != nil {
		sess.UpdateConfig(permMode, model)
	}
}

// Compact invokes native context compaction if the underlying driver supports it.
// Returns (true, nil) when native compaction succeeded, or (false, nil) when the caller
// should perform a clean fresh-session-with-brief fallback.
func (m *Manager) Compact(ctx context.Context, cfg LaunchConfig) (bool, error) {
	if err := m.Open(cfg); err != nil {
		return false, err
	}
	m.mu.Lock()
	rec, ok := m.runs[cfg.RunID]
	m.mu.Unlock()
	if !ok {
		return false, errors.New("structured run not found")
	}
	rec.mu.Lock()
	sess := rec.session
	rec.mu.Unlock()
	if sess == nil {
		return false, errors.New("structured session not active")
	}
	cs, ok := sess.(CompactableSession)
	if !ok {
		return false, nil
	}
	if err := cs.Compact(ctx); err != nil {
		return false, err
	}
	return true, nil
}

// ResetSession closes the active driver session and clears its bound external session & token usage
// so the next turn opens a clean low-token window while preserving the persisted event log.
func (m *Manager) ResetSession(runID string) error {
	m.mu.Lock()
	rec, ok := m.runs[runID]
	m.mu.Unlock()
	if !ok {
		return nil
	}
	rec.mu.Lock()
	sess := rec.session
	rec.session = nil
	rec.externalSession = ""
	rec.usage = nil
	clear(rec.pendingApprovals)
	rec.mu.Unlock()
	if sess != nil {
		return sess.Close()
	}
	return nil
}

// Close stops the active driver session for a run while preserving its persisted event log.
func (m *Manager) Close(runID string) error {
	m.mu.Lock()
	rec, ok := m.runs[runID]
	m.mu.Unlock()
	if !ok {
		return nil
	}
	rec.mu.Lock()
	sess := rec.session
	rec.session = nil
	clear(rec.pendingApprovals)
	rec.mu.Unlock()
	if sess != nil {
		return sess.Close()
	}
	return nil
}

// Remove closes any live session and deletes the run's persisted event log.
func (m *Manager) Remove(runID string) error {
	_ = m.Close(runID)
	m.mu.Lock()
	rec, ok := m.runs[runID]
	delete(m.runs, runID)
	m.mu.Unlock()
	if ok {
		_ = os.RemoveAll(filepath.Dir(rec.logPath))
	} else {
		_ = os.RemoveAll(filepath.Dir(m.runEventsPath(runID)))
	}
	return nil
}

// CloseAll gracefully closes all active structured driver sessions (on daemon shutdown).
func (m *Manager) CloseAll() {
	m.mu.Lock()
	ids := make([]string, 0, len(m.runs))
	for id := range m.runs {
		ids = append(ids, id)
	}
	m.mu.Unlock()
	for _, id := range ids {
		_ = m.Close(id)
	}
}

// ActiveCount returns the number of currently busy structured runs.
func (m *Manager) ActiveCount() int {
	m.mu.Lock()
	defer m.mu.Unlock()
	n := 0
	for _, rec := range m.runs {
		rec.mu.Lock()
		if rec.session != nil && rec.session.IsBusy() {
			n++
		}
		rec.mu.Unlock()
	}
	return n
}

// IsBusy reports whether the given run currently has an in-flight structured turn.
func (m *Manager) IsBusy(runID string) bool {
	m.mu.Lock()
	rec, ok := m.runs[runID]
	m.mu.Unlock()
	if !ok {
		return false
	}
	rec.mu.Lock()
	defer rec.mu.Unlock()
	return rec.session != nil && rec.session.IsBusy()
}

// HasSession reports whether a structured Session is currently open for runID.
func (m *Manager) HasSession(runID string) bool {
	m.mu.Lock()
	rec, ok := m.runs[runID]
	m.mu.Unlock()
	if !ok {
		return false
	}
	rec.mu.Lock()
	defer rec.mu.Unlock()
	return rec.session != nil
}

// Snapshot returns persisted events + live state for GET /api/runs/{id}/events.
// If no structured events exist yet for a run that previously ran in PTY mode,
// it synthesizes a read-only initial view from the CLI's native on-disk transcript.
func (m *Manager) Snapshot(run protocol.Run, afterSeq int64) Snapshot {
	rec := m.getOrCreateRecord(run.ID, run.Agent)
	rec.mu.Lock()
	rec.loadFromDiskLocked()

	out := Snapshot{
		RunID:            run.ID,
		Active:           rec.session != nil,
		Busy:             rec.session != nil && rec.session.IsBusy(),
		ExternalSession:  rec.externalSession,
		LastSeq:          rec.nextSeq,
		Events:           make([]Event, 0, len(rec.events)),
		PendingApprovals: make([]PendingApproval, 0, len(rec.pendingApprovals)),
	}
	if out.ExternalSession == "" {
		out.ExternalSession = run.SessionID
	}
	if rec.usage != nil {
		u := *rec.usage
		out.Usage = &u
	}
	for _, ev := range rec.events {
		if ev.Seq > afterSeq {
			out.Events = append(out.Events, ev)
		}
	}
	for _, pa := range rec.pendingApprovals {
		out.PendingApprovals = append(out.PendingApprovals, pa)
	}
	emptyHistory := len(rec.events) == 0
	rec.mu.Unlock()

	// If switching from a prior PTY run that has no events.jsonl yet, hydrate view from CLI transcript.
	if emptyHistory && afterSeq == 0 && run.SessionID != "" {
		if hydrated := hydrateEventsFromNativeTranscript(run); len(hydrated) > 0 {
			out.Events = hydrated
		}
	}
	return out
}

// Subscribe replays events with Seq > afterSeq and streams all subsequent live events.
func (m *Manager) Subscribe(runID, agent string, afterSeq int64) ([]Event, *Subscription) {
	rec := m.getOrCreateRecord(runID, agent)
	ch := make(chan Event, 128)

	rec.mu.Lock()
	rec.loadFromDiskLocked()
	var backlog []Event
	for _, ev := range rec.events {
		if ev.Seq > afterSeq {
			backlog = append(backlog, ev)
		}
	}
	rec.subs[ch] = struct{}{}
	rec.mu.Unlock()

	sub := &Subscription{
		ch: ch,
		cancel: func() {
			rec.mu.Lock()
			delete(rec.subs, ch)
			rec.mu.Unlock()
		},
	}
	return backlog, sub
}

// LatestAssistantText returns the last completed assistant message from structured events (if any).
func (m *Manager) LatestAssistantText(runID string) (string, string) {
	rec := m.getOrCreateRecord(runID, "")
	rec.mu.Lock()
	defer rec.mu.Unlock()
	rec.loadFromDiskLocked()
	for i := len(rec.events) - 1; i >= 0; i-- {
		ev := rec.events[i]
		if ev.Type == EventTurnComplete && ev.Status == "success" && strings.TrimSpace(ev.Text) != "" {
			return strings.TrimSpace(ev.Text), fmt.Sprintf("structured-%d", ev.Seq)
		}
	}
	return "", ""
}

// ReadChatMessages projects persisted structured events into transcript.ChatMessage[] for TaskOverviewModal.
func (m *Manager) ReadChatMessages(runID string) ([]transcript.ChatMessage, bool) {
	rec := m.getOrCreateRecord(runID, "")
	rec.mu.Lock()
	rec.loadFromDiskLocked()
	events := append([]Event(nil), rec.events...)
	rec.mu.Unlock()
	if len(events) == 0 {
		return nil, false
	}

	var msgs []transcript.ChatMessage
	var cur *transcript.ChatMessage
	toolIdx := make(map[string]int)

	flushAssistant := func() {
		if cur != nil && (strings.TrimSpace(cur.Text) != "" || strings.TrimSpace(cur.Thinking) != "" || len(cur.Tools) > 0) {
			msgs = append(msgs, *cur)
		}
		cur = nil
		clear(toolIdx)
	}
	ensureAssistant := func(ev Event) *transcript.ChatMessage {
		if cur == nil {
			cur = &transcript.ChatMessage{
				ID:        fmt.Sprintf("struct-a-%d", ev.Seq),
				Role:      "assistant",
				Model:     ev.Model,
				Timestamp: ev.Timestamp,
			}
		}
		if ev.Model != "" {
			cur.Model = ev.Model
		}
		if !ev.Timestamp.IsZero() {
			cur.Timestamp = ev.Timestamp
		}
		return cur
	}

	for _, ev := range events {
		switch ev.Type {
		case EventUserMessage:
			flushAssistant()
			msgs = append(msgs, transcript.ChatMessage{
				ID:        fmt.Sprintf("struct-u-%d", ev.Seq),
				Role:      "user",
				Text:      ev.Text,
				Images:    ev.Images,
				Timestamp: ev.Timestamp,
			})
		case EventThinkingDelta:
			a := ensureAssistant(ev)
			a.Thinking += ev.Text
		case EventTextDelta:
			a := ensureAssistant(ev)
			a.Text += ev.Text
		case EventToolUse:
			a := ensureAssistant(ev)
			toolIdx[ev.ItemID] = len(a.Tools)
			a.Tools = append(a.Tools, transcript.ChatToolCall{
				Name:    ev.ToolName,
				Summary: ev.ToolSummary,
			})
		case EventToolResult:
			a := ensureAssistant(ev)
			if idx, ok := toolIdx[ev.ItemID]; ok && idx < len(a.Tools) {
				a.Tools[idx].Output = ev.ToolOutput
			} else {
				a.Tools = append(a.Tools, transcript.ChatToolCall{
					Name:    ev.ToolName,
					Summary: ev.ToolSummary,
					Output:  ev.ToolOutput,
				})
			}
		case EventTurnComplete:
			if cur != nil && strings.TrimSpace(cur.Text) == "" && strings.TrimSpace(ev.Text) != "" {
				cur.Text = ev.Text
			}
			flushAssistant()
		}
	}
	flushAssistant()
	return msgs, len(msgs) > 0
}

func (m *Manager) ingestEvent(rec *managedRun, ev Event) {
	if ev.Timestamp.IsZero() {
		ev.Timestamp = time.Now()
	}
	if ev.RunID == "" {
		ev.RunID = rec.runID
	}
	if ev.Agent == "" {
		ev.Agent = rec.agent
	}

	var notifySessionID string
	var statusChange *protocol.RunStatus
	var statusDetail, completedPrompt string

	rec.mu.Lock()
	rec.loadFromDiskLocked()
	rec.nextSeq++
	ev.Seq = rec.nextSeq

	if ev.ExternalSessionID != "" && ev.ExternalSessionID != rec.externalSession {
		rec.externalSession = ev.ExternalSessionID
		notifySessionID = ev.ExternalSessionID
	}
	if ev.Usage != nil {
		u := *ev.Usage
		rec.usage = &u
	}

	switch ev.Type {
	case EventUserMessage:
		rec.currentPrompt = ev.Text
	case EventTurnStart:
		st := protocol.StatusRunning
		statusChange = &st
		statusDetail = "structured:running"
	case EventApprovalRequest:
		rec.pendingApprovals[ev.ApprovalID] = PendingApproval{
			ID:          ev.ApprovalID,
			RunID:       ev.RunID,
			TurnID:      ev.TurnID,
			ItemID:      ev.ItemID,
			Kind:        ev.ApprovalKind,
			Questions:   ev.Questions,
			NonBlocking: ev.NonBlocking,
			Title:       approvalTitle(ev.ApprovalKind),
			Detail:      ev.ApprovalDetail,
			CreatedAt:   ev.Timestamp,
		}
		if !ev.NonBlocking {
			st := protocol.StatusWaitingInput
			statusChange = &st
			statusDetail = "approval:" + ev.ApprovalKind
		}
	case EventApprovalResolved:
		request, pending := rec.pendingApprovals[ev.ApprovalID]
		delete(rec.pendingApprovals, ev.ApprovalID)
		blocked := false
		for _, other := range rec.pendingApprovals {
			blocked = blocked || !other.NonBlocking
		}
		if pending && !request.NonBlocking && !blocked {
			st := protocol.StatusRunning
			statusChange = &st
			statusDetail = "approval:resolved"
		}
	case EventTurnComplete:
		completedPrompt, rec.currentPrompt = rec.currentPrompt, ""
		clear(rec.pendingApprovals)
		switch ev.Status {
		case "error", TurnIncomplete:
			st := protocol.StatusError
			statusChange = &st
			statusDetail = ev.Error
			if statusDetail == "" {
				statusDetail = "structured:error"
			}
		default:
			st := protocol.StatusDone
			statusChange = &st
			statusDetail = "structured:done"
		}
	}

	rec.events = append(rec.events, ev)
	// Cap in-memory slice generously while full history stays on disk.
	if len(rec.events) > 5000 {
		rec.events = rec.events[len(rec.events)-4000:]
	}
	appendEventToFile(rec.logPath, ev)

	subs := make([]chan Event, 0, len(rec.subs))
	for ch := range rec.subs {
		subs = append(subs, ch)
	}
	rec.mu.Unlock()

	for _, ch := range subs {
		select {
		case ch <- ev:
		default:
		}
	}

	if notifySessionID != "" && m.cb.OnSessionID != nil {
		m.cb.OnSessionID(rec.runID, notifySessionID)
	}
	if statusChange != nil && m.cb.OnStatus != nil {
		m.cb.OnStatus(rec.runID, *statusChange, statusDetail)
	}
	if ev.Type == EventQuestion && m.cb.OnQuestion != nil {
		m.cb.OnQuestion(ev)
	}
	if ev.Type == EventTurnComplete && m.cb.OnTurnComplete != nil {
		m.cb.OnTurnComplete(ev, completedPrompt)
	}
}

func approvalTitle(kind string) string {
	switch kind {
	case "user_input":
		return "请回答问题"
	case "command":
		return "请求执行终端命令"
	case "file_change":
		return "请求修改工作区文件"
	case "permissions":
		return "请求扩展目录权限"
	default:
		return "需要人工确认"
	}
}

func appendEventToFile(path string, ev Event) {
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		return
	}
	data, err := json.Marshal(ev)
	if err != nil {
		return
	}
	f, err := os.OpenFile(path, os.O_CREATE|os.O_WRONLY|os.O_APPEND, 0o644)
	if err != nil {
		return
	}
	defer f.Close()
	_, _ = f.Write(append(data, '\n'))
}

func hydrateEventsFromNativeTranscript(run protocol.Run) []Event {
	userHome, _ := os.UserHomeDir()
	chat := transcript.ReadChat(userHome, run.Agent, run.WorktreePath, run.SessionID, 60)
	if !chat.Available || len(chat.Messages) == 0 {
		return nil
	}
	var out []Event
	var seq int64
	for idx, m := range chat.Messages {
		turnID := fmt.Sprintf("hist-%d", idx)
		if m.Role == "user" {
			seq++
			out = append(out, Event{
				Seq:       seq,
				RunID:     run.ID,
				TurnID:    turnID,
				Type:      EventUserMessage,
				Timestamp: m.Timestamp,
				Agent:     run.Agent,
				Text:      m.Text,
				Images:    m.Images,
			})
			continue
		}
		if m.Thinking != "" {
			seq++
			out = append(out, Event{
				Seq:       seq,
				RunID:     run.ID,
				TurnID:    turnID,
				ItemID:    fmt.Sprintf("hist-think-%d", idx),
				Type:      EventThinkingDelta,
				Timestamp: m.Timestamp,
				Agent:     run.Agent,
				Text:      m.Thinking,
			})
		}
		for tIdx, tc := range m.Tools {
			itemID := fmt.Sprintf("hist-tool-%d-%d", idx, tIdx)
			seq++
			out = append(out, Event{
				Seq:         seq,
				RunID:       run.ID,
				TurnID:      turnID,
				ItemID:      itemID,
				Type:        EventToolUse,
				Timestamp:   m.Timestamp,
				Agent:       run.Agent,
				ToolName:    tc.Name,
				ToolSummary: tc.Summary,
			})
			seq++
			out = append(out, Event{
				Seq:         seq,
				RunID:       run.ID,
				TurnID:      turnID,
				ItemID:      itemID,
				Type:        EventToolResult,
				Timestamp:   m.Timestamp,
				Agent:       run.Agent,
				ToolName:    tc.Name,
				ToolSummary: tc.Summary,
				ToolOutput:  tc.Output,
			})
		}
		if m.Text != "" {
			seq++
			out = append(out, Event{
				Seq:       seq,
				RunID:     run.ID,
				TurnID:    turnID,
				ItemID:    fmt.Sprintf("hist-msg-%d", idx),
				Type:      EventTextDelta,
				Timestamp: m.Timestamp,
				Agent:     run.Agent,
				Model:     m.Model,
				Text:      m.Text,
			})
		}
		seq++
		out = append(out, Event{
			Seq:       seq,
			RunID:     run.ID,
			TurnID:    turnID,
			Type:      EventTurnComplete,
			Timestamp: m.Timestamp,
			Agent:     run.Agent,
			Status:    "success",
			Text:      m.Text,
		})
	}
	return out
}
