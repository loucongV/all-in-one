package daemon

import (
	"crypto/rand"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"time"

	"github.com/charmbracelet/x/ansi"
	"github.com/loucongV/all-in-one/internal/protocol"
	"github.com/loucongV/all-in-one/internal/transcript"
)

const maxClipboardImageBytes = 15 * 1024 * 1024 // 15MB

func (s *Server) registerTerminalEnhancementRoutes(mux *http.ServeMux) {
	mux.HandleFunc("GET /api/sessions/{id}/ports", s.handleSessionPorts)
	mux.HandleFunc("POST /api/terminals/{id}/send-input", s.handleSendTerminalInput)
	mux.HandleFunc("GET /api/clipboard/image", s.handleGetClipboardImage)
	mux.HandleFunc("GET /api/fs/image", s.handleServeImageFile)
	mux.HandleFunc("POST /api/clipboard/image", s.handleSaveClipboardImage)
	mux.HandleFunc("DELETE /api/clipboard/image", s.handleDeleteClipboardImage)
	mux.HandleFunc("GET /api/runs/{id}/telemetry", s.handleRunTelemetry)
	mux.HandleFunc("GET /api/runs/{id}/chat", s.handleRunChat)
}

func (s *Server) handleRunChat(w http.ResponseWriter, r *http.Request) {
	id := strings.TrimSpace(r.PathValue("id"))
	run, ok := s.store.GetRun(id)
	if !ok {
		writeErr(w, http.StatusNotFound, errors.New("run not found"))
		return
	}
	limit := 80
	if rawLim := strings.TrimSpace(r.URL.Query().Get("limit")); rawLim != "" {
		if n, err := strconv.Atoi(rawLim); err == nil && n > 0 && n <= 300 {
			limit = n
		}
	}
	userHome, _ := os.UserHomeDir()
	chat := transcript.ReadChat(userHome, run.Agent, run.WorktreePath, run.SessionID, limit)

	sess, ptyOK := s.pty.Get(id)
	ptyActive := ptyOK && !sess.IsClosed()
	liveTail := ""
	if ptyActive && (run.Status == protocol.StatusRunning || run.Status == protocol.StatusWaitingInput || run.Status == protocol.StatusStarting || !chat.Available) {
		frame := sess.SnapshotScreen()
		plain := ansi.Strip(frame.ANSI)
		rawLines := strings.Split(strings.ReplaceAll(plain, "\r\n", "\n"), "\n")
		var nonEmpty []string
		for _, ln := range rawLines {
			t := strings.TrimRight(ln, " \t\r")
			if strings.TrimSpace(t) != "" {
				nonEmpty = append(nonEmpty, t)
			}
		}
		if len(nonEmpty) > 14 {
			nonEmpty = nonEmpty[len(nonEmpty)-14:]
		}
		liveTail = strings.Join(nonEmpty, "\n")
	}

	writeJSON(w, http.StatusOK, map[string]any{
		"available":     chat.Available,
		"agent":         chat.Agent,
		"session_id":    chat.SessionID,
		"model":         chat.Model,
		"status":        run.Status,
		"status_detail": run.StatusDetail,
		"pty_active":    ptyActive,
		"messages":      chat.Messages,
		"total_count":   chat.TotalCount,
		"updated_at":    chat.UpdatedAt,
		"live_tail":     liveTail,
	})
}

