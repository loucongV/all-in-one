package daemon

import (
	"encoding/json"
	"errors"
	"fmt"
	"log"
	"net/http"
	"strings"
	"time"

	"github.com/loucongV/all-in-one/internal/agentproto"
	"github.com/loucongV/all-in-one/internal/protocol"
)

// Async questions remain actionable after a turn ends. Keep them out of the
// turn's answer, automatic relay rules and the blocking approval queue.
func (s *Server) onRoomQuestion(ev agentproto.Event) {
	run, ok := s.store.GetRun(ev.RunID)
	if !ok || run.TaskID == "" || !protocol.ValidQuestions(ev.Questions) {
		return
	}
	var text strings.Builder
	for _, q := range ev.Questions {
		if q.IsSecret {
			return // Secret requests must use the private RPC response channel.
		}
		fmt.Fprintln(&text, q.Question)
		for _, opt := range q.Options {
			fmt.Fprintln(&text, "-", opt.Label)
		}
	}
	s.roomMu.Lock()
	_, err := s.appendRoomMessageLocked(run.TaskID, protocol.RoomMessage{
		Kind: protocol.RoomMsgAgent, SenderRunID: run.ID, SenderAgent: run.Agent,
		SenderRole: run.Role, SenderLabel: runDisplayLabel(run), CreatedAt: ev.Timestamp,
		Questions: ev.Questions, Content: strings.TrimSpace(text.String()),
	})
	s.roomMu.Unlock()
	if err != nil {
		log.Printf("record room question for %s: %v", run.ID, err)
		return
	}
	s.notifyRoom(run.TaskID)
}

func (s *Server) handleAnswerRoomQuestion(w http.ResponseWriter, r *http.Request) {
	taskID, id := r.PathValue("id"), r.PathValue("question")
	var req struct {
		Answers map[string]string `json:"answers"`
	}
	if json.NewDecoder(r.Body).Decode(&req) != nil {
		writeErr(w, http.StatusBadRequest, errors.New("回答格式错误"))
		return
	}
	task, ok := s.store.GetTask(taskID)
	if !ok || task.Archived {
		writeErr(w, http.StatusNotFound, errors.New("会话不存在或已归档"))
		return
	}
	flow := s.roomFlow(taskID)
	flow.mu.Lock()
	defer flow.mu.Unlock()
	s.roomMu.Lock()
	history := s.loadRoomMessagesLocked(taskID)
	s.roomMu.Unlock()
	var source protocol.RoomMessage
	for _, msg := range history {
		if msg.ReplyTo == id {
			writeErr(w, http.StatusConflict, errors.New("这个问题已回答"))
			return
		}
		if msg.ID == id && msg.Kind == protocol.RoomMsgAgent {
			source = msg
		}
	}
	if len(source.Questions) == 0 {
		writeErr(w, http.StatusNotFound, errors.New("未找到这个问题"))
		return
	}
	if !protocol.ValidAnswers(source.Questions, req.Answers) {
		writeErr(w, http.StatusBadRequest, errors.New("请回答所有问题"))
		return
	}
	run, ok := s.store.GetRun(source.SenderRunID)
	if !ok || run.TaskID != taskID || run.Agent != source.SenderAgent || run.Status == protocol.StatusStopped {
		writeErr(w, http.StatusConflict, errors.New("提问的成员已离开会话"))
		return
	}

	var lines, prompt []string
	for _, q := range source.Questions {
		answer := strings.TrimSpace(req.Answers[q.ID])
		lines = append(lines, answer)
		prompt = append(prompt, fmt.Sprintf("问题：%s\n我的回答：%s", q.Question, answer))
	}
	// Target only the author, even if the answer mentions other members.
	// Preserve the audience for the next ordinary message.
	reply := protocol.RoomMessage{
		ID: fmt.Sprintf("msg-%d", time.Now().UnixNano()), ReplyTo: source.ID,
		Kind: protocol.RoomMsgUser, SenderLabel: "你", Content: strings.Join(lines, "\n\n"),
		Targets: []string{runDisplayLabel(run)}, TargetRunIDs: []string{run.ID},
		ContinueRunIDs: roomAudience(task, s.store.RunsByTask(taskID), history),
	}
	result := s.deliverBatch(taskID, flow, []roomDelivery{{
		RunID: run.ID, MessageID: reply.ID, Prompt: strings.Join(prompt, "\n\n"),
	}}, false)[0]
	if result.err != nil {
		writeErr(w, http.StatusBadGateway, errors.New("未能发送回答，请稍后重试"))
		return
	}
	s.roomMu.Lock()
	_, err := s.appendRoomMessageLocked(taskID, reply)
	s.roomMu.Unlock()
	if err != nil {
		log.Printf("record room reply for %s: %v", run.ID, err)
	}
	s.notifyRoom(taskID)
	writeJSON(w, http.StatusOK, map[string]bool{"queued": result.queued, "saved": err == nil})
}
