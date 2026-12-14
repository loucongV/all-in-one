package daemon

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"time"

	"github.com/loucongV/all-in-one/internal/protocol"
	wb "github.com/loucongV/all-in-one/internal/workboard"
)

type boardJobs struct {
	ctx      context.Context
	cancel   context.CancelFunc
	slots    chan struct{}
	mu       sync.Mutex
	services map[string]*previewService
	ask      func(context.Context, string, string, string) (string, error)
}
type previewService struct {
	URL    string `json:"url"`
	Root   string `json:"root"`
	cancel context.CancelFunc
}

func newBoardJobs() *boardJobs {
	ctx, cancel := context.WithCancel(context.Background())
	return &boardJobs{ctx: ctx, cancel: cancel, slots: make(chan struct{}, 3), services: map[string]*previewService{}}
}
func (s *Server) registerBoardRoutes(mux *http.ServeMux) {
	mux.HandleFunc("GET /api/workboard", s.getBoard)
	mux.HandleFunc("GET /api/workboard/items/{id}", s.itemDetail)
	mux.HandleFunc("POST /api/workboard", s.changeBoard)
}
func (s *Server) getBoard(w http.ResponseWriter, r *http.Request) {
	state, err := s.board.Read()
	if err != nil {
		writeErr(w, 500, err)
		return
	}
	s.jobs.mu.Lock()
	services := make(map[string]string)
	for id, svc := range s.jobs.services {
		services[id] = svc.URL
	}
	s.jobs.mu.Unlock()
	writeJSON(w, 200, struct {
		wb.State
		Services map[string]string `json:"services"`
	}{state, services})
}

type boardAction struct {
	Action   string     `json:"action"`
	Revision int        `json:"revision"`
	ID       string     `json:"id"`
	Text     string     `json:"text"`
	Policy   string     `json:"policy"`
	Task     string     `json:"task"`
	Projects []string   `json:"projects"`
	Mode     string     `json:"mode"`
	Profile  wb.Profile `json:"profile"`
	Entry    wb.Entry   `json:"entry"`
}

func (s *Server) validProjects(ids []string) error {
	seen := map[string]bool{}
	for _, id := range ids {
		if _, ok := s.store.GetProject(id); !ok || seen[id] {
			return errors.New("项目不存在或重复")
		}
		seen[id] = true
	}
	return nil
}
func (s *Server) changeBoard(w http.ResponseWriter, r *http.Request) {
	var a boardAction
	if err := json.NewDecoder(http.MaxBytesReader(w, r.Body, 256<<10)).Decode(&a); err != nil {
		writeErr(w, 400, err)
		return
	}
	if a.Task != "" {
		if t, ok := s.store.GetTask(a.Task); !ok || t.Archived {
			writeErr(w, 409, errors.New("来源会话已关闭"))
			return
		}
	}
	var after func()
	err := s.board.Update(func(st *wb.State) error {
		if st.Revision != a.Revision {
			return errors.New("工作台有更新，请刷新再操作")
		}
		switch a.Action {
		case "entry":
			if err := s.validProjects(a.Entry.Projects); err != nil {
				return err
			}
			if a.Text == "" {
				a.Text = "更新记录 · " + a.Entry.Status
			}
			return st.SaveEntry(a.Entry, wb.Change{Task: a.Task, Text: a.Text})
		case "profile":
			p := a.Profile
			if p.Policy != "" && !wb.ValidPolicy(p.Policy) {
				return errors.New("交付策略无效")
			}
			if strings.HasPrefix(a.ID, "project/") {
				id := strings.TrimPrefix(a.ID, "project/")
				if err := s.validProjects(append([]string{id}, p.Depends...)); err != nil {
					return err
				}
				if !slices.Contains([]string{"", "codex", "agy", "claude"}, p.Agent) {
					return errors.New("助手无效")
				}
			} else {
				if a.ID != "global" && (a.Task == "" || a.ID != "task/"+a.Task) {
					return errors.New("配置范围无效")
				}
				p = wb.Profile{Policy: p.Policy}
			}
			st.Profiles[a.ID] = p
		case "ask", "retry":
			if a.Action == "retry" {
				q := st.Inquiry(a.ID)
				if q == nil || q.Status == "queued" || q.Status == "running" {
					return errors.New("当前不可重试")
				}
				a.Projects = q.Projects
				a.Text = q.Topic
				a.Mode = q.Mode
				a.Task = q.Task
			}
			q, err := s.enqueueInquiry(st, a.Task, a.Text, a.Mode, a.Projects)
			if err != nil {
				return err
			}
			after = func() { go s.runInquiry(q) }
		case "start", "stop":
			item := st.Item(a.ID)
			if item == nil {
				return errors.New("找不到工作项")
			}
			return s.preview(*item, st.Profiles["project/"+item.Project].Start, a.Action)
		default:
			item := st.Item(a.ID)
			if item == nil {
				return errors.New("未知操作或工作项已不存在")
			}
			var err error
			after, err = s.itemAction(st, item, a)
			return err
		}
		return nil
	})
	if err != nil {
		writeErr(w, 409, err)
		return
	}
	if after != nil {
		after()
	}
	s.getBoard(w, r)
}
func (s *Server) boardNotice(task, text string) {
	if task == "" {
		return
	}
	if t, ok := s.store.GetTask(task); ok && !t.Archived {
		s.roomMu.Lock()
		_, err := s.appendRoomMessageLocked(task, protocol.RoomMessage{Kind: protocol.RoomMsgSystem, SenderLabel: "工作台", Content: text})
		s.roomMu.Unlock()
		if err != nil {
			return
		}
		s.notifyRoom(task)
	}
}