func (s *Server) handleGetClipboardImage(w http.ResponseWriter, r *http.Request) {
	target := strings.TrimSpace(r.URL.Query().Get("path"))
	cleaned, ok := transcript.CleanClipImagePath(s.store.HomeDir(), target)
	if !ok {
		writeErr(w, http.StatusBadRequest, errors.New("invalid clipboard image path"))
		return
	}
	raw, err := os.ReadFile(cleaned)
	if err != nil {
		if os.IsNotExist(err) {
			writeErr(w, http.StatusNotFound, errors.New("image not found"))
			return
		}
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	ct := "image/png"
	switch strings.ToLower(filepath.Ext(cleaned)) {
	case ".jpg", ".jpeg":
		ct = "image/jpeg"
	case ".webp":
		ct = "image/webp"
	case ".gif":
		ct = "image/gif"
	}
	w.Header().Set("Content-Type", ct)
	w.Header().Set("Cache-Control", "private, max-age=3600")
	w.WriteHeader(http.StatusOK)
	_, _ = w.Write(raw)
}

func (s *Server) handleServeImageFile(w http.ResponseWriter, r *http.Request) {
	rawPath := strings.TrimSpace(r.URL.Query().Get("path"))
	root := strings.TrimSpace(r.URL.Query().Get("root"))
	if rawPath == "" {
		writeErr(w, http.StatusBadRequest, errors.New("path is required"))
		return
	}
	target := rawPath
	if !filepath.IsAbs(target) && root != "" {
		target = filepath.Join(root, target)
	}
	cleaned := filepath.Clean(target)
	ext := strings.ToLower(filepath.Ext(cleaned))
	var ct string
	switch ext {
	case ".png":
		ct = "image/png"
	case ".jpg", ".jpeg":
		ct = "image/jpeg"
	case ".webp":
		ct = "image/webp"
	case ".gif":
		ct = "image/gif"
	case ".svg":
		ct = "image/svg+xml"
	default:
		writeErr(w, http.StatusBadRequest, errors.New("unsupported image extension"))
		return
	}
	fi, err := os.Stat(cleaned)
	if err != nil {
		if os.IsNotExist(err) {
			writeErr(w, http.StatusNotFound, errors.New("image not found"))
			return
		}
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	if fi.IsDir() || fi.Size() > 20*1024*1024 {
		writeErr(w, http.StatusBadRequest, errors.New("invalid or oversized image file"))
		return
	}
	raw, err := os.ReadFile(cleaned)
	if err != nil {
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	w.Header().Set("Content-Type", ct)
	w.Header().Set("Cache-Control", "private, max-age=300")
	w.WriteHeader(http.StatusOK)
	_, _ = w.Write(raw)
}

func (s *Server) handleRunTelemetry(w http.ResponseWriter, r *http.Request) {
	id := strings.TrimSpace(r.PathValue("id"))
	run, ok := s.store.GetRun(id)
	if !ok {
		writeErr(w, http.StatusNotFound, errors.New("run not found"))
		return
	}
	userHome, _ := os.UserHomeDir()
	tel := transcript.InspectRun(userHome, run.Agent, run.WorktreePath, run.SessionID)
	if s.proto != nil && run.ExecMode == "structured" {
		snap := s.proto.Snapshot(run, 0)
		if snap.Usage != nil && snap.Usage.ContextWindow > 0 && tel.ContextPct == 0 {
			used := snap.Usage.InputTokens
			if used == 0 {
				used = snap.Usage.TotalTokens
			}
			tel.ContextUsed = used
			tel.ContextWindow = snap.Usage.ContextWindow
			tel.ContextPct = float64(used) * 100.0 / float64(snap.Usage.ContextWindow)
		}
	}
	writeJSON(w, http.StatusOK, tel)
}

func (s *Server) handleSessionPorts(w http.ResponseWriter, r *http.Request) {
	id := strings.TrimSpace(r.PathValue("id"))
	if id == "" {
		writeErr(w, http.StatusBadRequest, errors.New("session id is required"))
		return
	}
	ports := s.pty.ListeningPorts(id)
	if ports == nil {
		ports = []int{}
	}
	writeJSON(w, http.StatusOK, map[string]any{
		"session_id": id,
		"ports":      ports,
	})
}

func (s *Server) handleSendTerminalInput(w http.ResponseWriter, r *http.Request) {
	id := strings.TrimSpace(r.PathValue("id"))
	var req struct {
		Text   string `json:"text"`
		Submit bool   `json:"submit"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	sess, ok := s.pty.Get(id)
	if !ok || sess.IsClosed() {
		writeErr(w, http.StatusNotFound, errors.New("terminal session is not active"))
		return
	}
	payload := req.Text
	if req.Submit && !strings.HasSuffix(payload, "\r") && !strings.HasSuffix(payload, "\n") {
		payload += "\r"
	}
	if err := sess.WriteInput([]byte(payload)); err != nil {
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]bool{"ok": true})
}

func (s *Server) handleSaveClipboardImage(w http.ResponseWriter, r *http.Request) {
	r.Body = http.MaxBytesReader(w, r.Body, maxClipboardImageBytes*2)
	var req struct {
		DataBase64 string `json:"data_base64"`
		Mime       string `json:"mime"`
		Filename   string `json:"filename"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	b64 := strings.TrimSpace(req.DataBase64)
	if idx := strings.Index(b64, ","); idx >= 0 && strings.HasPrefix(b64, "data:") {
		b64 = b64[idx+1:]
	}
	if b64 == "" {
		writeErr(w, http.StatusBadRequest, errors.New("data_base64 is required"))
		return
	}
	raw, err := base64.StdEncoding.DecodeString(b64)
	if err != nil {
		writeErr(w, http.StatusBadRequest, fmt.Errorf("invalid base64 image: %w", err))
		return
	}
	if len(raw) > maxClipboardImageBytes {
		writeErr(w, http.StatusRequestEntityTooLarge, errors.New("image exceeds 15MB limit"))
		return
	}

	ext := ".png"
	switch strings.ToLower(strings.TrimSpace(req.Mime)) {
	case "image/jpeg", "image/jpg":
		ext = ".jpg"
	case "image/webp":
		ext = ".webp"
	case "image/gif":
		ext = ".gif"
	}
	if req.Filename != "" {
		if e := strings.ToLower(filepath.Ext(req.Filename)); e == ".png" || e == ".jpg" || e == ".jpeg" || e == ".webp" || e == ".gif" {
			ext = e
		}
	}

	tmpDir := filepath.Join(s.store.HomeDir(), "tmp")
	if err := os.MkdirAll(tmpDir, 0o755); err != nil {
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	pruneOldTempImages(tmpDir, 24*time.Hour)

	var rb [4]byte
	_, _ = rand.Read(rb[:])
	name := fmt.Sprintf("clip-%s-%s%s", time.Now().Format("20060102-150405"), hex.EncodeToString(rb[:]), ext)
	fullPath := filepath.Join(tmpDir, name)
	if err := os.WriteFile(fullPath, raw, 0o600); err != nil {
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{
		"path": fullPath,
		"size": len(raw),
	})
}

func (s *Server) handleDeleteClipboardImage(w http.ResponseWriter, r *http.Request) {
	target := strings.TrimSpace(r.URL.Query().Get("path"))
	if target == "" {
		var req struct {
			Path string `json:"path"`
		}
		if r.Body != nil {
			_ = json.NewDecoder(r.Body).Decode(&req)
			target = strings.TrimSpace(req.Path)
		}
	}
	if target == "" {
		writeErr(w, http.StatusBadRequest, errors.New("path is required"))
		return
	}
	tmpDir := filepath.Clean(filepath.Join(s.store.HomeDir(), "tmp"))
	cleaned := filepath.Clean(target)
	base := filepath.Base(cleaned)
	if filepath.Dir(cleaned) != tmpDir || !strings.HasPrefix(base, "clip-") {
		writeErr(w, http.StatusBadRequest, errors.New("invalid clipboard image path"))
		return
	}
	if err := os.Remove(cleaned); err != nil && !os.IsNotExist(err) {
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]bool{"ok": true})
}

func pruneOldTempImages(dir string, maxAge time.Duration) {
	entries, err := os.ReadDir(dir)
	if err != nil {
		return
	}
	cutoff := time.Now().Add(-maxAge)
	for _, e := range entries {
		if e.IsDir() || !strings.HasPrefix(e.Name(), "clip-") {
			continue
		}
		if fi, err := e.Info(); err == nil && fi.ModTime().Before(cutoff) {
			_ = os.Remove(filepath.Join(dir, e.Name()))
		}
	}
}
