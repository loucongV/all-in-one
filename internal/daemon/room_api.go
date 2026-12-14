package daemon

import (
	"bufio"
	"context"
	"crypto/sha1"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"sort"
	"strconv"
	"strings"
	"time"

	"github.com/charmbracelet/x/ansi"
	"github.com/loucongV/all-in-one/internal/agentproto"
	"github.com/loucongV/all-in-one/internal/protocol"
	"github.com/loucongV/all-in-one/internal/transcript"
)

func (s *Server) registerRoomRoutes(mux *http.ServeMux) {
	mux.HandleFunc("GET /api/tasks/{id}/room", s.handleGetTaskRoom)
	mux.HandleFunc("POST /api/tasks/{id}/room/messages", s.handlePostRoomMessage)
	mux.HandleFunc("POST /api/tasks/{id}/room/questions/{question}/answer", s.handleAnswerRoomQuestion)
	mux.HandleFunc("POST /api/tasks/{id}/room/action", s.handleRoomAction)
	mux.HandleFunc("PUT /api/tasks/{id}/room/relay", s.handleUpdateTaskRelay)
	mux.HandleFunc("POST /api/tasks/{id}/room/accept", s.handleAcceptTaskRoom)
	mux.HandleFunc("POST /api/tasks/{id}/room/relay-manual", s.handleManualRelay)
	mux.HandleFunc("GET /api/tasks/{id}/artifacts", s.handleListTaskArtifacts)
	mux.HandleFunc("GET /api/tasks/{id}/artifacts/{name}", s.handleReadTaskArtifact)
	mux.HandleFunc("GET /api/tasks/{id}/overview", s.handleGetTaskOverview)
}

// --- Storage paths under ~/.aio/tasks/<task-id>/ (never pollutes user Git repo) ---

func (s *Server) taskDataDir(taskID string) string {
	clean := sanitizeIDSegment(taskID)
	return filepath.Join(s.store.HomeDir(), "tasks", clean)
}

func (s *Server) taskArtifactsDir(taskID string) string {
	return filepath.Join(s.taskDataDir(taskID), "artifacts")
}

func (s *Server) taskRoomLogPath(taskID string) string {
	return filepath.Join(s.taskDataDir(taskID), "room.jsonl")
}

func (s *Server) taskRelayConfigPath(taskID string) string {
	return filepath.Join(s.taskDataDir(taskID), "relay.json")
}

func (s *Server) ensureTaskDataDirs(taskID string) (string, string) {
	dir := s.taskDataDir(taskID)
	artDir := s.taskArtifactsDir(taskID)
	_ = os.MkdirAll(artDir, 0o755)
	return dir, artDir
}

func sanitizeIDSegment(raw string) string {
	raw = strings.TrimSpace(raw)
	var b strings.Builder
	for _, r := range raw {
		if (r >= 'a' && r <= 'z') || (r >= 'A' && r <= 'Z') || (r >= '0' && r <= '9') || r == '-' || r == '_' {
			b.WriteRune(r)
		}
	}
	if b.Len() == 0 {
		return "unknown"
	}
	return b.String()
}

func sanitizeArtifactName(raw string) (string, bool) {
	name := strings.TrimSpace(raw)
	if name == "" || strings.Contains(name, "/") || strings.Contains(name, "\\") || strings.Contains(name, "..") {
		return "", false
	}
	if filepath.Base(name) != name {
		return "", false
	}
	return name, true
}

func defaultRelayConfig() protocol.TaskRelayConfig {
	return protocol.TaskRelayConfig{
		Enabled:    false, // Strictly OFF by default; user orchestrates & enables explicitly
		Paused:     false,
		Round:      1,
		MaxRounds:  5,
		Acceptance: "none",
		Rules:      []protocol.RelayRule{},
	}
}

func (s *Server) loadRelayConfigLocked(taskID string) protocol.TaskRelayConfig {
	cfg := defaultRelayConfig()
	raw, err := os.ReadFile(s.taskRelayConfigPath(taskID))
	if err != nil {
		return cfg
	}
	if err := json.Unmarshal(raw, &cfg); err != nil {
		return defaultRelayConfig()
	}
	if cfg.MaxRounds <= 0 {
		cfg.MaxRounds = 5
	}
	if cfg.Round <= 0 {
		cfg.Round = 1
	}
	if cfg.Acceptance == "" {
		cfg.Acceptance = "none"
	}
	if cfg.Rules == nil {
		cfg.Rules = []protocol.RelayRule{}
	}
	return cfg
}

func (s *Server) saveRelayConfigLocked(taskID string, cfg protocol.TaskRelayConfig) error {
	s.ensureTaskDataDirs(taskID)
	if cfg.MaxRounds <= 0 {
		cfg.MaxRounds = 5
	}
	if cfg.MaxRounds > 30 {
		cfg.MaxRounds = 30
	}
	if cfg.Round <= 0 {
		cfg.Round = 1
	}
	if cfg.Acceptance == "" {
		cfg.Acceptance = "none"
	}
	if cfg.Rules == nil {
		cfg.Rules = []protocol.RelayRule{}
	}
	cfg.UpdatedAt = time.Now()
	raw, err := json.MarshalIndent(cfg, "", "  ")
	if err != nil {
		return err
	}
	return os.WriteFile(s.taskRelayConfigPath(taskID), raw, 0o644)
}

func (s *Server) loadRoomMessagesLocked(taskID string) []protocol.RoomMessage {
	f, err := os.Open(s.taskRoomLogPath(taskID))
	if err != nil {
		return []protocol.RoomMessage{}
	}
	defer f.Close()
	out := make([]protocol.RoomMessage, 0, 32)
	sc := bufio.NewScanner(f)
	sc.Buffer(make([]byte, 0, 64*1024), 4*1024*1024)
	for sc.Scan() {
		line := strings.TrimSpace(sc.Text())
		if line == "" {
			continue
		}
		var m protocol.RoomMessage
		if json.Unmarshal([]byte(line), &m) == nil && m.ID != "" {
			out = append(out, m)
		}
	}
	return out
}

func (s *Server) appendRoomMessageLocked(taskID string, msg protocol.RoomMessage) (protocol.RoomMessage, error) {
	s.ensureTaskDataDirs(taskID)
	if msg.ID == "" {
		msg.ID = fmt.Sprintf("msg-%d", time.Now().UnixNano())
	}
	msg.TaskID = taskID
	if msg.CreatedAt.IsZero() {
		msg.CreatedAt = time.Now()
	}
	line, err := json.Marshal(msg)
	if err != nil {
		return msg, err
	}
	f, err := os.OpenFile(s.taskRoomLogPath(taskID), os.O_CREATE|os.O_WRONLY|os.O_APPEND, 0o644)
	if err != nil {
		return msg, err
	}
	defer f.Close()
	if _, err := f.Write(append(line, '\n')); err != nil {
		return msg, err
	}
	return msg, nil
}

var artifactRoundRe = regexp.MustCompile(`^round-(\d+)-`)

