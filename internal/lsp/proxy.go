package lsp

import (
	"bufio"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os/exec"
	"strconv"
	"strings"
	"sync"

	"github.com/gorilla/websocket"
	"github.com/loucongV/all-in-one/internal/fsapi"
)

// ServerSpec describes a local Language Server executable supported by aio's LSP bridge.
type ServerSpec struct {
	Language string   `json:"language"`
	Binary   string   `json:"binary"`
	Args     []string `json:"args"`
}

// ServerStatus reports whether a Language Server is installed in PATH.
type ServerStatus struct {
	Language  string `json:"language"`
	Binary    string `json:"binary"`
	Path      string `json:"path,omitempty"`
	Available bool   `json:"available"`
}

var defaultSpecs = []ServerSpec{
	{Language: "go", Binary: "gopls", Args: []string{"serve"}},
	{Language: "typescript", Binary: "typescript-language-server", Args: []string{"--stdio"}},
	{Language: "javascript", Binary: "typescript-language-server", Args: []string{"--stdio"}},
	{Language: "python", Binary: "pyright-langserver", Args: []string{"--stdio"}},
	{Language: "rust", Binary: "rust-analyzer", Args: nil},
	{Language: "java", Binary: "jdtls", Args: nil},
}

// DetectAvailable lists all known Language Servers and their availability in PATH.
func DetectAvailable() []ServerStatus {
	out := make([]ServerStatus, 0, len(defaultSpecs))
	for _, sp := range defaultSpecs {
		p, err := exec.LookPath(sp.Binary)
		out = append(out, ServerStatus{
			Language:  sp.Language,
			Binary:    sp.Binary,
			Path:      p,
			Available: err == nil,
		})
	}
	return out
}

// LookupSpec returns the resolved binary path and args for a Monaco language ID.
func LookupSpec(lang string) (string, []string, error) {
	key := strings.ToLower(strings.TrimSpace(lang))
	for _, sp := range defaultSpecs {
		if sp.Language == key {
			p, err := exec.LookPath(sp.Binary)
			if err != nil {
				return "", nil, fmt.Errorf("language server %q (%s) not found in PATH", sp.Language, sp.Binary)
			}
			return p, sp.Args, nil
		}
	}
	return "", nil, fmt.Errorf("no LSP server configured for language %q", lang)
}

// BridgeWebSocketWithManager resolves the managed/system LSP binary and nearest module root,
// then bridges JSON-RPC stdio frames to the WebSocket.
func BridgeWebSocketWithManager(conn *websocket.Conn, mgr *Manager, workspaceRoot, fileRel, lang string) error {
	absRoot, _, _, err := fsapi.ResolveSafePath(workspaceRoot, "")
	if err != nil {
		return err
	}
	bin, baseArgs, markers, err := mgr.LookupForLanguage(lang)
	if err != nil {
		return err
	}
	projectRoot := FindProjectRoot(absRoot, fileRel, markers)
	args := mgr.LaunchArgs(lang, projectRoot, baseArgs)
	return bridgeProcess(conn, projectRoot, bin, args)
}

// BridgeWebSocket spawns the requested language server in root and proxies LSP JSON-RPC
// messages bidirectionally between stdio (Content-Length framed) and the WebSocket (JSON text frames).
func BridgeWebSocket(conn *websocket.Conn, root, lang string) error {
	absRoot, _, _, err := fsapi.ResolveSafePath(root, "")
	if err != nil {
		return err
	}
	bin, args, err := LookupSpec(lang)
	if err != nil {
		return err
	}
	return bridgeProcess(conn, absRoot, bin, args)
}

func bridgeProcess(conn *websocket.Conn, workDir, bin string, args []string) error {
	cmd := exec.Command(bin, args...)
	cmd.Dir = workDir
	stdin, err := cmd.StdinPipe()
	if err != nil {
		return err
	}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		return err
	}
	if err := cmd.Start(); err != nil {
		return fmt.Errorf("start %s: %w", bin, err)
	}

	var closeOnce sync.Once
	cleanup := func() {
		closeOnce.Do(func() {
			_ = stdin.Close()
			if cmd.Process != nil {
				_ = cmd.Process.Kill()
			}
			_ = cmd.Wait()
		})
	}
	defer cleanup()

	var wsMu sync.Mutex
	errCh := make(chan error, 2)

	// LSP stdout -> WebSocket
	go func() {
		reader := bufio.NewReaderSize(stdout, 64*1024)
		for {
			payload, err := ReadLSPFrame(reader)
			if err != nil {
				errCh <- err
				return
			}
			wsMu.Lock()
			werr := conn.WriteMessage(websocket.TextMessage, payload)
			wsMu.Unlock()
			if werr != nil {
				errCh <- werr
				return
			}
		}
	}()

	// WebSocket -> LSP stdin
	go func() {
		for {
			_, msg, err := conn.ReadMessage()
			if err != nil {
				errCh <- err
				return
			}
			if !json.Valid(msg) {
				continue
			}
			if err := WriteLSPFrame(stdin, msg); err != nil {
				errCh <- err
				return
			}
		}
	}()

	return <-errCh
}

// WriteLSPFrame writes a single Content-Length framed JSON-RPC message to w.
func WriteLSPFrame(w io.Writer, payload []byte) error {
	header := fmt.Sprintf("Content-Length: %d\r\n\r\n", len(payload))
	if _, err := io.WriteString(w, header); err != nil {
		return err
	}
	_, err := w.Write(payload)
	return err
}

// ReadLSPFrame reads a single Content-Length framed JSON-RPC message from r.
func ReadLSPFrame(r *bufio.Reader) ([]byte, error) {
	contentLen := -1
	for {
		line, err := r.ReadString('\n')
		if err != nil {
			return nil, err
		}
		trimmed := strings.TrimRight(line, "\r\n")
		if trimmed == "" {
			break
		}
		k, v, ok := strings.Cut(trimmed, ":")
		if ok && strings.EqualFold(strings.TrimSpace(k), "Content-Length") {
			n, err := strconv.Atoi(strings.TrimSpace(v))
			if err == nil && n >= 0 {
				contentLen = n
			}
		}
	}
	if contentLen < 0 {
		return nil, errors.New("missing Content-Length header in LSP stream")
	}
	if contentLen > 32*1024*1024 {
		return nil, fmt.Errorf("LSP frame too large: %d bytes", contentLen)
	}
	buf := make([]byte, contentLen)
	if _, err := io.ReadFull(r, buf); err != nil {
		return nil, err
	}
	return buf, nil
}
