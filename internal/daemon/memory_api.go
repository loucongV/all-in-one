package daemon

import (
	"encoding/json"
	"net/http"
	"strings"
	"time"

	"github.com/loucongV/all-in-one/internal/memory"
	"github.com/loucongV/all-in-one/internal/protocol"
)

func (s *Server) registerMemoryRoutes(mux *http.ServeMux) {
	mux.HandleFunc("GET /api/memories", s.handleListMemories)
	mux.HandleFunc("POST /api/memories", s.handleSaveMemory)
	mux.HandleFunc("DELETE /api/memories/{id}", s.handleDeleteMemory)
}

func (s *Server) handleListMemories(w http.ResponseWriter, r *http.Request) {
	q := r.URL.Query()
	items, err := s.memory.List(memory.Filter{
		Scope:     memory.Scope(strings.TrimSpace(q.Get("scope"))),
		ProjectID: strings.TrimSpace(q.Get("project_id")),
		TaskID:    strings.TrimSpace(q.Get("task_id")),
		Role:      strings.TrimSpace(q.Get("role")),
		Query:     strings.TrimSpace(q.Get("q")),
	})
	if err != nil {
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"items": items})
}

func (s *Server) handleSaveMemory(w http.ResponseWriter, r *http.Request) {
	var item memory.Item
	if err := json.NewDecoder(r.Body).Decode(&item); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	saved, err := s.memory.Save(item)
	if err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	s.broadcast(protocol.DaemonEvent{Type: "state_changed", Msg: "memory", At: time.Now()})
	writeJSON(w, http.StatusOK, saved)
}

func (s *Server) handleDeleteMemory(w http.ResponseWriter, r *http.Request) {
	id := strings.TrimSpace(r.PathValue("id"))
	if err := s.memory.Delete(id); err != nil {
		writeErr(w, http.StatusNotFound, err)
		return
	}
	s.broadcast(protocol.DaemonEvent{Type: "state_changed", Msg: "memory", At: time.Now()})
	writeJSON(w, http.StatusOK, map[string]bool{"deleted": true})
}