func (s *Server) listTaskArtifacts(taskID string) []protocol.TaskArtifactInfo {
	artDir := s.taskArtifactsDir(taskID)
	entries, err := os.ReadDir(artDir)
	if err != nil {
		return []protocol.TaskArtifactInfo{}
	}
	out := make([]protocol.TaskArtifactInfo, 0, len(entries))
	for _, e := range entries {
		if e.IsDir() {
			continue
		}
		info, err := e.Info()
		if err != nil {
			continue
		}
		name := e.Name()
		round := 0
		if m := artifactRoundRe.FindStringSubmatch(name); len(m) == 2 {
			round, _ = strconv.Atoi(m[1])
		}
		ext := strings.ToLower(filepath.Ext(name))
		isImg := ext == ".png" || ext == ".jpg" || ext == ".jpeg" || ext == ".webp" || ext == ".gif"
		out = append(out, protocol.TaskArtifactInfo{
			Name:       name,
			Size:       info.Size(),
			Round:      round,
			IsImage:    isImg,
			ModifiedAt: info.ModTime(),
		})
	}
	sort.Slice(out, func(i, j int) bool {
		return out[i].ModifiedAt.After(out[j].ModifiedAt)
	})
	return out
}

// --- Dispatch Transport ---

func (s *Server) sendPromptToRun(runID, prompt string, images []string) error {
	if run, ok := s.store.GetRun(runID); ok && s.proto != nil && s.proto.Supports(run.Agent) {
		upgraded, err := s.ensureStructuredRun(run)
		if err != nil {
			return err
		}
		// The workflow describes the task in the prompt. Only the receiving
		// member determines CLI permissions, including for queued turns.
		return s.sendStructuredMessage(upgraded, prompt, images, "", "")
	}
	sess, ok := s.pty.Get(runID)
	if !ok || sess.IsClosed() {
		return errors.New("agent run is not active")
	}
	full := prompt
	if len(images) > 0 {
		full = strings.TrimSpace(prompt + "\n" + strings.Join(images, " "))
	}
	if err := sess.Paste(full); err != nil {
		return err
	}
	time.Sleep(120 * time.Millisecond)
	_ = sess.WriteInput([]byte("\r"))
	s.handleRunStatusChange(runID, protocol.StatusRunning, "room:dispatched", nil)
	return nil
}

// --- HTTP Handlers ---

func (s *Server) handleGetTaskRoom(w http.ResponseWriter, r *http.Request) {
	id := strings.TrimSpace(r.PathValue("id"))
	task, ok := s.store.GetTask(id)
	if !ok {
		writeErr(w, http.StatusNotFound, errors.New("task not found"))
		return
	}
	queue, discussion := s.roomFlow(id).snapshot()
	s.roomMu.Lock()
	relay := s.loadRelayConfigLocked(id)
	messages := s.loadRoomMessagesLocked(id)
	s.roomMu.Unlock()

	artifacts := s.listTaskArtifacts(id)
	runs := s.store.RunsByTask(id)
	// Always merge pre-room native transcripts that happened BEFORE room.jsonl started,
	// so earlier 1-on-1/PTY conversations with any member never vanish when a second agent joins.
	if len(runs) > 0 {
		messages = s.mergePreRoomLegacyMessages(id, runs, messages)
	}
	writeJSON(w, http.StatusOK, map[string]any{
		"task":            task,
		"default_run_ids": roomAudience(task, runs, messages),
		"queue":           queue,
		"discussion":      discussion,
		"relay":           relay,
		"messages":        messages,
		"artifacts":       artifacts,
		"artifacts_dir":   s.taskArtifactsDir(id),
		"runs":            runs,
	})
}

func (s *Server) mergePreRoomLegacyMessages(taskID string, runs []protocol.Run, roomMsgs []protocol.RoomMessage) []protocol.RoomMessage {
	legacy := s.projectLegacyTranscriptsToRoom(taskID, runs)
	if len(legacy) == 0 {
		return roomMsgs
	}
	if len(roomMsgs) == 0 {
		return legacy
	}

	// Find earliest message already stored in room.jsonl and collect existing content hashes to avoid duplicates.
	var earliestRoom time.Time
	existingKeys := make(map[string]bool, len(roomMsgs))
	for _, m := range roomMsgs {
		if earliestRoom.IsZero() || (!m.CreatedAt.IsZero() && m.CreatedAt.Before(earliestRoom)) {
			earliestRoom = m.CreatedAt
		}
		key := string(m.Kind) + ":" + hashShort(strings.TrimSpace(m.Content))
		existingKeys[key] = true
	}

	cutoff := earliestRoom.Add(-2 * time.Second)
	preRoom := make([]protocol.RoomMessage, 0, len(legacy))
	for _, lm := range legacy {
		if !earliestRoom.IsZero() && !lm.CreatedAt.IsZero() && !lm.CreatedAt.Before(cutoff) {
			continue
		}
		key := string(lm.Kind) + ":" + hashShort(strings.TrimSpace(lm.Content))
		if existingKeys[key] {
			continue
		}
		preRoom = append(preRoom, lm)
	}
	if len(preRoom) == 0 {
		return roomMsgs
	}
	merged := make([]protocol.RoomMessage, 0, len(preRoom)+len(roomMsgs))
	merged = append(merged, preRoom...)
	merged = append(merged, roomMsgs...)
	return merged
}

func (s *Server) projectLegacyTranscriptsToRoom(taskID string, runs []protocol.Run) []protocol.RoomMessage {
	userHome, _ := os.UserHomeDir()
	out := make([]protocol.RoomMessage, 0, 32)
	for _, rn := range runs {
		// Prefer the native CLI transcript (contains complete history including pre-structured turns),
		// falling back to structured events.jsonl if no native transcript exists yet.
		var msgs []transcript.ChatMessage
		if rn.SessionID != "" {
			chat := transcript.ReadChat(userHome, rn.Agent, rn.WorktreePath, rn.SessionID, 80)
			msgs = chat.Messages
		}
		if len(msgs) == 0 && s.proto != nil {
			if m, ok := s.proto.ReadChatMessages(rn.ID); ok && len(m) > 0 {
				msgs = m
			}
		}
		if len(msgs) == 0 {
			chat := transcript.ReadChat(userHome, rn.Agent, rn.WorktreePath, rn.SessionID, 80)
			msgs = chat.Messages
		}
		label := runDisplayLabel(rn)
		for idx, cm := range msgs {
			txt := strings.TrimSpace(cm.Text)
			if txt == "" {
				continue
			}
			ts := cm.Timestamp
			if ts.IsZero() {
				ts = rn.StartedAt.Add(time.Duration(idx) * time.Second)
			}
			if cm.Role == "user" {
				out = append(out, protocol.RoomMessage{
					ID:           fmt.Sprintf("hist-%s-%d", rn.ID, idx),
					TaskID:       taskID,
					Round:        1,
					Kind:         protocol.RoomMsgUser,
					SenderLabel:  "你",
					Targets:      []string{label},
					TargetRunIDs: []string{rn.ID},
					Content:      txt,
					CreatedAt:    ts,
				})
			} else if cm.Role == "assistant" {
				var steps []protocol.RoomToolStep
				for _, tc := range cm.Tools {
					steps = append(steps, protocol.RoomToolStep{
						Name:    tc.Name,
						Summary: tc.Summary,
						Output:  trimTraceOutput(tc.Output, 2000),
					})
				}
				out = append(out, protocol.RoomMessage{
					ID:          fmt.Sprintf("hist-%s-%d", rn.ID, idx),
					TaskID:      taskID,
					Round:       1,
					Kind:        protocol.RoomMsgAgent,
					SenderRunID: rn.ID,
					SenderAgent: rn.Agent,
					SenderRole:  rn.Role,
					SenderLabel: label,
					Content:     txt,
					Thinking:    strings.TrimSpace(cm.Thinking),
					Tools:       steps,
					CreatedAt:   ts,
				})
			}
		}
	}
	sort.SliceStable(out, func(i, j int) bool {
		return out[i].CreatedAt.Before(out[j].CreatedAt)
	})
	return out
}

