package daemon

import (
	"bytes"
	"context"
	"encoding/base64"
	"encoding/json"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/gorilla/websocket"
	"github.com/loucongV/all-in-one/internal/adapter"
	"github.com/loucongV/all-in-one/internal/protocol"
	"github.com/loucongV/all-in-one/internal/store"
)

func TestDesktopTCPAuthAndTerminalsLifecycle(t *testing.T) {
	home := t.TempDir()
	st, err := store.Open(home)
	if err != nil {
		t.Fatalf("open store: %v", err)
	}
	sock := filepath.Join(home, "daemon.sock")
	srv := NewServer(st, adapter.DefaultRegistry(), sock, "")
	srv.SetTCPListen("127.0.0.1:0", "secret-desktop-token")

	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	errCh := make(chan error, 1)
	go func() {
		errCh <- srv.Start(ctx)
	}()

	deadline := time.Now().Add(3 * time.Second)
	for srv.TCPAddr() == "" && time.Now().Before(deadline) {
		time.Sleep(15 * time.Millisecond)
	}
	addr := srv.TCPAddr()
	if addr == "" {
		t.Fatalf("TCP listener did not bind in time")
	}
	baseURL := "http://" + addr

	// 1. /api/health works without token and sets CORS for localhost.
	req, _ := http.NewRequest(http.MethodGet, baseURL+"/api/health", nil)
	req.Header.Set("Origin", "http://localhost:5173")
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatalf("health req: %v", err)
	}
	resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("expected 200 on health, got %d", resp.StatusCode)
	}
	if got := resp.Header.Get("Access-Control-Allow-Origin"); got != "http://localhost:5173" {
		t.Fatalf("expected CORS header, got %q", got)
	}

	// 2. Protected route rejects missing/wrong token.
	resp, err = http.Get(baseURL + "/api/terminals")
	if err != nil {
		t.Fatalf("unauth terminals req: %v", err)
	}
	resp.Body.Close()
	if resp.StatusCode != http.StatusUnauthorized {
		t.Fatalf("expected 401 without token, got %d", resp.StatusCode)
	}

	// 3. Create a standalone persistent terminal.
	body, _ := json.Marshal(protocol.CreateTerminalRequest{
		Title: "dev-shell",
		Dir:   home,
		Shell: "/bin/sh",
		Cols:  80,
		Rows:  24,
	})
	req, _ = http.NewRequest(http.MethodPost, baseURL+"/api/terminals", bytes.NewReader(body))
	req.Header.Set("Authorization", "Bearer secret-desktop-token")
	req.Header.Set("Content-Type", "application/json")
	resp, err = http.DefaultClient.Do(req)
	if err != nil {
		t.Fatalf("create terminal: %v", err)
	}
	var created protocol.TerminalSession
	if err := json.NewDecoder(resp.Body).Decode(&created); err != nil {
		t.Fatalf("decode created: %v", err)
	}
	resp.Body.Close()
	if resp.StatusCode != http.StatusCreated || created.ID == "" || !created.Alive {
		t.Fatalf("unexpected create result: status=%d term=%+v", resp.StatusCode, created)
	}

	// 4. Rename terminal.
	renBody, _ := json.Marshal(protocol.RenameTerminalRequest{Title: "api-logs"})
	req, _ = http.NewRequest(http.MethodPatch, baseURL+"/api/terminals/"+created.ID, bytes.NewReader(renBody))
	req.Header.Set("Authorization", "Bearer secret-desktop-token")
	resp, err = http.DefaultClient.Do(req)
	if err != nil {
		t.Fatalf("rename terminal: %v", err)
	}
	resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("expected 200 on rename, got %d", resp.StatusCode)
	}

	// 5. Connect via raw PTY WebSocket using query token and verify I/O.
	wsURL := "ws://" + addr + "/ws/runs/" + created.ID + "/pty?mode=raw&token=secret-desktop-token"
	wsConn, _, err := websocket.DefaultDialer.Dial(wsURL, nil)
	if err != nil {
		t.Fatalf("dial raw pty ws: %v", err)
	}
	defer wsConn.Close()

	if err := wsConn.WriteJSON(protocol.PTYMessage{
		Type: "input",
		Data: base64.StdEncoding.EncodeToString([]byte("echo AIO_M1_OK\n")),
	}); err != nil {
		t.Fatalf("write pty input: %v", err)
	}

	var outBuf strings.Builder
	_ = wsConn.SetReadDeadline(time.Now().Add(3 * time.Second))
	for !strings.Contains(outBuf.String(), "AIO_M1_OK") {
		var msg protocol.PTYMessage
		if err := wsConn.ReadJSON(&msg); err != nil {
			t.Fatalf("read raw pty output before marker (got %q): %v", outBuf.String(), err)
		}
		if msg.Type == "raw" && msg.Data != "" {
			raw, _ := base64.StdEncoding.DecodeString(msg.Data)
			outBuf.Write(raw)
		}
	}

	// 6. Delete terminal cleanly.
	req, _ = http.NewRequest(http.MethodDelete, baseURL+"/api/terminals/"+created.ID, nil)
	req.Header.Set("Authorization", "Bearer secret-desktop-token")
	resp, err = http.DefaultClient.Do(req)
	if err != nil {
		t.Fatalf("delete terminal: %v", err)
	}
	resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("expected 200 on delete, got %d", resp.StatusCode)
	}

	cancel()
	<-errCh
}

func TestParseSSHConfigFileWithIncludes(t *testing.T) {
	dir := t.TempDir()
	confD := filepath.Join(dir, "config.d")
	if err := os.MkdirAll(confD, 0o755); err != nil {
		t.Fatal(err)
	}
	mainCfg := `
# Global defaults
Include config.d/*.conf

Host *
    ServerAliveInterval 60

Host dev-box gpu-node
    HostName 192.0.2.50
    User demo
    Port 2222
    ProxyJump bastion
`
	incCfg := `
Host prod-bastion
    HostName 198.51.100.5
    User ops
    IdentityFile ~/.ssh/id_ed25519
`
	if err := os.WriteFile(filepath.Join(dir, "config"), []byte(mainCfg), 0o600); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(confD, "work.conf"), []byte(incCfg), 0o600); err != nil {
		t.Fatal(err)
	}

	hosts := parseSSHConfigFile(filepath.Join(dir, "config"), dir, map[string]bool{})
	if len(hosts) != 3 {
		t.Fatalf("expected 3 hosts (skipping *), got %d: %+v", len(hosts), hosts)
	}
	if hosts[0].Alias != "prod-bastion" || hosts[0].HostName != "198.51.100.5" || hosts[0].User != "ops" {
		t.Fatalf("unexpected included host: %+v", hosts[0])
	}
	if hosts[1].Alias != "dev-box" || hosts[1].Port != "2222" || hosts[1].ProxyJump != "bastion" {
		t.Fatalf("unexpected dev-box: %+v", hosts[1])
	}
	if hosts[2].Alias != "gpu-node" || hosts[2].HostName != "192.0.2.50" {
		t.Fatalf("unexpected gpu-node: %+v", hosts[2])
	}
}
