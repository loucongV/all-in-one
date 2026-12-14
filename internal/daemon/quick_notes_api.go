package daemon

import (
	"encoding/json"
	"net/http"
	"os"
	"path/filepath"
	"sort"
	"sync"
)

type quickNoteItemDTO struct {
	ID        string `json:"id"`
	Title     string `json:"title"`
	Content   string `json:"content"`
	Pinned    bool   `json:"pinned,omitempty"`
	UpdatedAt int64  `json:"updated_at"`
}

type quickNotesPayload struct {
	Items      []quickNoteItemDTO `json:"items"`
	Scratchpad string             `json:"scratchpad"`
}

var quickNotesFileMu sync.Mutex

func (s *Server) quickNotesPath() string {
	home := s.store.HomeDir()
	if home == "" {
		if uh, err := os.UserHomeDir(); err == nil {
			home = filepath.Join(uh, ".aio")
		}
	}
	return filepath.Join(home, "quick-notes.json")
}

func (s *Server) handleGetQuickNotes(w http.ResponseWriter, r *http.Request) {
	quickNotesFileMu.Lock()
	defer quickNotesFileMu.Unlock()

	out := quickNotesPayload{Items: []quickNoteItemDTO{}}
	raw, err := os.ReadFile(s.quickNotesPath())
	if err == nil && len(raw) > 0 {
		var parsed quickNotesPayload
		if json.Unmarshal(raw, &parsed) == nil {
			if parsed.Items != nil {
				out.Items = parsed.Items
			}
			out.Scratchpad = parsed.Scratchpad
		}
	}
	sort.SliceStable(out.Items, func(i, j int) bool {
		if out.Items[i].Pinned != out.Items[j].Pinned {
			return out.Items[i].Pinned
		}
		return out.Items[i].UpdatedAt > out.Items[j].UpdatedAt
	})
	writeJSON(w, http.StatusOK, out)
}

func (s *Server) handleSaveQuickNotes(w http.ResponseWriter, r *http.Request) {
	var req quickNotesPayload
	if err := json.NewDecoder(http.MaxBytesReader(w, r.Body, 2*1024*1024)).Decode(&req); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	if req.Items == nil {
		req.Items = []quickNoteItemDTO{}
	}

	quickNotesFileMu.Lock()
	defer quickNotesFileMu.Unlock()

	p := s.quickNotesPath()
	if err := os.MkdirAll(filepath.Dir(p), 0o755); err != nil {
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	raw, err := json.MarshalIndent(req, "", "  ")
	if err != nil {
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	tmp := p + ".tmp"
	if err := os.WriteFile(tmp, raw, 0o600); err != nil {
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	if err := os.Rename(tmp, p); err != nil {
		_ = os.Remove(tmp)
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"ok": true, "count": len(req.Items)})
}