type roomMessageRequest struct {
	seed string
	workOptions
	Content         string                   `json:"content"`
	Images          []string                 `json:"images,omitempty"`
	AudienceRunIDs  []string                 `json:"audience_run_ids"`
	TargetRunIDs    []string                 `json:"target_run_ids"`
	TargetRoles     []string                 `json:"target_roles"`
	SenderKind      protocol.RoomMessageKind `json:"sender_kind"`
	SenderRunID     string                   `json:"sender_run_id"`
	Verdict         protocol.RoomVerdict     `json:"verdict"`
	ArtifactName    string                   `json:"artifact_name"`
	ArtifactContent string                   `json:"artifact_content"`
	NoDispatch      bool                     `json:"no_dispatch"`
	Discuss         bool                     `json:"discuss"`
	MaxRounds       int                      `json:"max_rounds,omitempty"`
	QueueIfBusy     bool                     `json:"queue_if_busy"`
}

type roomPostResult struct {
	Message    protocol.RoomMessage `json:"message"`
	Dispatched []string             `json:"dispatched"`
	Queued     []string             `json:"queued"`
	Warnings   []string             `json:"warnings"`
}

func (s *Server) handlePostRoomMessage(w http.ResponseWriter, r *http.Request) {
	var req roomMessageRequest
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	result, status, err := s.postRoomMessage(r.Context(), strings.TrimSpace(r.PathValue("id")), req)
	if err != nil {
		writeErr(w, status, err)
		return
	}
	writeJSON(w, status, result)
}

