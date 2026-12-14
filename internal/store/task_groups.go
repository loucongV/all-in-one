package store

import (
	"errors"
	"slices"
	"strings"
	"time"
	"unicode"
	"unicode/utf8"

	"github.com/loucongV/all-in-one/internal/protocol"
)

var (
	ErrGroupNotFound = errors.New("分组不存在，请重新选择")
	ErrTaskNotFound  = errors.New("会话不存在")
	ErrGroupName     = errors.New("请输入 1 到 40 个字符的分组名称")
	ErrGroupExists   = errors.New("分组名称已使用")
	ErrTaskLead      = errors.New("指定的成员不属于当前会话")
)

// Callers must hold the store lock.
func (s *Store) groupIndex(id string) int {
	return slices.IndexFunc(s.state.TaskGroups, func(g protocol.TaskGroup) bool { return g.ID == id })
}

// PatchTask merges sidebar edits with the latest pipeline and member state.
func (s *Store) PatchTask(id string, patch protocol.RenameTaskRequest) (protocol.Task, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	i := slices.IndexFunc(s.state.Tasks, func(t protocol.Task) bool { return t.ID == id })
	if i == -1 {
		return protocol.Task{}, ErrTaskNotFound
	}
	prev := s.state.Tasks[i]
	next := prev
	if title := strings.TrimSpace(patch.Title); title != "" {
		next.Title = title
	}
	if patch.LeadRunID != nil {
		next.LeadRunID = strings.TrimSpace(*patch.LeadRunID)
		if next.LeadRunID != "" && !slices.ContainsFunc(s.state.Runs, func(r protocol.Run) bool {
			return r.ID == next.LeadRunID && r.TaskID == id
		}) {
			return prev, ErrTaskLead
		}
	}
	if patch.GroupID != nil {
		next.GroupID = strings.TrimSpace(*patch.GroupID)
		if next.GroupID != "" && s.groupIndex(next.GroupID) < 0 {
			return prev, ErrGroupNotFound
		}
	}
	if patch.Pinned != nil {
		if !*patch.Pinned {
			next.PinnedAt = 0
		} else if next.PinnedAt == 0 {
			next.PinnedAt = time.Now().UnixMilli()
		}
	}
	s.state.Tasks[i] = next
	if err := s.saveLocked(); err != nil {
		s.state.Tasks[i] = prev
		return prev, err
	}
	return next, nil
}

// Group creation can move a task in the same write. Removing a group only
// clears its memberships, including those of tasks currently shown as pinned.
func (s *Store) editGroups(change func() error) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	prev := s.state
	s.state.TaskGroups = slices.Clone(prev.TaskGroups)
	s.state.Tasks = slices.Clone(prev.Tasks)
	err := change()
	if err == nil {
		err = s.saveLocked()
	}
	if err != nil {
		s.state = prev
	}
	return err
}

func (s *Store) checkGroupName(g protocol.TaskGroup) error {
	if g.Name == "" || utf8.RuneCountInString(g.Name) > 40 || strings.IndexFunc(g.Name, unicode.IsControl) >= 0 {
		return ErrGroupName
	}
	if g.Name == "未分组" || g.Name == "已置顶" || slices.ContainsFunc(s.state.TaskGroups, func(other protocol.TaskGroup) bool {
		return other.ID != g.ID && strings.EqualFold(g.Name, other.Name)
	}) {
		return ErrGroupExists
	}
	return nil
}

func (s *Store) CreateTaskGroup(g protocol.TaskGroup, taskID string) error {
	return s.editGroups(func() error {
		if g.ID == "" || s.groupIndex(g.ID) >= 0 {
			return ErrGroupExists
		}
		if err := s.checkGroupName(g); err != nil {
			return err
		}
		if taskID != "" {
			i := slices.IndexFunc(s.state.Tasks, func(t protocol.Task) bool { return t.ID == taskID })
			if i < 0 {
				return ErrTaskNotFound
			}
			s.state.Tasks[i].GroupID = g.ID
		}
		s.state.TaskGroups = append(s.state.TaskGroups, g)
		return nil
	})
}

func (s *Store) RenameTaskGroup(g protocol.TaskGroup) error {
	return s.editGroups(func() error {
		i := s.groupIndex(g.ID)
		if i < 0 {
			return ErrGroupNotFound
		}
		if err := s.checkGroupName(g); err != nil {
			return err
		}
		s.state.TaskGroups[i] = g
		return nil
	})
}

func (s *Store) DeleteTaskGroup(id string) error {
	return s.editGroups(func() error {
		i := s.groupIndex(id)
		if i < 0 {
			return ErrGroupNotFound
		}
		s.state.TaskGroups = slices.Delete(s.state.TaskGroups, i, i+1)
		for j, task := range s.state.Tasks {
			if task.GroupID == id {
				s.state.Tasks[j].GroupID = ""
			}
		}
		return nil
	})
}
