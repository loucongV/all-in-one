package memory

import (
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"sort"
	"strings"
	"sync"
	"time"
)

// Scope identifies which of the four memory layers an item belongs to.
type Scope string

const (
	ScopeGlobal  Scope = "global"  // 个人偏好、通用开发规范
	ScopeProject Scope = "project" // 项目架构、技术栈、业务规则、已确认决策
	ScopeTask    Scope = "task"    // 当前话题讨论结论、阶段方案
	ScopeMember  Scope = "member"  // 角色职责与专业经验
)

// Kind categorizes the nature of a stored memory item.
type Kind string

const (
	KindDecision     Kind = "decision"
	KindRule         Kind = "rule"
	KindArchitecture Kind = "architecture"
	KindFact         Kind = "fact"
	KindSummary      Kind = "summary"
)

// Item represents one persisted entry across the four memory layers.
type Item struct {
	ID          string    `json:"id"`
	Scope       Scope     `json:"scope"`
	Kind        Kind      `json:"kind"`
	Title       string    `json:"title"`
	Content     string    `json:"content"`
	ProjectID   string    `json:"project_id,omitempty"`
	TaskID      string    `json:"task_id,omitempty"`
	Role        string    `json:"role,omitempty"`
	Pinned      bool      `json:"pinned,omitempty"`
	SourceMsgID string    `json:"source_msg_id,omitempty"`
	CreatedAt   time.Time `json:"created_at"`
	UpdatedAt   time.Time `json:"updated_at"`
}

// Filter restricts List queries.
type Filter struct {
	Scope     Scope
	ProjectID string
	TaskID    string
	Role      string
	Query     string
}

type storeData struct {
	Items []Item `json:"items"`
}

// Store persists four-layer memories atomically under ~/.aio/memories.json.
type Store struct {
	mu   sync.Mutex
	path string
}

func NewStore(homeDir string) *Store {
	return &Store{path: filepath.Join(homeDir, "memories.json")}
}

func newID() string {
	var b [6]byte
	_, _ = rand.Read(b[:])
	return "mem-" + hex.EncodeToString(b[:])
}

func ValidScope(s Scope) bool {
	return slices.Contains([]Scope{ScopeGlobal, ScopeProject, ScopeTask, ScopeMember}, s)
}

func ValidKind(k Kind) bool {
	return slices.Contains([]Kind{KindDecision, KindRule, KindArchitecture, KindFact, KindSummary}, k)
}

func (s *Store) readLocked() (storeData, error) {
	var data storeData
	raw, err := os.ReadFile(s.path)
	if errors.Is(err, os.ErrNotExist) {
		return storeData{Items: []Item{}}, nil
	}
	if err != nil {
		return storeData{}, err
	}
	if len(raw) == 0 {
		return storeData{Items: []Item{}}, nil
	}
	if err := json.Unmarshal(raw, &data); err != nil {
		return storeData{}, err
	}
	if data.Items == nil {
		data.Items = []Item{}
	}
	return data, nil
}

func (s *Store) writeLocked(data storeData) error {
	if err := os.MkdirAll(filepath.Dir(s.path), 0o755); err != nil {
		return err
	}
	tmp, err := os.CreateTemp(filepath.Dir(s.path), ".memories-*")
	if err != nil {
		return err
	}
	defer os.Remove(tmp.Name())
	enc := json.NewEncoder(tmp)
	enc.SetIndent("", "  ")
	if err := enc.Encode(data); err != nil {
		_ = tmp.Close()
		return err
	}
	if err := tmp.Close(); err != nil {
		return err
	}
	return os.Rename(tmp.Name(), s.path)
}

func (s *Store) List(f Filter) ([]Item, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	data, err := s.readLocked()
	if err != nil {
		return nil, err
	}
	q := strings.ToLower(strings.TrimSpace(f.Query))
	out := make([]Item, 0, len(data.Items))
	for _, item := range data.Items {
		if f.Scope != "" && item.Scope != f.Scope {
			continue
		}
		if f.ProjectID != "" && item.ProjectID != f.ProjectID {
			continue
		}
		if f.TaskID != "" && item.TaskID != f.TaskID {
			continue
		}
		if f.Role != "" && !strings.EqualFold(item.Role, f.Role) {
			continue
		}
		if q != "" && !strings.Contains(strings.ToLower(item.Title+" "+item.Content), q) {
			continue
		}
		out = append(out, item)
	}
	sort.SliceStable(out, func(i, j int) bool {
		if out[i].Pinned != out[j].Pinned {
			return out[i].Pinned
		}
		return out[i].UpdatedAt.After(out[j].UpdatedAt)
	})
	return out, nil
}

