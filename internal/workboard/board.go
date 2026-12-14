// Package workboard persists project knowledge independently of chat and CLI lifetimes.
package workboard

import (
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"time"
)

func ID(prefix string) string {
	var b [8]byte
	rand.Read(b[:])
	return prefix + "-" + hex.EncodeToString(b[:])
}

type Entry struct {
	ID       string   `json:"id"`
	Kind     string   `json:"kind"`
	Title    string   `json:"title"`
	Detail   string   `json:"detail"`
	Projects []string `json:"projects"`
	Version  string   `json:"version"`
	Priority string   `json:"priority"`
	Status   string   `json:"status"`
	Links    []string `json:"links,omitempty"`
	History  []Change `json:"history"`
}

type Change struct {
	At      time.Time `json:"at"`
	Task    string    `json:"task,omitempty"`
	Message string    `json:"message,omitempty"`
	Text    string    `json:"text"`
}

type Profile struct {
	Policy  string   `json:"policy"`
	Agent   string   `json:"agent"`
	Check   string   `json:"check"`
	Start   string   `json:"start"`
	Depends []string `json:"depends,omitempty"`
}

type Item struct {
	ID       string    `json:"id"`
	Task     string    `json:"task"`
	Project  string    `json:"project"`
	Run      string    `json:"run"`
	Message  string    `json:"message"`
	Entry    string    `json:"entry,omitempty"`
	Title    string    `json:"title"`
	Workflow string    `json:"workflow"`
	Policy   string    `json:"policy"`
	Status   string    `json:"status"`
	Root     string    `json:"root"`
	Repos    []Repo    `json:"repos"`
	Result   string    `json:"result"`
	History  []Change  `json:"history"`
	Updated  time.Time `json:"updated"`
}

type Repo struct {
	Path   string   `json:"path"`
	Branch string   `json:"branch"`
	Head   string   `json:"head"`
	Remote string   `json:"remote,omitempty"`
	Digest string   `json:"digest,omitempty"`
	Files  []string `json:"files,omitempty"`
	Commit string   `json:"commit,omitempty"`
	Pushed bool     `json:"pushed,omitempty"`
}

type Inquiry struct {
	ID       string    `json:"id"`
	Task     string    `json:"task"`
	Topic    string    `json:"topic"`
	Mode     string    `json:"mode"`
	Projects []string  `json:"projects"`
	Status   string    `json:"status"`
	Replies  []Reply   `json:"replies"`
	Updated  time.Time `json:"updated"`
}

type Reply struct {
	Project string `json:"project"`
	Agent   string `json:"agent"`
	Round   int    `json:"round"`
	Text    string `json:"text"`
	Error   bool   `json:"error,omitempty"`
}

type State struct {
	Revision  int                `json:"revision"`
	Entries   []Entry            `json:"entries"`
	Items     []Item             `json:"items"`
	Inquiries []Inquiry          `json:"inquiries"`
	Profiles  map[string]Profile `json:"profiles"`
}

type Board struct {
	mu   sync.Mutex
	path string
}

func New(home string) *Board { return &Board{path: filepath.Join(home, "workboard.json")} }
func (b *Board) read() (State, error) {
	st := State{Entries: []Entry{}, Items: []Item{}, Inquiries: []Inquiry{}, Profiles: map[string]Profile{}}
	data, err := os.ReadFile(b.path)
	if errors.Is(err, os.ErrNotExist) {
		return st, nil
	}
	if err != nil {
		return st, err
	}
	if err = json.Unmarshal(data, &st); err != nil {
		return st, err
	}
	if st.Profiles == nil {
		return st, errors.New("工作台数据格式异常")
	}
	return st, nil
}
func (b *Board) Read() (State, error) { b.mu.Lock(); defer b.mu.Unlock(); return b.read() }

var ErrUnchanged = errors.New("unchanged")