// Commands come exclusively from the user's project settings. No agent text is executed.
func (s *Server) preview(item wb.Item, command, action string) error {
	j := s.jobs
	j.mu.Lock()
	defer j.mu.Unlock()
	if action == "stop" {
		if p := j.services[item.ID]; p != nil {
			p.cancel()
		}
		return nil
	}
	for _, v := range j.services {
		if v.Root == item.Root {
			return errors.New("该工作区已有服务，请先停止")
		}
	}
	if !strings.Contains(command, "{port}") {
		return errors.New("请在项目设置配置带 {port} 的启动命令")
	}
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		return err
	}
	port := fmt.Sprint(ln.Addr().(*net.TCPAddr).Port)
	ln.Close()
	ctx, cancel := context.WithCancel(j.ctx)
	cmd := exec.CommandContext(ctx, "sh", "-c", strings.ReplaceAll(command, "{port}", port))
	cmd.Dir = item.Root
	cmd.Env = append(os.Environ(), "PORT="+port, "AIO_WORK_ITEM="+item.ID)
	isolateBoardCommand(cmd)
	file, err := os.OpenFile(filepath.Join(s.store.HomeDir(), item.ID+".log"), os.O_CREATE|os.O_WRONLY|os.O_TRUNC, 0600)
	if err != nil {
		cancel()
		return err
	}
	defer file.Close()
	cmd.Stdout = file
	cmd.Stderr = file
	if err = cmd.Start(); err != nil {
		cancel()
		return err
	}
	svc := &previewService{URL: "http://127.0.0.1:" + port, Root: item.Root, cancel: cancel}
	j.services[item.ID] = svc
	go func() {
		err := cmd.Wait()
		j.mu.Lock()
		delete(j.services, item.ID)
		j.mu.Unlock()
		if err != nil && ctx.Err() == nil {
			s.boardNotice(item.Task, "预览服务退出，请检查 "+file.Name())
		}
		cancel()
	}()
	return nil
}

func (s *Server) enqueueInquiry(st *wb.State, task, topic, mode string, ids []string) (wb.Inquiry, error) {
	q := wb.Inquiry{ID: wb.ID("ask"), Task: task, Topic: strings.TrimSpace(topic), Mode: mode, Projects: ids, Status: "queued", Replies: []wb.Reply{}, Updated: time.Now()}
	if len(ids) == 0 || len(ids) > 6 || q.Topic == "" || len(q.Topic) > 12000 || !slices.Contains([]string{"consult", "discuss", "review", "plan"}, mode) {
		return q, errors.New("请填写问题并选择 1–6 个项目")
	}
	if err := s.validProjects(ids); err != nil {
		return q, err
	}
	st.Inquiries = append([]wb.Inquiry{q}, st.Inquiries...)
	return q, nil
}

func (s *Server) itemDetail(w http.ResponseWriter, r *http.Request) {
	st, err := s.board.Read()
	if err != nil {
		writeErr(w, 500, err)
		return
	}
	i := st.Item(r.PathValue("id"))
	if i == nil {
		writeErr(w, 404, errors.New("工作项不存在"))
		return
	}
	var text strings.Builder
	switch r.URL.Query().Get("view") {
	case "diff":
		for _, repo := range i.Repos {
			diff, err := wb.Diff(r.Context(), repo)
			if err != nil {
				writeErr(w, 409, err)
				return
			}
			if diff != "" {
				fmt.Fprintf(&text, "%s · %s\n%s\n", repo.Path, repo.Branch, diff)
			}
		}
	default:
		name := i.ID + ".log"
		if r.URL.Query().Get("view") == "check" {
			name = i.ID + "-check.log"
		}
		f, err := os.Open(filepath.Join(s.store.HomeDir(), name))
		if err != nil {
			writeErr(w, 404, errors.New("尚无日志，请先执行验证或启动预览"))
			return
		}
		defer f.Close()
		if stat, err := f.Stat(); err == nil && stat.Size() > 48000 {
			if _, err = f.Seek(-48000, 2); err != nil {
				writeErr(w, 500, err)
				return
			}
		}
		if _, err = io.Copy(&text, io.LimitReader(f, 48000)); err != nil {
			writeErr(w, 500, err)
			return
		}
	}
	writeJSON(w, 200, map[string]string{"text": trimTraceOutput(text.String(), 120000)})
}