func (s *Server) postRoomMessage(ctx context.Context, taskID string, req roomMessageRequest) (roomPostResult, int, error) {
	task, ok := s.store.GetTask(taskID)
	if !ok {
		return roomPostResult{}, http.StatusNotFound, errors.New("task not found")
	}
	content := strings.TrimSpace(req.Content)
	if content == "" && len(req.Images) == 0 {
		return roomPostResult{}, http.StatusBadRequest, errors.New("content or images is required")
	}

	flow := s.roomFlow(taskID)
	flow.mu.Lock()
	defer flow.mu.Unlock()
	runs := s.store.RunsByTask(taskID)
	runByID := make(map[string]protocol.Run, len(runs))
	for _, rn := range runs {
		runByID[rn.ID] = rn
	}

	// Resolve target runs (explicit target_run_ids > target_roles > @mentions in content > active/first run)
	var targetRuns []protocol.Run
	seen := make(map[string]bool)
	addTarget := func(rn protocol.Run) {
		if !seen[rn.ID] {
			seen[rn.ID] = true
			targetRuns = append(targetRuns, rn)
		}
	}
	for _, rid := range req.TargetRunIDs {
		rn, exists := runByID[rid]
		if !exists {
			return roomPostResult{}, http.StatusConflict, errors.New("选中的成员已离开对话，请重新选择")
		}
		addTarget(rn)
	}
	for _, role := range req.TargetRoles {
		for _, rn := range runs {
			if runMatchesSelector(rn, role) {
				addTarget(rn)
			}
		}
	}
	explicit := len(targetRuns) > 0
	if !explicit {
		mentioned, _ := extractMentionTargets(content, runs)
		for _, rn := range mentioned {
			addTarget(rn)
		}
	}
	// Load unified prior history (including pre-room legacy transcripts) BEFORE resolving default target
	// so un-@ed messages continue with the most recently active agent AND unseen context is complete.
	s.roomMu.Lock()
	roomMsgsBefore := s.loadRoomMessagesLocked(taskID)
	s.roomMu.Unlock()
	priorMsgs := s.mergePreRoomLegacyMessages(taskID, runs, roomMsgsBefore)

	audience := roomAudience(task, runs, priorMsgs)
	if len(req.AudienceRunIDs) > 0 {
		audience = nil
		for _, id := range req.AudienceRunIDs {
			if _, ok := runByID[id]; !ok {
				return roomPostResult{}, 409, errors.New("选中的成员已离开对话，请重新选择")
			}
			if !slices.Contains(audience, id) {
				audience = append(audience, id)
			}
		}
	}
	if len(targetRuns) == 0 && !req.NoDispatch {
		for _, id := range audience {
			addTarget(runByID[id])
		}
	}
	if !req.NoDispatch && len(targetRuns) == 0 {
		return roomPostResult{}, http.StatusConflict, errors.New("没有可接收消息的成员")
	}

	senderKind := req.SenderKind
	if senderKind == "" {
		senderKind = protocol.RoomMsgUser
	}
	senderLabel := "你"
	var senderAgent, senderRole string
	if senderKind == protocol.RoomMsgAgent && req.SenderRunID != "" {
		if sr, exists := runByID[req.SenderRunID]; exists {
			senderAgent = sr.Agent
			senderRole = sr.Role
			senderLabel = runDisplayLabel(sr)
		}
	} else if senderKind == protocol.RoomMsgSystem {
		senderLabel = "系统"
	}

	discuss := req.Discuss && !req.NoDispatch && senderKind == protocol.RoomMsgUser && len(targetRuns) > 1
	if discuss {
		if req.SenderRunID != "" {
			return roomPostResult{}, 400, errors.New("自动讨论只能由用户发起")
		}
		for _, r := range targetRuns {
			if !s.proto.Supports(r.Agent) || r.Status == protocol.StatusStopped {
				return roomPostResult{}, 409, errors.New("自动讨论需要在线的 Codex 或 agy 成员")
			}
		}
	}
	var attachedArtifacts []string
	if strings.TrimSpace(req.ArtifactName) != "" && req.ArtifactContent != "" {
		if safeName, valid := sanitizeArtifactName(req.ArtifactName); valid {
			_, artDir := s.ensureTaskDataDirs(taskID)
			if err := os.WriteFile(filepath.Join(artDir, safeName), []byte(req.ArtifactContent), 0o644); err == nil {
				attachedArtifacts = append(attachedArtifacts, safeName)
			}
		}
	}

	targetLabels := make([]string, 0, len(targetRuns))
	targetIDs := make([]string, 0, len(targetRuns))
	for _, tr := range targetRuns {
		targetLabels = append(targetLabels, runDisplayLabel(tr))
		targetIDs = append(targetIDs, tr.ID)
	}

	var continueIDs []string
	if senderKind == protocol.RoomMsgUser && !req.NoDispatch && len(targetIDs) == 1 {
		continueIDs = targetIDs
	}
	s.roomMu.Lock()
	relay := s.loadRelayConfigLocked(taskID)
	if discuss && relay.Enabled && !relay.Paused && len(relay.Rules) > 0 {
		s.roomMu.Unlock()
		return roomPostResult{}, 409, errors.New("请先暂停自动接力，再开始讨论")
	}
	s.roomMu.Unlock()
	messageID := fmt.Sprintf("msg-%d", time.Now().UnixNano())
	var plan roomPlan
	if senderKind == protocol.RoomMsgUser && req.SenderRunID == "" && !req.NoDispatch {
		var err error
		plan, err = s.planMessage(ctx, task, messageID, content, targetRuns, req.workOptions, discuss)
		if err != nil {
			return roomPostResult{}, 409, err
		}
		if plan.only {
			continueIDs = nil
			req.NoDispatch = true
		}
	}
	s.roomMu.Lock()
	relay = s.loadRelayConfigLocked(taskID)
	// If user sends a new instruction while task was pending acceptance, reopen smoothly without clearing history.
	if senderKind == protocol.RoomMsgUser && relay.Acceptance == "pending" {
		relay.Acceptance = "none"
		_ = s.saveRelayConfigLocked(taskID, relay)
	}
	msg := protocol.RoomMessage{
		ID:             messageID,
		TaskID:         taskID,
		Round:          relay.Round,
		Kind:           senderKind,
		SenderRunID:    req.SenderRunID,
		SenderAgent:    senderAgent,
		SenderRole:     senderRole,
		SenderLabel:    senderLabel,
		Targets:        targetLabels,
		TargetRunIDs:   targetIDs,
		ContinueRunIDs: continueIDs,
		Content:        content,
		Images:         req.Images,
		Summary:        buildConciseSummary(content),
		Verdict:        req.Verdict,
		Artifacts:      attachedArtifacts,
	}
	deferPersist := !req.NoDispatch && plan.notice == "" && plan.projectID == ""
	var err error
	if !deferPersist {
		msg, err = s.appendRoomMessageLocked(taskID, msg)
	}
	s.roomMu.Unlock()
	if err != nil {
		return roomPostResult{}, http.StatusInternalServerError, err
	}

	if plan.notice != "" {
		s.boardNotice(taskID, plan.notice)
	}
	if plan.after != nil {
		plan.after()
	}
	dispatched := make([]string, 0, len(targetRuns))
	var dispatchWarnings, queued []string
	if plan.projectID != "" {
		if err := s.startProjectWork(ctx, task, primaryMember(task, targetRuns), msg, plan, priorMsgs); err != nil {
			dispatchWarnings = append(dispatchWarnings, err.Error())
			s.boardNotice(task.ID, err.Error())
		}
	}
	if senderKind == protocol.RoomMsgUser && !req.NoDispatch {
		// A new instruction supersedes any automatic follow-up still being planned.
		flow.discussion = nil
		if discuss {
			maxRounds := req.MaxRounds
			if maxRounds < 2 {
				maxRounds = 2
			}
			if maxRounds > 5 {
				maxRounds = 5
			}
			flow.discussion = &roomDiscussion{MessageID: msg.ID, Topic: content, Members: targetRuns, Round: 1, MaxRounds: maxRounds, Prompts: make(map[string]string), Answers: make(map[string]string)}
		}
	}
	_, artDir := s.ensureTaskDataDirs(taskID)
	if !req.NoDispatch {
		batch := make([]roomDelivery, 0, len(targetRuns))
		for _, tr := range targetRuns {
			if tr.ID == req.SenderRunID {
				continue
			}
			s.roomMu.Lock()
			includeLegacy := !s.legacySyncedRuns[tr.ID]
			needSeed := s.needsBriefSeed != nil && s.needsBriefSeed[tr.ID]
			s.roomMu.Unlock()

			// A fresh CLI has no native conversation to resolve a short follow-up.
			isPrimary := plan.auto != nil && plan.auto.RunID == tr.ID || plan.operation != nil && plan.operation.RunID == tr.ID
			unseenCtx := ""
			if needSeed || isPrimary && tr.SessionID == "" && len(priorMsgs) > 0 {
				unseenCtx = buildCompactMemoryBrief(task, priorMsgs, artDir)
			} else if len(runs) > 1 {
				unseenCtx = buildUnseenRoomContext(tr, priorMsgs, msg.ID, includeLegacy, artDir)
			}
			if req.seed != "" {
				unseenCtx = req.seed + "\n" + unseenCtx
			}
			prompt := plan.format(tr.ID, s.formatDispatchPrompt(task, tr, senderLabel, content, attachedArtifacts, relay, runs, unseenCtx))
			if discuss {
				maxRounds := 2
				if flow.discussion != nil && flow.discussion.MaxRounds > 0 {
					maxRounds = flow.discussion.MaxRounds
				}
				prompt = fmt.Sprintf("[自动讨论 · 第 1/%d 轮 · %s] 请先独立给出观点和依据。只讨论，不执行操作。所有人答完后会收到其他成员的观点。\n\n%s", maxRounds, msg.ID, prompt)
			}
			q := roomDelivery{RunID: tr.ID, MessageID: msg.ID, Prompt: prompt, Images: req.Images, HasSeed: needSeed, HasLegacy: includeLegacy && unseenCtx != ""}
			if isPrimary {
				q.Auto = plan.auto
				q.Operation = plan.operation
			}
			batch = append(batch, q)
		}
		var pending *protocol.RoomMessage
		if deferPersist {
			pending = &msg
		}
		results, persistErr := s.deliverBatchWithMessage(taskID, flow, batch, req.QueueIfBusy || discuss || plan.writer != "" || strings.HasPrefix(plan.prefix, "[AIO"), pending)
		if persistErr != nil {
			if discuss {
				flow.discussion = nil
			}
			return roomPostResult{}, http.StatusInternalServerError, persistErr
		}
		for i, result := range results {
			id := batch[i].RunID
			switch {
			case result.err != nil:
				if plan.writer == id {
					s.finishItem(id, batch[i].Prompt, "", false)
				}
				if discuss {
					flow.discussion = nil
				}
				dispatchWarnings = append(dispatchWarnings, fmt.Sprintf("%s: %v", runDisplayLabel(runByID[id]), result.err))
			case result.queued:
				queued = append(queued, id)
			default:
				dispatched = append(dispatched, id)
			}
		}
	}

	// Auto-title generic placeholder sessions ("新对话" / "新会话") from the first user message.
	if senderKind == protocol.RoomMsgUser && (task.Title == "新对话" || task.Title == "新会话" || strings.TrimSpace(task.Title) == "") {
		cleaned := strings.TrimSpace(mentionTokenRe.ReplaceAllString(content, ""))
		cleaned = strings.Join(strings.Fields(cleaned), " ")
		if cleaned != "" {
			r := []rune(cleaned)
			if len(r) > 20 {
				cleaned = string(r[:20]) + "…"
			}
			task.Title = cleaned
			_ = s.store.UpdateTask(task)
			s.broadcast(protocol.DaemonEvent{Type: "state_changed", At: time.Now()})
		}
	}

	s.broadcast(protocol.DaemonEvent{Type: "room_updated", Msg: taskID, At: time.Now()})
	return roomPostResult{msg, dispatched, queued, dispatchWarnings}, http.StatusOK, nil
}

