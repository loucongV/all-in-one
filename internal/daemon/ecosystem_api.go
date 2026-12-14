package daemon

import (
	"encoding/json"
	"errors"
	"net/http"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"time"

	"github.com/charmbracelet/x/ansi"
	"github.com/loucongV/all-in-one/internal/extensions"
	"github.com/loucongV/all-in-one/internal/fsapi"
	"github.com/loucongV/all-in-one/internal/handoff"
	"github.com/loucongV/all-in-one/internal/protocol"
	"github.com/loucongV/all-in-one/internal/stats"
)

func (s *Server) registerEcosystemRoutes(mux *http.ServeMux) {
	// Quick Open & External File Preview
	mux.HandleFunc("GET /api/fs/files", s.handleFSFiles)
	mux.HandleFunc("GET /api/fs/external-file", s.handleFSReadExternalFile)

	// Unified Skill & MCP Manager
	mux.HandleFunc("GET /api/extensions/overview", s.handleExtensionsOverview)
	mux.HandleFunc("POST /api/extensions/skills/import", s.handleExtensionsImportSkill)
	mux.HandleFunc("POST /api/extensions/skills/toggle", s.handleExtensionsToggleSkill)
	mux.HandleFunc("DELETE /api/extensions/skills/{name}", s.handleExtensionsRemoveSkill)
	mux.HandleFunc("POST /api/extensions/mcp", s.handleExtensionsUpsertMCP)
	mux.HandleFunc("POST /api/extensions/mcp/toggle", s.handleExtensionsToggleMCP)
	mux.HandleFunc("POST /api/extensions/mcp/test", s.handleExtensionsTestMCP)
	mux.HandleFunc("DELETE /api/extensions/mcp/{name}", s.handleExtensionsRemoveMCP)

	// Cross-Agent Handoff
	mux.HandleFunc("GET /api/handoff/presets", s.handleHandoffPresets)
	mux.HandleFunc("POST /api/handoff/preview", s.handleHandoffPreview)
	mux.HandleFunc("POST /api/handoff/send", s.handleHandoffSend)

	// Usage Trend
	mux.HandleFunc("GET /api/stats/usage", s.handleUsageTrend)

	// Running Workspace Services Discovery & Control
	mux.HandleFunc("GET /api/services", s.handleListServices)
	mux.HandleFunc("POST /api/services/{pid}/stop", s.handleStopService)
}

func (s *Server) extensionsMgr() *extensions.Manager {
	userHome, _ := os.UserHomeDir()
	return extensions.NewManager(s.store.HomeDir(), userHome)
}

func (s *Server) handleFSFiles(w http.ResponseWriter, r *http.Request) {
	root := r.URL.Query().Get("root")
	limit, _ := strconv.Atoi(r.URL.Query().Get("limit"))
	files, err := fsapi.ListAllFiles(root, limit)
	if err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"files": files})
}

func (s *Server) handleFSReadExternalFile(w http.ResponseWriter, r *http.Request) {
	p := r.URL.Query().Get("path")
	file, err := fsapi.ReadExternalFile(p)
	if err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusOK, file)
}

// --- Skill & MCP Handlers ---

func (s *Server) handleExtensionsOverview(w http.ResponseWriter, r *http.Request) {
	mgr := s.extensionsMgr()
	writeJSON(w, http.StatusOK, map[string]any{
		"snapshot":      mgr.Inspect(),
		"mcp_templates": extensions.CuratedMCPTemplates(),
	})
}

func (s *Server) handleExtensionsImportSkill(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Source string `json:"source"` // local path or github url
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	src := strings.TrimSpace(req.Source)
	if src == "" {
		writeErr(w, http.StatusBadRequest, errors.New("source is required"))
		return
	}
	mgr := s.extensionsMgr()
	if strings.HasPrefix(src, "http://") || strings.HasPrefix(src, "https://") || strings.HasPrefix(src, "git@") {
		names, err := mgr.ImportGitHubSkill(r.Context(), src)
		if err != nil {
			writeErr(w, http.StatusBadRequest, err)
			return
		}
		_ = mgr.SyncSkills()
		writeJSON(w, http.StatusOK, map[string]any{"ok": true, "imported": names})
		return
	}
	name, err := mgr.ImportLocalSkill(src)
	if err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	_ = mgr.SyncSkills()
	writeJSON(w, http.StatusOK, map[string]any{"ok": true, "imported": []string{name}})
}