func (s *Store) Save(in Item) (Item, error) {
	in.Title = strings.TrimSpace(in.Title)
	in.Content = strings.TrimSpace(in.Content)
	if in.Title == "" && in.Content == "" {
		return Item{}, errors.New("记忆标题或内容不能为空")
	}
	if in.Title == "" {
		r := []rune(in.Content)
		if len(r) > 40 {
			in.Title = string(r[:40]) + "…"
		} else {
			in.Title = in.Content
		}
	}
	if in.Scope == "" {
		if in.TaskID != "" {
			in.Scope = ScopeTask
		} else if in.ProjectID != "" {
			in.Scope = ScopeProject
		} else {
			in.Scope = ScopeGlobal
		}
	}
	if !ValidScope(in.Scope) {
		return Item{}, fmt.Errorf("无效的记忆层级: %s", in.Scope)
	}
	if in.Scope == ScopeProject && strings.TrimSpace(in.ProjectID) == "" {
		return Item{}, errors.New("项目记忆需要关联项目")
	}
	if in.Scope == ScopeTask && strings.TrimSpace(in.TaskID) == "" {
		return Item{}, errors.New("会话记忆需要关联话题会话")
	}
	if in.Scope == ScopeMember && strings.TrimSpace(in.Role) == "" {
		return Item{}, errors.New("成员记忆需要指定角色")
	}
	if in.Kind == "" {
		in.Kind = KindDecision
	}
	if !ValidKind(in.Kind) {
		return Item{}, fmt.Errorf("无效的记忆类型: %s", in.Kind)
	}

	s.mu.Lock()
	defer s.mu.Unlock()
	data, err := s.readLocked()
	if err != nil {
		return Item{}, err
	}
	now := time.Now()
	if in.ID != "" {
		for i := range data.Items {
			if data.Items[i].ID == in.ID {
				in.CreatedAt = data.Items[i].CreatedAt
				in.UpdatedAt = now
				data.Items[i] = in
				return in, s.writeLocked(data)
			}
		}
		return Item{}, errors.New("记忆条目不存在")
	}
	in.ID = newID()
	in.CreatedAt = now
	in.UpdatedAt = now
	data.Items = append([]Item{in}, data.Items...)
	if err := s.writeLocked(data); err != nil {
		return Item{}, err
	}
	return in, nil
}

func (s *Store) Delete(id string) error {
	id = strings.TrimSpace(id)
	if id == "" {
		return errors.New("缺少记忆 ID")
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	data, err := s.readLocked()
	if err != nil {
		return err
	}
	idx := slices.IndexFunc(data.Items, func(it Item) bool { return it.ID == id })
	if idx < 0 {
		return errors.New("记忆条目不存在")
	}
	data.Items = slices.Delete(data.Items, idx, idx+1)
	return s.writeLocked(data)
}

// BuildContextBlock distills relevant memories across all four layers into a
// tight, token-budgeted block for prompt injection.
func (s *Store) BuildContextBlock(projectID, taskID, role string, maxRunes int) string {
	if s == nil {
		return ""
	}
	if maxRunes <= 0 {
		maxRunes = 1200
	}
	s.mu.Lock()
	data, err := s.readLocked()
	s.mu.Unlock()
	if err != nil || len(data.Items) == 0 {
		return ""
	}

	var globalItems, projectItems, taskItems, memberItems []Item
	for _, it := range data.Items {
		switch it.Scope {
		case ScopeGlobal:
			globalItems = append(globalItems, it)
		case ScopeProject:
			if projectID != "" && it.ProjectID == projectID {
				projectItems = append(projectItems, it)
			}
		case ScopeTask:
			if taskID != "" && it.TaskID == taskID {
				taskItems = append(taskItems, it)
			}
		case ScopeMember:
			if role != "" && strings.EqualFold(it.Role, role) && (it.ProjectID == "" || it.ProjectID == projectID) {
				memberItems = append(memberItems, it)
			}
		}
	}

	sortItems := func(list []Item) {
		sort.SliceStable(list, func(i, j int) bool {
			if list[i].Pinned != list[j].Pinned {
				return list[i].Pinned
			}
			return list[i].UpdatedAt.After(list[j].UpdatedAt)
		})
	}
	sortItems(globalItems)
	sortItems(projectItems)
	sortItems(taskItems)
	sortItems(memberItems)

	type group struct {
		label string
		items []Item
		limit int
	}
	groups := []group{
		{"项目记忆", projectItems, 6},
		{"会话记忆", taskItems, 4},
		{"角色记忆", memberItems, 3},
		{"全局规范", globalItems, 4},
	}

	var b strings.Builder
	used := 0
	for _, g := range groups {
		if len(g.items) == 0 || used >= maxRunes {
			continue
		}
		writtenHeader := false
		count := 0
		for _, it := range g.items {
			if count >= g.limit {
				break
			}
			body := it.Content
			if body == "" {
				body = it.Title
			} else if it.Title != "" && !strings.HasPrefix(body, it.Title) {
				body = it.Title + "：" + body
			}
			runes := []rune(body)
			if len(runes) > 180 {
				body = strings.TrimSpace(string(runes[:180])) + "…"
			}
			line := fmt.Sprintf("- [%s] %s\n", it.Kind, body)
			need := len([]rune(line))
			if !writtenHeader {
				need += len([]rune(g.label)) + 4
			}
			if used+need > maxRunes {
				break
			}
			if !writtenHeader {
				if b.Len() == 0 {
					b.WriteString("[共享记忆]\n")
				}
				b.WriteString(g.label + "：\n")
				writtenHeader = true
			}
			b.WriteString(line)
			used += need
			count++
		}
	}
	return strings.TrimSpace(b.String())
}