// Reload inside the lock. A failed operation never exposes partial changes.
func (b *Board) Update(fn func(*State) error) error {
	b.mu.Lock()
	defer b.mu.Unlock()
	st, err := b.read()
	if err != nil {
		return err
	}
	if err = fn(&st); err != nil {
		if errors.Is(err, ErrUnchanged) {
			return nil
		}
		return err
	}
	st.Revision++
	f, err := os.CreateTemp(filepath.Dir(b.path), ".board-*")
	if err != nil {
		return err
	}
	defer os.Remove(f.Name())
	err = json.NewEncoder(f).Encode(st)
	if err == nil {
		err = f.Sync()
	}
	cerr := f.Close()
	if err != nil {
		return err
	}
	if cerr != nil {
		return cerr
	}
	return os.Rename(f.Name(), b.path)
}
func (s *State) Entry(id string) *Entry {
	for i := range s.Entries {
		if s.Entries[i].ID == id {
			return &s.Entries[i]
		}
	}
	return nil
}
func (s *State) Item(id string) *Item {
	for i := range s.Items {
		if s.Items[i].ID == id {
			return &s.Items[i]
		}
	}
	return nil
}
func (s *State) Inquiry(id string) *Inquiry {
	for i := range s.Inquiries {
		if s.Inquiries[i].ID == id {
			return &s.Inquiries[i]
		}
	}
	return nil
}
func (s *State) Policy(task, project string) string {
	for _, key := range []string{"task/" + task, "project/" + project, "global"} {
		if p := s.Profiles[key].Policy; p != "" {
			return p
		}
	}
	return "auto"
}
func ValidPolicy(p string) bool {
	return slices.Contains([]string{"auto", "accept", "commit", "local"}, p)
}
func (i *Item) Move(status, text string) {
	i.Status = status
	i.Updated = time.Now()
	i.Result = text
	i.History = append(i.History, Change{At: i.Updated, Task: i.Task, Message: i.Message, Text: status + " · " + text})
}
func (i *Item) Open() bool {
	return !slices.Contains([]string{"delivered", "closed", "committed"}, i.Status)
}
func (s *State) SaveEntry(e Entry, change Change) error {
	e.Title = strings.TrimSpace(e.Title)
	if e.Title == "" || len([]rune(e.Title)) > 180 || len(e.Detail) > 64000 {
		return errors.New("标题应为 1–180 字，详情不超过 64 KB")
	}
	if !slices.Contains([]string{"feature", "bug", "improvement", "debt", "decision", "knowledge"}, e.Kind) ||
		!slices.Contains([]string{"candidate", "backlog", "planned", "building", "acceptance", "delivered", "released", "paused", "discarded", "merged", "confirmed"}, e.Status) {
		return errors.New("未知类型或状态")
	}
	for _, id := range e.Links {
		if id == e.ID || s.Entry(id) == nil {
			return errors.New("关联记录无效")
		}
	}
	old := s.Entry(e.ID)
	if e.ID != "" && old == nil {
		return errors.New("记录不存在")
	}
	change.At = time.Now()
	if old == nil {
		e.ID = ID("req")
		e.History = []Change{change}
		s.Entries = append([]Entry{e}, s.Entries...)
		return nil
	}
	if e.Title != old.Title || e.Detail != old.Detail || e.Status != old.Status || e.Version != old.Version || !slices.Equal(e.Projects, old.Projects) {
		change.Text += fmt.Sprintf("\n原记录 [%s · %s] %s · %s\n%s", old.Status, old.Version, old.Title, strings.Join(old.Projects, ","), old.Detail)
	}
	e.History = append(old.History, change)
	*old = e
	return nil
}

// Recover only changes interrupted by process exit. Never replay a CLI or Git push.
func (b *Board) Recover() error {
	return b.Update(func(s *State) error {
		dirty := false
		for j := range s.Inquiries {
			q := &s.Inquiries[j]
			if q.Status == "running" || q.Status == "queued" {
				q.Status = "interrupted"
				dirty = true
			}
		}
		for j := range s.Items {
			i := &s.Items[j]
			if slices.Contains([]string{"building", "checking", "delivering"}, i.Status) {
				i.Move("blocked", "服务重启，请核对工作区和远端后再继续")
				dirty = true
			}
		}
		if !dirty {
			return ErrUnchanged
		}
		return nil
	})
}
