package daemon

import (
	"bytes"
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"sync"
	"syscall"
	"time"

	"github.com/gorilla/websocket"
	"github.com/loucongV/all-in-one/internal/protocol"
)

type Client struct {
	sockPath string
	http     *http.Client
	dialer   *websocket.Dialer

	mu      sync.RWMutex
	homeDir string
}

func NewClient(sockPath string) *Client {
	transport := &http.Transport{
		DialContext: func(ctx context.Context, _, _ string) (net.Conn, error) {
			var d net.Dialer
			return d.DialContext(ctx, "unix", sockPath)
		},
	}
	wsDialer := &websocket.Dialer{
		NetDialContext: func(ctx context.Context, _, _ string) (net.Conn, error) {
			var d net.Dialer
			return d.DialContext(ctx, "unix", sockPath)
		},
		HandshakeTimeout: 3 * time.Second,
	}
	return &Client{
		sockPath: sockPath,
		http:     &http.Client{Transport: transport, Timeout: 15 * time.Second},
		dialer:   wsDialer,
	}
}

type HealthResponse struct {
	MemberModels         bool      `json:"member_models,omitempty"`
	OK                   bool      `json:"ok"`
	PID                  int       `json:"pid"`
	Sock                 string    `json:"sock"`
	Version              string    `json:"version,omitempty"`
	BinFingerprint       string    `json:"bin_fingerprint"`
	BinaryChanged        bool      `json:"binary_changed,omitempty"`
	ActiveRuns           int       `json:"active_runs"`
	ActiveStructuredRuns int       `json:"active_structured_runs,omitempty"`
	PTYHostMode          bool      `json:"pty_host_mode,omitempty"`
	StartedAt            time.Time `json:"started_at,omitempty"`
}

func BinFingerprint(exePath string) string {
	if exePath == "" {
		return ""
	}
	fi, err := os.Stat(exePath)
	if err != nil {
		return ""
	}
	return fmt.Sprintf("%d:%d", fi.Size(), fi.ModTime().UnixNano())
}

func (c *Client) HealthInfo() (HealthResponse, error) {
	ctx, cancel := context.WithTimeout(context.Background(), 500*time.Millisecond)
	defer cancel()
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, "http://daemon/api/health", nil)
	if err != nil {
		return HealthResponse{}, err
	}
	resp, err := c.http.Do(req)
	if err != nil {
		return HealthResponse{}, err
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		return HealthResponse{}, fmt.Errorf("health status %d", resp.StatusCode)
	}
	var info HealthResponse
	if err := json.NewDecoder(resp.Body).Decode(&info); err != nil {
		return HealthResponse{}, err
	}
	return info, nil
}

func (c *Client) Health() error {
	_, err := c.HealthInfo()
	return err
}

// EnsureDaemon pings the daemon and auto-spawns a detached `aio daemon` if it is not running.
// If the running daemon is from an older binary and has 0 active runs, it restarts seamlessly.
func (c *Client) EnsureDaemon(homeDir string) error {
	c.mu.Lock()
	c.homeDir = homeDir
	c.mu.Unlock()

	if err := os.MkdirAll(homeDir, 0o755); err != nil {
		return err
	}
	// Serialize concurrent daemon start/restart attempts across processes.
	lockPath := filepath.Join(homeDir, "daemon.lock")
	if lf, err := os.OpenFile(lockPath, os.O_CREATE|os.O_RDWR, 0o644); err == nil {
		flockExclusive(lf)
		defer func() {
			flockUnlock(lf)
			_ = lf.Close()
		}()
	}

	exe, err := os.Executable()
	if err != nil {
		return fmt.Errorf("locate executable: %w", err)
	}
	wantFP := BinFingerprint(exe)

	if info, err := c.HealthInfo(); err == nil {
		// Daemon is running & already up-to-date.
		if info.BinFingerprint == wantFP {
			return nil
		}
		// Legacy in-process daemon with active runs: never kill user sessions unprompted.
		if info.ActiveRuns > 0 && !info.PTYHostMode {
			return nil
		}
		// Either idle daemon, OR modern decoupled pty-host daemon (zero-kill hot reload!).
		oldPID := info.PID
		if info.PTYHostMode {
			_ = c.ShutdownDetach()
		} else {
			_ = c.Shutdown()
		}
		waitDown := time.Now().Add(3 * time.Second)
		for time.Now().Before(waitDown) {
			alive := processAlive(oldPID)
			if !alive && c.Health() != nil {
				break
			}
			time.Sleep(50 * time.Millisecond)
		}
	}

	logFile, err := os.OpenFile(filepath.Join(homeDir, "daemon.log"), os.O_CREATE|os.O_WRONLY|os.O_APPEND, 0o644)
	if err != nil {
		return err
	}

	cmd := exec.Command(exe, "daemon", "--sock", c.sockPath)
	cmd.Stdout = logFile
	cmd.Stderr = logFile
	detachDaemonCmd(cmd)
	if err := cmd.Start(); err != nil {
		_ = logFile.Close()
		return fmt.Errorf("start daemon: %w", err)
	}
	_ = logFile.Close()

	deadline := time.Now().Add(4 * time.Second)
	for time.Now().Before(deadline) {
		if err := c.Health(); err == nil {
			return nil
		}
		time.Sleep(80 * time.Millisecond)
	}
	return errors.New("timed out waiting for aio daemon to start")
}

