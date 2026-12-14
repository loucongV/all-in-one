package daemon

import (
	"context"
	"errors"
	"fmt"
	"strings"

	"github.com/loucongV/all-in-one/internal/protocol"
	wb "github.com/loucongV/all-in-one/internal/workboard"
)

// Resolve the project from user input. Assistant answers and quoted examples
// cannot select the directory a subsequent development turn will write to.
func (s *Server) roomProject(task, message, text string, auto *autoRequest) (protocol.Project, error) {
	projects := s.store.Snapshot(nil).Projects
	if len(projects) == 0 {
		return protocol.Project{}, errors.New("请先添加要开发的项目")
	}
	var history []protocol.RoomMessage
	resolve := func(candidates []protocol.Project) (protocol.Project, bool) {
		if len(candidates) == 1 {
			return candidates[0], true
		}
		ids := namedProjects(candidates, wb.Unquoted(text))
		if len(ids) == 0 && history == nil {
			s.roomMu.Lock()
			history = s.loadRoomMessagesLocked(task)
			s.roomMu.Unlock()
			for i, m := range history {
				if m.ID == message {
					history = history[:i]
					break
				}
			}
		}
		for i := len(history) - 1; i >= 0 && len(ids) == 0; i-- {
			if history[i].Kind == protocol.RoomMsgUser {
				ids = namedProjects(candidates, wb.Unquoted(history[i].Content))
			}
		}
		if len(ids) == 1 {
			for _, p := range candidates {
				if p.ID == ids[0] {
					return p, true
				}
			}
		}
		return protocol.Project{}, false
	}
	project, ok := resolve(projects)
	if !ok {
		var names []string
		for _, p := range projects {
			names = append(names, p.Name)
		}
		return protocol.Project{}, fmt.Errorf("请指明要开发的项目（%s）", strings.Join(names, "、"))
	}
	if auto != nil {
		previous, ok := resolve(auto.projects)
		if !ok || project.ID != previous.ID || project.RepoPath != previous.RepoPath {
			return protocol.Project{}, errors.New("目标项目已变更，请指明项目")
		}
	}
	return project, nil
}

func (s *Server) startProjectWork(ctx context.Context, source protocol.Task, member protocol.Run, msg protocol.RoomMessage, plan roomPlan, history []protocol.RoomMessage) error {
	current, ok := s.store.GetTask(source.ID)
	if !ok || current.Archived || current.ProjectID != "" {
		return errors.New("来源会话已变更")
	}
	member, ok = s.store.GetRun(member.ID)
	if !ok || member.TaskID != source.ID || member.Role == "qa" || member.PermMode == protocol.PermPlan {
		return errors.New("请选择可开发的主责成员")
	}
	p, ok := s.store.GetProject(plan.projectID)
	if !ok {
		return errors.New("目标项目已移除")
	}
	created, _, err := s.createTask(ctx, protocol.CreateTaskRequest{
		ProjectID: p.ID, GroupID: current.GroupID, Title: wb.Caption(msg.Content),
		PermMode: member.PermMode, MagpieModel: member.MagpieModel,
		Members: []protocol.CreateTaskMember{{Agent: member.Agent, Model: member.Model, Effort: member.Effort, Role: member.Role, RoleDesc: member.RoleDesc}},
	})
	if err != nil {
		return fmt.Errorf("创建项目会话失败：%w", err)
	}
	target := created.Task.ID
	// Persist the destination before dispatch so a failed launch can be recovered
	// in the same workspace, and a reconnecting client can find the conversation.
	s.roomMu.Lock()
	_, err = s.appendRoomMessageLocked(source.ID, protocol.RoomMessage{
		Kind: protocol.RoomMsgSystem, SenderLabel: "工作台", ReplyTo: msg.ID, WorkTaskID: target,
		Content: "已转入项目 · " + p.Name,
	})
	s.roomMu.Unlock()
	if err != nil {
		return err
	}
	s.notifyRoom(source.ID)
	request := roomMessageRequest{
		workOptions: plan.projectOptions, Content: msg.Content, Images: msg.Images,
		seed: buildCompactMemoryBrief(source, history, s.taskArtifactsDir(source.ID)),
	}
	var result roomPostResult
	if created.Runs[0].Status == protocol.StatusError {
		err = fmt.Errorf("项目成员启动失败：%s", created.Runs[0].StatusDetail)
	} else {
		result, _, err = s.postRoomMessage(ctx, target, request)
	}
	if err != nil && result.Message.ID == "" {
		// Keep the request and its attachments visible alongside the failure.
		s.roomMu.Lock()
		_, saveErr := s.appendRoomMessageLocked(target, protocol.RoomMessage{
			Kind: protocol.RoomMsgUser, SenderLabel: msg.SenderLabel, Content: msg.Content, Images: msg.Images,
		})
		s.roomMu.Unlock()
		err = errors.Join(err, saveErr)
	}
	if err == nil && len(result.Warnings) > 0 {
		err = errors.New(strings.Join(result.Warnings, "；"))
	}
	if err != nil {
		s.boardNotice(target, "开发请求派发失败 · "+err.Error())
		return err
	}
	return nil
}
