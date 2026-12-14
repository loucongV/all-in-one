package daemon

import (
	"context"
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
	"github.com/loucongV/all-in-one/internal/knowledge"
	"github.com/loucongV/all-in-one/internal/lsp"
	"github.com/loucongV/all-in-one/internal/magpie"
	"github.com/loucongV/all-in-one/internal/protocol"
	"github.com/loucongV/all-in-one/internal/stats"
)

func (s *Server) registerEcosystemRoutes(mux *http.ServeMux) {
	// M2 Tail: Quick Open, Symbol Definition, External IDE, Lightweight Language Extensions & LSP Bridge
	mux.HandleFunc("GET /api/fs/files", s.handleFSFiles)
	mux.HandleFunc("GET /api/fs/external-file", s.handleFSReadExternalFile)
	mux.HandleFunc("GET /api/fs/definition", s.handleFSDefinition)
	mux.HandleFunc("POST /api/fs/open-external", s.handleFSOpenExternal)
	mux.HandleFunc("GET /api/lsp/status", s.handleLSPStatus)
	mux.HandleFunc("GET /api/lsp/resolve-root", s.handleLSPResolveRoot)
	mux.HandleFunc("GET /api/lsp/extensions", s.handleLSPExtensionsList)
	mux.HandleFunc("POST /api/lsp/extensions/{id}/install", s.handleLSPExtensionInstall)
	mux.HandleFunc("DELETE /api/lsp/extensions/{id}", s.handleLSPExtensionUninstall)
	mux.HandleFunc("GET /ws/lsp", s.handleLSPWS)

	// Send structured input/comments directly to an active Run PTY
	mux.HandleFunc("POST /api/runs/{id}/send-input", s.handleSendRunInput)

	// Magpie Model Routing
	mux.HandleFunc("GET /api/magpie/overview", s.handleMagpieOverview)
	mux.HandleFunc("POST /api/magpie/provider/preset", s.handleMagpieAddPreset)
	mux.HandleFunc("POST /api/magpie/provider/custom", s.handleMagpieAddCustom)
	mux.HandleFunc("POST /api/magpie/provider/{id}/test", s.handleMagpieTestProvider)
	mux.HandleFunc("DELETE /api/magpie/provider/{id}", s.handleMagpieRemoveProvider)
	mux.HandleFunc("POST /api/magpie/bind", s.handleMagpieBind)
	mux.HandleFunc("POST /api/magpie/redact", s.handleMagpieRedact)
	mux.HandleFunc("POST /api/magpie/sync", s.handleMagpieSync)

	// Unified Skill & MCP Manager
	mux.HandleFunc("GET /api/extensions/overview", s.handleExtensionsOverview)
	mux.HandleFunc("POST /api/extensions/skills/import", s.handleExtensionsImportSkill)
	mux.HandleFunc("POST /api/extensions/skills/toggle", s.handleExtensionsToggleSkill)
	mux.HandleFunc("DELETE /api/extensions/skills/{name}", s.handleExtensionsRemoveSkill)
	mux.HandleFunc("POST /api/extensions/mcp", s.handleExtensionsUpsertMCP)
	mux.HandleFunc("POST /api/extensions/mcp/toggle", s.handleExtensionsToggleMCP)
	mux.HandleFunc("DELETE /api/extensions/mcp/{name}", s.handleExtensionsRemoveMCP)
	mux.HandleFunc("POST /api/extensions/sync", s.handleExtensionsSync)

	// Shared Knowledge Base
	mux.HandleFunc("GET /api/knowledge/overview", s.handleKnowledgeOverview)
	mux.HandleFunc("POST /api/knowledge/local", s.handleKnowledgeAddLocal)
	mux.HandleFunc("POST /api/knowledge/git", s.handleKnowledgeAddGit)
	mux.HandleFunc("POST /api/knowledge/{id}/sync", s.handleKnowledgeSync)
	mux.HandleFunc("POST /api/knowledge/{id}/mount", s.handleKnowledgeToggleMount)
	mux.HandleFunc("DELETE /api/knowledge/{id}", s.handleKnowledgeRemove)

	// Cross-Agent Handoff
	mux.HandleFunc("GET /api/handoff/presets", s.handleHandoffPresets)
	mux.HandleFunc("POST /api/handoff/preview", s.handleHandoffPreview)
	mux.HandleFunc("POST /api/handoff/send", s.handleHandoffSend)

	// Stats & Quotas
	mux.HandleFunc("GET /api/stats", s.handleStats)
	mux.HandleFunc("GET /api/stats/usage", s.handleUsageTrend)

	// Running Workspace Services Discovery & Control
	mux.HandleFunc("GET /api/services", s.handleListServices)
	mux.HandleFunc("POST /api/services/{pid}/stop", s.handleStopService)
}