func (s *Server) handleExtensionsToggleSkill(w http.ResponseWriter, r *http.Request) {
	var req struct {
		DirName string `json:"dir_name"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	mgr := s.extensionsMgr()
	enabled, err := mgr.ToggleSkill(req.DirName)
	if err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	_ = mgr.SyncSkills()
	writeJSON(w, http.StatusOK, map[string]any{"ok": true, "enabled": enabled})
}

func (s *Server) handleExtensionsRemoveSkill(w http.ResponseWriter, r *http.Request) {
	mgr := s.extensionsMgr()
	if err := mgr.RemoveSkill(r.PathValue("name")); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	_ = mgr.SyncSkills()
	writeJSON(w, http.StatusOK, map[string]any{"ok": true})
}

func (s *Server) handleExtensionsUpsertMCP(w http.ResponseWriter, r *http.Request) {
	var srv extensions.MCPServer
	if err := json.NewDecoder(r.Body).Decode(&srv); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	mgr := s.extensionsMgr()
	if err := mgr.UpsertMCP(srv); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"ok": true})
}

func (s *Server) handleExtensionsToggleMCP(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Name string `json:"name"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	mgr := s.extensionsMgr()
	enabled, err := mgr.ToggleMCP(req.Name)
	if err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"ok": true, "enabled": enabled})
}

func (s *Server) handleExtensionsTestMCP(w http.ResponseWriter, r *http.Request) {
	var srv extensions.MCPServer
	if err := json.NewDecoder(r.Body).Decode(&srv); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	mgr := s.extensionsMgr()
	res := mgr.TestMCP(r.Context(), srv)
	writeJSON(w, http.StatusOK, res)
}

func (s *Server) handleExtensionsRemoveMCP(w http.ResponseWriter, r *http.Request) {
	mgr := s.extensionsMgr()
	if err := mgr.RemoveMCP(r.PathValue("name")); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"ok": true})
}

// --- Cross-Agent Handoff Handlers ---

func (s *Server) handleHandoffPresets(w http.ResponseWriter, r *http.Request) {
	writeJSON(w, http.StatusOK, map[string]any{"presets": handoff.Presets()})
}

func (s *Server) buildHandoffForRun(sourceRunID, targetAgent, presetID, customNote string) (string, handoff.Summary, protocol.Run, error) {
	run, ok := s.store.GetRun(sourceRunID)
	if !ok {
		return "", handoff.Summary{}, protocol.Run{}, errors.New("source run not found")
	}
	projectName := ""
	if proj, ok := s.store.GetProject(run.ProjectID); ok {
		projectName = proj.Name
	}
	taskTitle := run.TaskID
	taskPrompt := ""
	baseBranch := ""
	baseCommit := ""
	if task, ok := s.store.GetTask(run.TaskID); ok {
		taskTitle = task.Title
		taskPrompt = task.Prompt
		baseBranch = task.BaseBranch
		baseCommit = task.BaseCommit
	}
	screenText := ""
	if sess, ok := s.pty.Get(run.ID); ok {
		screenText = ansi.Strip(sess.SnapshotFullScreen(120).ANSI)
	}
	presets := handoff.Presets()
	chosen := presets[0]
	for _, p := range presets {
		if p.ID == presetID {
			chosen = p
			break
		}
	}
	in := handoff.ContextInput{
		ProjectName:  projectName,
		TaskTitle:    taskTitle,
		TaskPrompt:   taskPrompt,
		SourceAgent:  run.Agent,
		TargetAgent:  targetAgent,
		Branch:       run.Branch,
		BaseBranch:   baseBranch,
		BaseCommit:   baseCommit,
		WorktreePath: run.WorktreePath,
		ScreenTail:   screenText,
		Preset:       chosen,
		ExtraNote:    customNote,
	}
	sum := handoff.CollectAndBuild(in)
	return sum.Brief, sum, run, nil
}