func (s *Server) handleUpdateTaskRelay(w http.ResponseWriter, r *http.Request) {
	taskID := strings.TrimSpace(r.PathValue("id"))
	if _, ok := s.store.GetTask(taskID); !ok {
		writeErr(w, http.StatusNotFound, errors.New("task not found"))
		return
	}
	var req protocol.TaskRelayConfig
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}

	s.roomMu.Lock()
	cur := s.loadRelayConfigLocked(taskID)
	cur.Enabled = req.Enabled
	cur.Paused = req.Paused
	if req.MaxRounds > 0 {
		cur.MaxRounds = req.MaxRounds
	}
	if req.Round > 0 {
		cur.Round = req.Round
	}
	if req.Acceptance != "" {
		cur.Acceptance = req.Acceptance
	}
	if req.Rules != nil {
		cleaned := make([]protocol.RelayRule, 0, len(req.Rules))
		for i, rule := range req.Rules {
			from := strings.TrimSpace(rule.FromRole)
			to := strings.TrimSpace(rule.ToRole)
			if from == "" || to == "" {
				continue
			}
			cond := rule.Condition
			if cond != protocol.RelayCondAlways && cond != protocol.RelayCondOnBug && cond != protocol.RelayCondOnPass {
				cond = protocol.RelayCondAlways
			}
			id := strings.TrimSpace(rule.ID)
			if id == "" {
				id = fmt.Sprintf("rule-%d-%d", time.Now().UnixNano(), i)
			}
			cleaned = append(cleaned, protocol.RelayRule{
				ID:        id,
				FromRole:  from,
				Condition: cond,
				ToRole:    to,
				Prompt:    strings.TrimSpace(rule.Prompt),
			})
		}
		cur.Rules = cleaned
	}
	err := s.saveRelayConfigLocked(taskID, cur)
	s.roomMu.Unlock()
	if err != nil {
		writeErr(w, http.StatusInternalServerError, err)
		return
	}

	s.broadcast(protocol.DaemonEvent{Type: "room_updated", Msg: taskID, At: time.Now()})
	writeJSON(w, http.StatusOK, cur)
}

func (s *Server) handleAcceptTaskRoom(w http.ResponseWriter, r *http.Request) {
	taskID := strings.TrimSpace(r.PathValue("id"))
	if _, ok := s.store.GetTask(taskID); !ok {
		writeErr(w, http.StatusNotFound, errors.New("task not found"))
		return
	}
	var req struct {
		Action string `json:"action"` // "accept" | "reopen"
		Note   string `json:"note"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	action := strings.ToLower(strings.TrimSpace(req.Action))
	if action == "" {
		action = "accept"
	}

	s.roomMu.Lock()
	relay := s.loadRelayConfigLocked(taskID)
	var sysContent string
	switch action {
	case "accept":
		relay.Acceptance = "accepted"
		relay.Paused = true
		sysContent = "✅ 你已确认验收通过。系统不会自动合并或发布，请按需在群聊中 @角色 下达后续指令，或在终端自行操作。"
		if note := strings.TrimSpace(req.Note); note != "" {
			sysContent += "\n备注：" + note
		}
	case "reopen":
		relay.Acceptance = "none"
		sysContent = "↩ 已重新打开任务验收状态，可继续在群聊中指派修改或恢复编排接力。"
		if note := strings.TrimSpace(req.Note); note != "" {
			sysContent += "\n说明：" + note
		}
	default:
		s.roomMu.Unlock()
		writeErr(w, http.StatusBadRequest, fmt.Errorf("unsupported action: %s", action))
		return
	}
	_ = s.saveRelayConfigLocked(taskID, relay)
	msg, _ := s.appendRoomMessageLocked(taskID, protocol.RoomMessage{
		Round:       relay.Round,
		Kind:        protocol.RoomMsgSystem,
		SenderLabel: "验收状态",
		Content:     sysContent,
		Summary:     sysContent,
	})
	s.roomMu.Unlock()

	s.broadcast(protocol.DaemonEvent{Type: "room_updated", Msg: taskID, At: time.Now()})
	writeJSON(w, http.StatusOK, map[string]any{
		"relay":   relay,
		"message": msg,
	})
}

func (s *Server) handleManualRelay(w http.ResponseWriter, r *http.Request) {
	taskID := strings.TrimSpace(r.PathValue("id"))
	task, ok := s.store.GetTask(taskID)
	if !ok {
		writeErr(w, http.StatusNotFound, errors.New("task not found"))
		return
	}
	var req struct {
		MessageID   string `json:"message_id"`
		TargetRunID string `json:"target_run_id"`
		TargetRole  string `json:"target_role"`
		ExtraNote   string `json:"extra_note"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}

	runs := s.store.RunsByTask(taskID)
	var target *protocol.Run
	for i := range runs {
		if req.TargetRunID != "" && runs[i].ID == req.TargetRunID {
			target = &runs[i]
			break
		}
		if req.TargetRole != "" && runMatchesSelector(runs[i], req.TargetRole) {
			target = &runs[i]
			break
		}
	}
	if target == nil {
		writeErr(w, http.StatusNotFound, errors.New("target agent not found in task"))
		return
	}

	flow := s.roomFlow(taskID)
	flow.mu.Lock()
	defer flow.mu.Unlock()
	s.roomMu.Lock()
	relay := s.loadRelayConfigLocked(taskID)
	msgs := s.loadRoomMessagesLocked(taskID)
	var src *protocol.RoomMessage
	for i := len(msgs) - 1; i >= 0; i-- {
		if req.MessageID == "" || msgs[i].ID == req.MessageID {
			src = &msgs[i]
			break
		}
	}
	if src == nil {
		s.roomMu.Unlock()
		writeErr(w, http.StatusNotFound, errors.New("source message not found"))
		return
	}
	body := src.Summary
	if body == "" {
		body = src.Content
	}
	if extra := strings.TrimSpace(req.ExtraNote); extra != "" {
		body = extra + "\n\n参考上一步结论（来自 " + src.SenderLabel + "）：\n" + body
	}
	fwdMsg, _ := s.appendRoomMessageLocked(taskID, protocol.RoomMessage{
		Round:        relay.Round,
		Kind:         protocol.RoomMsgSystem,
		SenderLabel:  "手动转发",
		Targets:      []string{runDisplayLabel(*target)},
		TargetRunIDs: []string{target.ID},
		Content:      fmt.Sprintf("已将 %s 的结果转发给 %s", src.SenderLabel, runDisplayLabel(*target)),
		Artifacts:    src.Artifacts,
	})
	s.roomMu.Unlock()

	prompt := s.formatDispatchPrompt(task, *target, src.SenderLabel, body, src.Artifacts, relay, runs, "")
	flow.discussion = nil
	result := s.deliverBatch(taskID, flow, []roomDelivery{{RunID: target.ID, MessageID: fwdMsg.ID, Prompt: prompt}}, false)[0]
	if result.err != nil {
		writeErr(w, http.StatusConflict, result.err)
		return
	}

	s.broadcast(protocol.DaemonEvent{Type: "room_updated", Msg: taskID, At: time.Now()})
	writeJSON(w, http.StatusOK, map[string]any{"ok": true, "message": fwdMsg})
}