func (c *Client) getHomeDir() string {
	c.mu.RLock()
	defer c.mu.RUnlock()
	return c.homeDir
}

func isDaemonUnreachable(err error) bool {
	if err == nil {
		return false
	}
	return errors.Is(err, os.ErrNotExist) ||
		errors.Is(err, syscall.ENOENT) ||
		errors.Is(err, syscall.ECONNREFUSED)
}

func (c *Client) doJSON(method, path string, in any, out any) error {
	var rawBody []byte
	if in != nil {
		var err error
		rawBody, err = json.Marshal(in)
		if err != nil {
			return err
		}
	}

	sendOnce := func() (*http.Response, error) {
		var body io.Reader
		if rawBody != nil {
			body = bytes.NewReader(rawBody)
		}
		req, err := http.NewRequest(method, "http://daemon"+path, body)
		if err != nil {
			return nil, err
		}
		if rawBody != nil {
			req.Header.Set("Content-Type", "application/json")
		}
		return c.http.Do(req)
	}

	resp, err := sendOnce()
	if err != nil && isDaemonUnreachable(err) && path != "/api/shutdown" && path != "/api/health" {
		if hd := c.getHomeDir(); hd != "" {
			if ensureErr := c.EnsureDaemon(hd); ensureErr == nil {
				resp, err = sendOnce()
			}
		}
	}
	if err != nil {
		return err
	}
	defer resp.Body.Close()

	respBytes, err := io.ReadAll(resp.Body)
	if err != nil {
		return err
	}
	if resp.StatusCode >= 400 {
		var apiErr struct {
			Error string `json:"error"`
		}
		if json.Unmarshal(respBytes, &apiErr) == nil && apiErr.Error != "" {
			return errors.New(apiErr.Error)
		}
		return fmt.Errorf("daemon HTTP %d: %s", resp.StatusCode, string(respBytes))
	}
	if out != nil && len(respBytes) > 0 {
		return json.Unmarshal(respBytes, out)
	}
	return nil
}

func (c *Client) State() (protocol.StateSnapshot, error) {
	var snap protocol.StateSnapshot
	err := c.doJSON(http.MethodGet, "/api/state", nil, &snap)
	return snap, err
}

func (c *Client) AddProject(req protocol.AddProjectRequest) (protocol.Project, error) {
	var proj protocol.Project
	err := c.doJSON(http.MethodPost, "/api/projects", req, &proj)
	return proj, err
}

func (c *Client) DeleteProject(id string, cleanSession ...bool) error {
	path := "/api/projects/" + id
	if len(cleanSession) > 0 && cleanSession[0] {
		path += "?clean_session=1"
	}
	return c.doJSON(http.MethodDelete, path, nil, nil)
}

func (c *Client) CreateTask(req protocol.CreateTaskRequest) (protocol.CreateTaskResponse, error) {
	var resp protocol.CreateTaskResponse
	err := c.doJSON(http.MethodPost, "/api/tasks", req, &resp)
	return resp, err
}

func (c *Client) RenameTask(id, title string) (protocol.Task, error) {
	var task protocol.Task
	err := c.doJSON(http.MethodPatch, "/api/tasks/"+id, protocol.RenameTaskRequest{Title: title}, &task)
	return task, err
}

func (c *Client) AddTaskRuns(taskID string, req protocol.AddRunsRequest) ([]protocol.Run, error) {
	var runs []protocol.Run
	err := c.doJSON(http.MethodPost, "/api/tasks/"+taskID+"/runs", req, &runs)
	return runs, err
}

func (c *Client) DeleteRun(id string, cleanSession ...bool) error {
	path := "/api/runs/" + id
	if len(cleanSession) > 0 && cleanSession[0] {
		path += "?clean_session=1"
	}
	return c.doJSON(http.MethodDelete, path, nil, nil)
}

func (c *Client) AckRun(id string) error {
	return c.doJSON(http.MethodPost, "/api/runs/"+id+"/ack", nil, nil)
}

func (c *Client) DeleteTask(id string, cleanSession ...bool) error {
	path := "/api/tasks/" + id
	if len(cleanSession) > 0 && cleanSession[0] {
		path += "?clean_session=1"
	}
	return c.doJSON(http.MethodDelete, path, nil, nil)
}

func (c *Client) TaskDiff(id string) (protocol.TaskDiffResponse, error) {
	var resp protocol.TaskDiffResponse
	err := c.doJSON(http.MethodGet, "/api/tasks/"+id+"/diff", nil, &resp)
	return resp, err
}

func (c *Client) AdoptTask(id string, req protocol.AdoptTaskRequest) (protocol.AdoptTaskResponse, error) {
	var resp protocol.AdoptTaskResponse
	err := c.doJSON(http.MethodPost, "/api/tasks/"+id+"/adopt", req, &resp)
	return resp, err
}