func (s *Server) handleHandoffPreview(w http.ResponseWriter, r *http.Request) {
	var req struct {
		SourceRunID string `json:"source_run_id"`
		TargetAgent string `json:"target_agent"`
		PresetID    string `json:"preset_id"`
		CustomNote  string `json:"custom_note"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	brief, sum, _, err := s.buildHandoffForRun(req.SourceRunID, req.TargetAgent, req.PresetID, req.CustomNote)
	if err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{
		"brief":   brief,
		"summary": sum,
	})
}

func (s *Server) handleHandoffSend(w http.ResponseWriter, r *http.Request) {
	var req struct {
		SourceRunID string `json:"source_run_id"`
		TargetRunID string `json:"target_run_id"`
		TargetAgent string `json:"target_agent"`
		PresetID    string `json:"preset_id"`
		CustomNote  string `json:"custom_note"`
		Brief       string `json:"brief"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	brief := strings.TrimSpace(req.Brief)
	if brief == "" {
		var err error
		brief, _, _, err = s.buildHandoffForRun(req.SourceRunID, req.TargetAgent, req.PresetID, req.CustomNote)
		if err != nil {
			writeErr(w, http.StatusBadRequest, err)
			return
		}
	}
	if req.TargetRunID != "" {
		sess, ok := s.pty.Get(req.TargetRunID)
		if !ok || sess.IsClosed() {
			writeErr(w, http.StatusBadRequest, errors.New("target run is not active"))
			return
		}
		if err := sess.Paste(brief); err != nil {
			writeErr(w, http.StatusInternalServerError, err)
			return
		}
		time.Sleep(120 * time.Millisecond)
		_ = sess.WriteInput([]byte("\r"))
		writeJSON(w, http.StatusOK, map[string]any{"ok": true, "target_run_id": req.TargetRunID, "brief": brief})
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"ok": true, "brief": brief})
}

// --- Stats & Quotas ---

type cachedUsageTrend struct {
	report   stats.UsageTrendReport
	cachedAt time.Time
}

func (s *Server) handleUsageTrend(w http.ResponseWriter, r *http.Request) {
	days := 7
	if raw := strings.TrimSpace(r.URL.Query().Get("days")); raw != "" {
		if n, err := strconv.Atoi(raw); err == nil {
			switch {
			case n <= 7:
				days = 7
			case n <= 14:
				days = 14
			default:
				days = 30
			}
		}
	}
	forceRefresh := r.URL.Query().Get("refresh") == "1" || r.URL.Query().Get("refresh") == "true"

	if !forceRefresh {
		s.usageTrendMu.Lock()
		if s.usageTrendCache != nil {
			if cached, ok := s.usageTrendCache[days]; ok && time.Since(cached.cachedAt) < 20*time.Second {
				s.usageTrendMu.Unlock()
				writeJSON(w, http.StatusOK, cached.report)
				return
			}
		}
		s.usageTrendMu.Unlock()
	}

	snap := s.store.Snapshot(s.registry.ListInfo())
	dirs := stats.DefaultUsageScanDirs()
	if s.store != nil && s.store.HomeDir() != "" {
		dirs.AIORunsDir = filepath.Join(s.store.HomeDir(), "runs")
	}
	rep := stats.BuildUsageTrendReport(snap, days, time.Now(), dirs)

	s.usageTrendMu.Lock()
	if s.usageTrendCache == nil {
		s.usageTrendCache = make(map[int]cachedUsageTrend)
	}
	s.usageTrendCache[days] = cachedUsageTrend{report: rep, cachedAt: time.Now()}
	s.usageTrendMu.Unlock()

	writeJSON(w, http.StatusOK, rep)
}