func (s *Server) handleListTaskArtifacts(w http.ResponseWriter, r *http.Request) {
	taskID := strings.TrimSpace(r.PathValue("id"))
	if _, ok := s.store.GetTask(taskID); !ok {
		writeErr(w, http.StatusNotFound, errors.New("task not found"))
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{
		"dir":       s.taskArtifactsDir(taskID),
		"artifacts": s.listTaskArtifacts(taskID),
	})
}

func (s *Server) handleReadTaskArtifact(w http.ResponseWriter, r *http.Request) {
	taskID := strings.TrimSpace(r.PathValue("id"))
	if _, ok := s.store.GetTask(taskID); !ok {
		writeErr(w, http.StatusNotFound, errors.New("task not found"))
		return
	}
	safeName, ok := sanitizeArtifactName(r.PathValue("name"))
	if !ok {
		writeErr(w, http.StatusBadRequest, errors.New("invalid artifact name"))
		return
	}
	fullPath := filepath.Join(s.taskArtifactsDir(taskID), safeName)
	raw, err := os.ReadFile(fullPath)
	if err != nil {
		if os.IsNotExist(err) {
			writeErr(w, http.StatusNotFound, errors.New("artifact not found"))
			return
		}
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	ext := strings.ToLower(filepath.Ext(safeName))
	if r.URL.Query().Get("raw") == "1" {
		ct := "text/plain; charset=utf-8"
		switch ext {
		case ".png":
			ct = "image/png"
		case ".jpg", ".jpeg":
			ct = "image/jpeg"
		case ".webp":
			ct = "image/webp"
		case ".gif":
			ct = "image/gif"
		}
		w.Header().Set("Content-Type", ct)
		w.WriteHeader(http.StatusOK)
		_, _ = w.Write(raw)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{
		"name":    safeName,
		"path":    fullPath,
		"size":    len(raw),
		"content": string(raw),
	})
}

func (s *Server) handleGetTaskOverview(w http.ResponseWriter, r *http.Request) {
	taskID := strings.TrimSpace(r.PathValue("id"))
	task, ok := s.store.GetTask(taskID)
	if !ok {
		writeErr(w, http.StatusNotFound, errors.New("task not found"))
		return
	}
	s.roomMu.Lock()
	relay := s.loadRelayConfigLocked(taskID)
	messages := s.loadRoomMessagesLocked(taskID)
	s.roomMu.Unlock()

	artifacts := s.listTaskArtifacts(taskID)
	runs := s.store.RunsByTask(taskID)
	userHome, _ := os.UserHomeDir()

	type RunConversationOverview struct {
		Run        protocol.Run             `json:"run"`
		Label      string                   `json:"label"`
		Model      string                   `json:"model,omitempty"`
		SessionID  string                   `json:"session_id,omitempty"`
		TotalCount int                      `json:"total_count"`
		Messages   []transcript.ChatMessage `json:"messages"`
		Available  bool                     `json:"available"`
		UpdatedAt  time.Time                `json:"updated_at,omitempty"`
	}

	convs := make([]RunConversationOverview, 0, len(runs))
	for _, rn := range runs {
		if s.proto != nil {
			if msgs, ok := s.proto.ReadChatMessages(rn.ID); ok && len(msgs) > 0 {
				convs = append(convs, RunConversationOverview{
					Run:        rn,
					Label:      runDisplayLabel(rn),
					Model:      rn.Model,
					SessionID:  rn.SessionID,
					TotalCount: len(msgs),
					Messages:   msgs,
					Available:  true,
					UpdatedAt:  rn.UpdatedAt,
				})
				continue
			}
		}
		chat := transcript.ReadChat(userHome, rn.Agent, rn.WorktreePath, rn.SessionID, 120)
		convs = append(convs, RunConversationOverview{
			Run:        rn,
			Label:      runDisplayLabel(rn),
			Model:      chat.Model,
			SessionID:  chat.SessionID,
			TotalCount: chat.TotalCount,
			Messages:   chat.Messages,
			Available:  chat.Available,
			UpdatedAt:  chat.UpdatedAt,
		})
	}

	writeJSON(w, http.StatusOK, map[string]any{
		"task":          task,
		"relay":         relay,
		"messages":      messages,
		"artifacts":     artifacts,
		"artifacts_dir": s.taskArtifactsDir(taskID),
		"conversations": convs,
	})
}

// --- Turn Completion Capture & User-Orchestrated Relay Engine ---

type turnTraceInfo struct {
	Thinking   string
	Tools      []protocol.RoomToolStep
	DurationMs int64
}

func trimTraceOutput(s string, maxChars int) string {
	s = strings.TrimSpace(s)
	if s == "" || maxChars <= 0 {
		return s
	}
	r := []rune(s)
	if len(r) <= maxChars {
		return s
	}
	return string(r[:maxChars]) + "\n…(truncated)"
}

func latestTurnTrace(events []agentproto.Event) turnTraceInfo {
	if len(events) == 0 {
		return turnTraceInfo{}
	}
	startIdx := 0
	turnID := events[len(events)-1].TurnID
	for i := len(events) - 1; i >= 0; i-- {
		ev := events[i]
		if ev.Type == agentproto.EventTurnComplete && i < len(events)-1 {
			startIdx = i + 1
			break
		}
		if ev.Type == agentproto.EventTurnStart || (ev.Type == agentproto.EventUserMessage && (turnID == "" || ev.TurnID != turnID)) {
			startIdx = i
			break
		}
	}
	var think strings.Builder
	var tools []protocol.RoomToolStep
	toolIdx := make(map[string]int)
	var durationMs int64
	var startedAt time.Time
	var endedAt time.Time

	for _, ev := range events[startIdx:] {
		if startedAt.IsZero() && !ev.Timestamp.IsZero() {
			startedAt = ev.Timestamp
		}
		if !ev.Timestamp.IsZero() {
			endedAt = ev.Timestamp
		}
		switch ev.Type {
		case agentproto.EventThinkingDelta:
			think.WriteString(ev.Text)
		case agentproto.EventToolUse:
			key := ev.ItemID
			if key == "" {
				key = fmt.Sprintf("seq-%d", ev.Seq)
			}
			if idx, ok := toolIdx[key]; ok {
				if ev.ToolSummary != "" {
					tools[idx].Summary = ev.ToolSummary
				}
			} else {
				toolIdx[key] = len(tools)
				tools = append(tools, protocol.RoomToolStep{
					Name:    ev.ToolName,
					Summary: ev.ToolSummary,
				})
			}
		case agentproto.EventToolResult:
			key := ev.ItemID
			if key == "" {
				key = fmt.Sprintf("seq-%d", ev.Seq)
			}
			if idx, ok := toolIdx[key]; ok {
				if ev.ToolSummary != "" && tools[idx].Summary == "" {
					tools[idx].Summary = ev.ToolSummary
				}
				if ev.ToolOutput != "" {
					tools[idx].Output = trimTraceOutput(ev.ToolOutput, 2000)
				}
				tools[idx].IsError = ev.IsError
				if ev.DurationMs > 0 {
					tools[idx].DurationMs = ev.DurationMs
				}
			} else {
				toolIdx[key] = len(tools)
				tools = append(tools, protocol.RoomToolStep{
					Name:       ev.ToolName,
					Summary:    ev.ToolSummary,
					Output:     trimTraceOutput(ev.ToolOutput, 2000),
					IsError:    ev.IsError,
					DurationMs: ev.DurationMs,
				})
			}
		case agentproto.EventTurnComplete:
			if ev.DurationMs > 0 {
				durationMs = ev.DurationMs
			}
		}
	}
	if durationMs <= 0 && !startedAt.IsZero() && !endedAt.IsZero() && endedAt.After(startedAt) {
		durationMs = endedAt.Sub(startedAt).Milliseconds()
	}
	return turnTraceInfo{
		Thinking:   strings.TrimSpace(think.String()),
		Tools:      tools,
		DurationMs: durationMs,
	}
}

func (s *Server) onStructuredTurnFinished(ev agentproto.Event, prompt string) {
	run, ok := s.store.GetRun(ev.RunID)
	if !ok || run.TaskID == "" {
		return
	}
	f := s.roomFlow(run.TaskID)
	f.mu.Lock()
	defer f.mu.Unlock()
	task, ok := s.store.GetTask(run.TaskID)
	if !ok || task.Archived || s.shuttingDown.Load() {
		return
	}

	run, ok = s.store.GetRun(ev.RunID)
	if !ok || run.TaskID != task.ID {
		return
	}
	if q, ok := f.active[run.ID]; ok && q.Auto == nil && strings.TrimSpace(q.Prompt) == strings.TrimSpace(prompt) {
		delete(f.active, run.ID)
	}
	if s.consumeAgentRoute(task, run, f, prompt, ev.Text, ev.Status == "success") {
		s.drainRoomQueue(task.ID, f, run.ID)
		s.notifyRoom(task.ID)
		return
	}
	if ev.Status == "success" && !strings.HasPrefix(prompt, "[AIO ") {
		go s.maybeAdvanceTaskPipeline(run)
	}
	// Another message can arrive before this callback runs. Restrict the
	// persisted trace and the discussion check to this completed turn.
	events := s.proto.Snapshot(run, 0).Events
	for len(events) > 0 && events[len(events)-1].Seq > ev.Seq {
		events = events[:len(events)-1]
	}
	s.completeBoardTurn(run.ID, prompt, ev.Text, ev.Status == "success")
	round := s.advanceDiscussion(task.ID, f, ev, prompt)
	txt := strings.TrimSpace(ev.Text)
	if txt != "" && ev.Status != "error" && ev.Status != "interrupted" {
		s.recordTurnFinishedToRoom(run, txt, fmt.Sprintf("structured:%d", ev.Seq), latestTurnTrace(events), round)
	}
	if round != 0 {
		s.nextDiscussionRound(task.ID, f)
	}
	s.drainRoomQueue(task.ID, f, run.ID)
	s.notifyRoom(task.ID)
	if ev.Status == "success" && f.discussion == nil && f.first(run.ID) < 0 && !s.proto.IsBusy(run.ID) {
		s.maybeAutoCompactRun(run)
	}
}

func (s *Server) onRunTurnFinished(run protocol.Run) {
	if run.ExecMode == "structured" {
		// Structured runs report exact final text directly via onStructuredTurnFinished.
		return
	}
	if run.TaskID == "" {
		return
	}
	task, ok := s.store.GetTask(run.TaskID)
	if !ok || task.Archived {
		return
	}
	// Skip noisy boot-time ready ticks right after creation before the agent has actually answered.
	if run.StatusDetail == "ready" && time.Since(run.StartedAt) < 5*time.Second {
		return
	}

	// Give CLI transcript a brief moment to flush to disk.
	userHome, _ := os.UserHomeDir()
	var latestAssistant string
	var turnKey string
	for attempt := 0; attempt < 2; attempt++ {
		chat := transcript.ReadChat(userHome, run.Agent, run.WorktreePath, run.SessionID, 40)
		for i := len(chat.Messages) - 1; i >= 0; i-- {
			m := chat.Messages[i]
			if m.Role == "assistant" && strings.TrimSpace(m.Text) != "" {
				latestAssistant = strings.TrimSpace(m.Text)
				turnKey = m.ID + ":" + hashShort(latestAssistant)
				break
			}
		}
		if latestAssistant != "" {
			break
		}
		if attempt == 0 {
			time.Sleep(300 * time.Millisecond)
		}
	}

	// Fallback: if no JSONL transcript is available (e.g. custom CLI), skip empty boot screens;
	// only capture if the run had been dispatched via room or ran meaningfully.
	if latestAssistant == "" {
		if run.StatusDetail != "hook:done" && run.StatusDetail != "hook:stop" && run.StatusDetail != "screen:worked" {
			return
		}
		if sess, ok := s.pty.Get(run.ID); ok && !sess.IsClosed() {
			plain := strings.TrimSpace(ansi.Strip(sess.SnapshotScreen().ANSI))
			if len(plain) > 40 {
				lines := strings.Split(strings.ReplaceAll(plain, "\r\n", "\n"), "\n")
				var clean []string
				for _, l := range lines {
					if t := strings.TrimRight(l, " \t\r"); strings.TrimSpace(t) != "" {
						clean = append(clean, t)
					}
				}
				if len(clean) > 16 {
					clean = clean[len(clean)-16:]
				}
				latestAssistant = strings.Join(clean, "\n")
				turnKey = "screen:" + hashShort(latestAssistant)
			}
		}
	}
	if latestAssistant == "" {
		return
	}
	if st, err := s.board.Read(); err == nil {
		for _, item := range st.Items {
			if item.Run == run.ID && item.Status == "building" && strings.HasSuffix(latestAssistant, "AIO_OK_"+item.Message) {
				s.completeBoardTurn(run.ID, "[AIO 工作项 "+item.Message+"]", latestAssistant, true)
				break
			}
		}
	}
	s.recordTurnFinishedToRoom(run, latestAssistant, turnKey, turnTraceInfo{}, 0)
	s.notifyRoom(run.TaskID)
}

func (s *Server) recordTurnFinishedToRoom(run protocol.Run, latestAssistant, turnKey string, trace turnTraceInfo, discussionRound int) {
	if run.TaskID == "" || strings.TrimSpace(latestAssistant) == "" {
		return
	}
	task, ok := s.store.GetTask(run.TaskID)
	if !ok || task.Archived {
		return
	}

	s.roomMu.Lock()
	if s.lastCapturedTurn == nil {
		s.lastCapturedTurn = make(map[string]string)
	}
	if s.lastCapturedTurn[run.ID] == turnKey {
		s.roomMu.Unlock()
		return
	}
	s.lastCapturedTurn[run.ID] = turnKey

	relay := s.loadRelayConfigLocked(task.ID)
	round := max(1, relay.Round)
	verdict := detectVerdict(latestAssistant)
	if run.Role == "qa" && task.Stage == protocol.StageReview {
		task.Stage = protocol.StageBuild
		if strings.HasSuffix(strings.TrimSpace(latestAssistant), "[VERDICT: PASS]") && verdict == protocol.VerdictPass && !strings.Contains(latestAssistant, "[VERDICT: BUG]") {
			task.Stage = protocol.StageApproval
		}
		if err := s.store.UpdateTask(task); err == nil {
			s.broadcast(protocol.DaemonEvent{Type: "state_changed", At: time.Now()})
		}
	}

	// Persist full intermediate output under ~/.aio/tasks/<task-id>/artifacts/
	_, artDir := s.ensureTaskDataDirs(task.ID)
	roleSlug := sanitizeIDSegment(run.Role)
	if roleSlug == "unknown" {
		roleSlug = sanitizeIDSegment(run.Agent)
	}
	artName := fmt.Sprintf("round-%d-%s-%d.md", round, roleSlug, time.Now().UnixNano())
	artHeader := fmt.Sprintf("# 第 %d 轮 · %s\n\n- 时间：%s\n- 状态：%s\n", round, runDisplayLabel(run), time.Now().Format("2006-01-02 15:04:05"), verdict)
	var artifacts []string
	if err := os.WriteFile(filepath.Join(artDir, artName), []byte(artHeader+"\n---\n\n"+latestAssistant+"\n"), 0o644); err == nil {
		artifacts = append(artifacts, artName)
	}

	agentMsg, err := s.appendRoomMessageLocked(task.ID, protocol.RoomMessage{
		Round:           round,
		Kind:            protocol.RoomMsgAgent,
		DiscussionRound: discussionRound,
		SenderRunID:     run.ID,
		SenderAgent:     run.Agent,
		SenderRole:      run.Role,
		SenderLabel:     runDisplayLabel(run),
		Content:         latestAssistant,
		Thinking:        trace.Thinking,
		Tools:           trace.Tools,
		DurationMs:      trace.DurationMs,
		Summary:         buildConciseSummary(latestAssistant),
		Verdict:         verdict,
		Artifacts:       artifacts,
	})

	// Evaluate user-orchestrated relay rules ONLY when explicitly enabled and not paused.
	var matchedRule *protocol.RelayRule
	if err == nil && discussionRound == 0 && relay.Enabled && !relay.Paused {
		for i := range relay.Rules {
			rule := relay.Rules[i]
			if !runMatchesSelector(run, rule.FromRole) {
				continue
			}
			switch rule.Condition {
			case protocol.RelayCondAlways:
				matchedRule = &rule
			case protocol.RelayCondOnBug:
				if verdict == protocol.VerdictBug {
					matchedRule = &rule
				}
			case protocol.RelayCondOnPass:
				if verdict == protocol.VerdictPass {
					matchedRule = &rule
				}
			}
			if matchedRule != nil {
				break
			}
		}
	}

	var dispatchTarget *protocol.Run
	var dispatchPrompt string

	if matchedRule != nil {
		toCanon := canonicalRoleKey(matchedRule.ToRole)
		if toCanon == "user" {
			relay.Acceptance = "pending"
			relay.Paused = true
			_ = s.saveRelayConfigLocked(task.ID, relay)
			_, _ = s.appendRoomMessageLocked(task.ID, protocol.RoomMessage{
				Round:         round,
				Kind:          protocol.RoomMsgSystem,
				SenderLabel:   "待验收",
				Content:       fmt.Sprintf("🎯 %s 已完成并触发编排规则「交给验收」。请查看右侧代码改动，确认后点击「验收通过」再由你下达后续指令。", runDisplayLabel(run)),
				Artifacts:     artifacts,
				RelayedByRule: matchedRule.ID,
			})
		} else if relay.Round >= relay.MaxRounds && matchedRule.Condition == protocol.RelayCondOnBug {
			relay.Paused = true
			_ = s.saveRelayConfigLocked(task.ID, relay)
			_, _ = s.appendRoomMessageLocked(task.ID, protocol.RoomMessage{
				Round:         round,
				Kind:          protocol.RoomMsgSystem,
				SenderLabel:   "安全阀暂停",
				Content:       fmt.Sprintf("⏸ 已达到最大自动循环上限（%d 轮），已自动暂停接力，请人工检查后决定下一步。", relay.MaxRounds),
				RelayedByRule: matchedRule.ID,
			})
		} else {
			runs := s.store.RunsByTask(task.ID)
			for i := range runs {
				if runs[i].ID != run.ID && runMatchesSelector(runs[i], matchedRule.ToRole) {
					rCopy := runs[i]
					dispatchTarget = &rCopy
					break
				}
			}
			if dispatchTarget != nil {
				if matchedRule.Condition == protocol.RelayCondOnBug {
					relay.Round++
				}
				_ = s.saveRelayConfigLocked(task.ID, relay)
				body := agentMsg.Summary
				if matchedRule.Prompt != "" {
					body = matchedRule.Prompt + "\n\n上一步（" + runDisplayLabel(run) + "）结论：\n" + body
				}
				_, _ = s.appendRoomMessageLocked(task.ID, protocol.RoomMessage{
					Round:         relay.Round,
					Kind:          protocol.RoomMsgSystem,
					SenderLabel:   "自动接力",
					Targets:       []string{runDisplayLabel(*dispatchTarget)},
					TargetRunIDs:  []string{dispatchTarget.ID},
					Content:       fmt.Sprintf("↪ 按你的编排规则，第 %d 轮已从 %s 自动接力给 %s", relay.Round, runDisplayLabel(run), runDisplayLabel(*dispatchTarget)),
					Artifacts:     artifacts,
					RelayedByRule: matchedRule.ID,
				})
				dispatchPrompt = body
			}
		}
	}
	s.roomMu.Unlock()

	if dispatchTarget != nil && dispatchPrompt != "" {
		// formatDispatchPrompt locks roomMu to cache the roster.
		dispatchPrompt = s.formatDispatchPrompt(task, *dispatchTarget, runDisplayLabel(run), dispatchPrompt, artifacts, relay, s.store.RunsByTask(task.ID), "")
		if err := s.sendPromptToRun(dispatchTarget.ID, dispatchPrompt, nil); err != nil {
			s.roomMu.Lock()
			_, _ = s.appendRoomMessageLocked(task.ID, protocol.RoomMessage{
				Round:       relay.Round,
				Kind:        protocol.RoomMsgSystem,
				SenderLabel: "接力提醒",
				Content:     fmt.Sprintf("⚠️ 尝试接力给 %s 失败（%v），请先启动该 Agent 或手动转发。", runDisplayLabel(*dispatchTarget), err),
			})
			s.roomMu.Unlock()
		}
	}

}

func hashShort(s string) string {
	h := sha1.Sum([]byte(s))
	return hex.EncodeToString(h[:6])
}