func (s *Server) extensionsMgr() *extensions.Manager {
	userHome, _ := os.UserHomeDir()
	return extensions.NewManager(s.store.HomeDir(), userHome)
}

func (s *Server) knowledgeMgr() *knowledge.Manager {
	userHome, _ := os.UserHomeDir()
	return knowledge.NewManager(s.store.HomeDir(), userHome)
}

// --- M2 Tail Handlers ---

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

func (s *Server) handleFSDefinition(w http.ResponseWriter, r *http.Request) {
	root := r.URL.Query().Get("root")
	file := r.URL.Query().Get("file")
	symbol := r.URL.Query().Get("symbol")
	lang := r.URL.Query().Get("lang")
	defs, err := fsapi.FindDefinitions(root, file, symbol, lang)
	if err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"definitions": defs})
}

func (s *Server) handleFSOpenExternal(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Root   string `json:"root"`
		Path   string `json:"path"`
		Line   int    `json:"line"`
		Editor string `json:"editor"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	launched, err := fsapi.OpenInExternalIDE(req.Root, req.Path, req.Line, req.Editor)
	if err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"ok": true, "editor": launched})
}

func (s *Server) handleLSPStatus(w http.ResponseWriter, r *http.Request) {
	writeJSON(w, http.StatusOK, map[string]any{
		"servers":    lsp.DetectAvailable(),
		"extensions": s.lspMgr.List(),
	})
}

func (s *Server) handleLSPResolveRoot(w http.ResponseWriter, r *http.Request) {
	root := r.URL.Query().Get("root")
	lang := r.URL.Query().Get("lang")
	fileRel := r.URL.Query().Get("file")
	projectRoot, mavenSettings := s.lspMgr.ResolveProjectRoot(root, fileRel, lang)
	writeJSON(w, http.StatusOK, map[string]any{
		"project_root":   projectRoot,
		"maven_settings": mavenSettings,
	})
}

func (s *Server) handleLSPExtensionsList(w http.ResponseWriter, r *http.Request) {
	writeJSON(w, http.StatusOK, map[string]any{
		"extensions": s.lspMgr.List(),
		"base_dir":   s.lspMgr.BaseDir(),
	})
}

func (s *Server) handleLSPExtensionInstall(w http.ResponseWriter, r *http.Request) {
	id := r.PathValue("id")
	if err := s.lspMgr.StartInstall(id, func() {
		s.broadcast(protocol.DaemonEvent{Type: "lsp_changed", Msg: id, At: time.Now()})
	}); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusAccepted, map[string]any{"ok": true, "id": id, "extensions": s.lspMgr.List()})
}

func (s *Server) handleLSPExtensionUninstall(w http.ResponseWriter, r *http.Request) {
	id := r.PathValue("id")
	if err := s.lspMgr.Uninstall(id); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	s.broadcast(protocol.DaemonEvent{Type: "lsp_changed", Msg: id, At: time.Now()})
	writeJSON(w, http.StatusOK, map[string]any{"ok": true, "id": id, "extensions": s.lspMgr.List()})
}

func (s *Server) handleLSPWS(w http.ResponseWriter, r *http.Request) {
	root := r.URL.Query().Get("root")
	lang := r.URL.Query().Get("lang")
	fileRel := r.URL.Query().Get("file")
	if _, _, _, err := s.lspMgr.LookupForLanguage(lang); err != nil {
		writeErr(w, http.StatusNotFound, err)
		return
	}
	conn, err := upgrader.Upgrade(w, r, nil)
	if err != nil {
		return
	}
	defer conn.Close()
	_ = lsp.BridgeWebSocketWithManager(conn, s.lspMgr, root, fileRel, lang)
}

// --- Send Input / Review Comments to Run PTY ---

func (s *Server) handleSendRunInput(w http.ResponseWriter, r *http.Request) {
	id := r.PathValue("id")
	sess, ok := s.pty.Get(id)
	if !ok || sess.IsClosed() {
		writeErr(w, http.StatusNotFound, errors.New("agent run PTY is not active"))
		return
	}
	var req struct {
		Text   string `json:"text"`
		Submit bool   `json:"submit"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	if req.Text == "" {
		writeErr(w, http.StatusBadRequest, errors.New("text is required"))
		return
	}
	if err := sess.Paste(req.Text); err != nil {
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	if req.Submit {
		time.Sleep(120 * time.Millisecond)
		_ = sess.WriteInput([]byte("\r"))
	}
	writeJSON(w, http.StatusOK, map[string]any{"ok": true})
}

// --- Magpie Handlers ---

func (s *Server) handleMagpieOverview(w http.ResponseWriter, r *http.Request) {
	snap := magpie.Inspect(r.Context())
	writeJSON(w, http.StatusOK, map[string]any{
		"snapshot":  snap,
		"templates": magpie.CuratedTemplates(),
	})
}

func (s *Server) handleMagpieAddPreset(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Preset string `json:"preset"`
		APIKey string `json:"api_key"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	out, err := magpie.AddPresetProvider(r.Context(), req.Preset, req.APIKey)
	if err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"ok": true, "output": out})
}

func (s *Server) handleMagpieAddCustom(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Name    string `json:"name"`
		BaseURL string `json:"base_url"`
		APIKey  string `json:"api_key"`
		Models  string `json:"models"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	out, err := magpie.AddCustomProvider(r.Context(), req.Name, req.BaseURL, req.APIKey, req.Models)
	if err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"ok": true, "output": out})
}