func (c *Client) EnsureShell(dir string) (protocol.EnsureShellResponse, error) {
	var resp protocol.EnsureShellResponse
	err := c.doJSON(http.MethodPost, "/api/shell/ensure", protocol.EnsureShellRequest{
		Dir: dir,
	}, &resp)
	return resp, err
}

func (c *Client) SyncProxyEnv() error {
	return c.doJSON(http.MethodPost, "/api/env/sync", protocol.EnvSyncRequest{
		Proxy: CaptureProxyEnv(),
		Path:  os.Getenv("PATH"),
	}, nil)
}

func (c *Client) UpdateProxyConfig(cfg protocol.ProxyConfig) (protocol.ProxyConfig, error) {
	var saved protocol.ProxyConfig
	err := c.doJSON(http.MethodPut, "/api/config/proxy", cfg, &saved)
	return saved, err
}

func (c *Client) SetAgentBinary(name, binPath string) error {
	return c.doJSON(http.MethodPost, "/api/agents/binary", protocol.SetAgentBinaryRequest{
		Name: name,
		Path: binPath,
	}, nil)
}

func (c *Client) Shutdown() error {
	return c.doJSON(http.MethodPost, "/api/shutdown", nil, nil)
}

// ShutdownDetach stops the daemon control plane while leaving all decoupled
// `aio pty-host` Agent & Shell processes alive for seamless reattach.
func (c *Client) ShutdownDetach() error {
	return c.doJSON(http.MethodPost, "/api/shutdown?detach=1", nil, nil)
}

// ReloadDaemon performs a zero-kill control-plane upgrade/restart when the running
// daemon uses decoupled pty-host mode, returning the new daemon's HealthResponse.
func (c *Client) ReloadDaemon(homeDir string) (HealthResponse, error) {
	if info, err := c.HealthInfo(); err == nil {
		if info.ActiveRuns > 0 && !info.PTYHostMode {
			return HealthResponse{}, fmt.Errorf("当前后台 daemon (pid %d) 为旧版单进程架构且有 %d 个活跃会话，无法无损热重启；请等待空闲后执行 `aio stop-daemon && aio web` 完成一次性升级，之后即可永久无损热重启", info.PID, info.ActiveRuns)
		}
		oldPID := info.PID
		if info.PTYHostMode {
			if err := c.ShutdownDetach(); err != nil {
				return HealthResponse{}, err
			}
		} else {
			if err := c.Shutdown(); err != nil {
				return HealthResponse{}, err
			}
		}
		waitDown := time.Now().Add(4 * time.Second)
		for time.Now().Before(waitDown) {
			if !processAlive(oldPID) && c.Health() != nil {
				break
			}
			time.Sleep(50 * time.Millisecond)
		}
	}
	if err := c.EnsureDaemon(homeDir); err != nil {
		return HealthResponse{}, err
	}
	return c.HealthInfo()
}

func (c *Client) SendHook(req protocol.HookEventRequest) error {
	shortHTTP := &http.Client{
		Transport: c.http.Transport,
		Timeout:   400 * time.Millisecond,
	}
	b, err := json.Marshal(req)
	if err != nil {
		return err
	}
	httpReq, err := http.NewRequest(http.MethodPost, "http://daemon/api/hooks", bytes.NewReader(b))
	if err != nil {
		return err
	}
	httpReq.Header.Set("Content-Type", "application/json")
	resp, err := shortHTTP.Do(httpReq)
	if err != nil {
		return err
	}
	defer resp.Body.Close()
	return nil
}

func (c *Client) ConnectPTY(runID string, raw bool) (*websocket.Conn, error) {
	u := fmt.Sprintf("ws://daemon/ws/runs/%s/pty", runID)
	if raw {
		u += "?mode=raw"
	}
	conn, _, err := c.dialer.Dial(u, nil)
	if err != nil && isDaemonUnreachable(err) {
		if hd := c.getHomeDir(); hd != "" {
			if ensureErr := c.EnsureDaemon(hd); ensureErr == nil {
				conn, _, err = c.dialer.Dial(u, nil)
			}
		}
	}
	return conn, err
}

func SendPTYInput(conn *websocket.Conn, data []byte) error {
	if conn == nil {
		return nil
	}
	return conn.WriteJSON(protocol.PTYMessage{
		Type: "input",
		Data: base64.StdEncoding.EncodeToString(data),
	})
}

func SendPTYPaste(conn *websocket.Conn, text string) error {
	if conn == nil || text == "" {
		return nil
	}
	return conn.WriteJSON(protocol.PTYMessage{
		Type: "paste",
		Data: base64.StdEncoding.EncodeToString([]byte(text)),
	})
}

func SendPTYScroll(conn *websocket.Conn, delta, relX, relY int) error {
	if conn == nil {
		return nil
	}
	return conn.WriteJSON(protocol.PTYMessage{
		Type:  "scroll",
		Delta: delta,
		X:     relX,
		Y:     relY,
	})
}

func SendPTYResize(conn *websocket.Conn, cols, rows int) error {
	if conn == nil {
		return nil
	}
	return conn.WriteJSON(protocol.PTYMessage{
		Type: "resize",
		Cols: cols,
		Rows: rows,
	})
}