func (s *Server) handleMagpieTestProvider(w http.ResponseWriter, r *http.Request) {
	out, err := magpie.TestProvider(r.Context(), r.PathValue("id"))
	if err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"ok": true, "output": out})
}

func (s *Server) handleMagpieRemoveProvider(w http.ResponseWriter, r *http.Request) {
	out, err := magpie.RemoveProvider(r.Context(), r.PathValue("id"))
	if err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"ok": true, "output": out})
}

func (s *Server) handleMagpieBind(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Agent string `json:"agent"`
		Route string `json:"route"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	out, err := magpie.SetAgentModel(r.Context(), req.Agent, req.Route)
	if err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"ok": true, "output": out})
}

func (s *Server) handleMagpieRedact(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Key     string `json:"key"`
		Enabled bool   `json:"enabled"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	out, err := magpie.SetRedact(r.Context(), req.Key, req.Enabled)
	if err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"ok": true, "output": out})
}

func (s *Server) handleMagpieSync(w http.ResponseWriter, r *http.Request) {
	out, err := magpie.SyncCatalog(r.Context())
	if err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"ok": true, "output": out})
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
	_ = mgr.SyncMCP()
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
	_ = mgr.SyncMCP()
	writeJSON(w, http.StatusOK, map[string]any{"ok": true, "enabled": enabled})
}

func (s *Server) handleExtensionsRemoveMCP(w http.ResponseWriter, r *http.Request) {
	mgr := s.extensionsMgr()
	if err := mgr.RemoveMCP(r.PathValue("name")); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	_ = mgr.SyncMCP()
	writeJSON(w, http.StatusOK, map[string]any{"ok": true})
}

func (s *Server) handleExtensionsSync(w http.ResponseWriter, r *http.Request) {
	mgr := s.extensionsMgr()
	if err := mgr.SyncSkills(); err != nil {
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	if err := mgr.SyncMCP(); err != nil {
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"ok": true})
}

// --- Shared Knowledge Base Handlers ---

func (s *Server) handleKnowledgeOverview(w http.ResponseWriter, r *http.Request) {
	mgr := s.knowledgeMgr()
	writeJSON(w, http.StatusOK, map[string]any{
		"repos": mgr.List(),
	})
}

func (s *Server) handleKnowledgeAddLocal(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Name string `json:"name"`
		Path string `json:"path"`
		Desc string `json:"description"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	repo, err := s.knowledgeMgr().AddLocal(req.Name, req.Path, req.Desc)
	if err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusCreated, repo)
}

func (s *Server) handleKnowledgeAddGit(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Name   string `json:"name"`
		GitURL string `json:"git_url"`
		Desc   string `json:"description"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	repo, err := s.knowledgeMgr().AddGitRepo(r.Context(), req.Name, req.GitURL, req.Desc)
	if err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusCreated, repo)
}

func (s *Server) handleKnowledgeSync(w http.ResponseWriter, r *http.Request) {
	repo, err := s.knowledgeMgr().SyncGitRepo(r.Context(), r.PathValue("id"))
	if err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusOK, repo)
}

func (s *Server) handleKnowledgeToggleMount(w http.ResponseWriter, r *http.Request) {
	var req struct {
		ProjectID  string `json:"project_id"`
		ProjectDir string `json:"project_dir"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	mounted, err := s.knowledgeMgr().ToggleProjectMount(r.PathValue("id"), req.ProjectID, req.ProjectDir)
	if err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"ok": true, "mounted": mounted})
}

func (s *Server) handleKnowledgeRemove(w http.ResponseWriter, r *http.Request) {
	if err := s.knowledgeMgr().Remove(r.PathValue("id")); err != nil {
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

func (s *Server) handleStats(w http.ResponseWriter, r *http.Request) {
	snap := s.store.Snapshot(s.registry.ListInfo())
	snap.Quotas = s.quota.Snapshot()
	report := stats.BuildReport(snap, time.Now())
	ctx, cancel := context.WithTimeout(r.Context(), 2*time.Second)
	defer cancel()
	magpieUsage, hasMagpie := stats.MagpieUsageText(ctx, "7d")
	writeJSON(w, http.StatusOK, map[string]any{
		"report":       report,
		"quotas":       snap.Quotas,
		"magpie_usage": magpieUsage,
		"has_magpie":   hasMagpie,
	})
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
