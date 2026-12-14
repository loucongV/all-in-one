package daemon

import (
	"errors"
	"fmt"
	"io"
	"net/http"
	"os"
	"path/filepath"
	"strings"

	"github.com/loucongV/all-in-one/internal/protocol"
)

const (
	defaultStandardsBudgetRunes = 1400
	maxStandardFileBytes        = 64 * 1024
)

var defaultProjectStandardCandidates = []string{
	"AGENTS.md",
	"CLAUDE.md",
	"docs/UI-SYSTEM.md",
	".cursorrules",
	".github/copilot-instructions.md",
}

func cleanStandardRelPath(raw string) (string, bool) {
	trimmed := strings.TrimSpace(strings.ReplaceAll(raw, "\\", "/"))
	if trimmed == "" || strings.HasPrefix(trimmed, "/") {
		return "", false
	}
	cleaned := filepath.ToSlash(filepath.Clean(trimmed))
	if cleaned == "." || cleaned == ".." || strings.HasPrefix(cleaned, "../") || strings.Contains(cleaned, "/../") {
		return "", false
	}
	return cleaned, true
}

func normalizeStandardsFiles(raw []string) []string {
	seen := make(map[string]bool, len(raw))
	out := make([]string, 0, len(raw))
	for _, entry := range raw {
		rel, ok := cleanStandardRelPath(entry)
		if !ok || seen[rel] {
			continue
		}
		seen[rel] = true
		out = append(out, rel)
	}
	return out
}

func safeReadStandardFile(repoRoot, relPath string) (absPath string, info os.FileInfo, content string, ok bool) {
	if strings.TrimSpace(repoRoot) == "" {
		return "", nil, "", false
	}
	rootAbs, err := filepath.Abs(repoRoot)
	if err != nil {
		return "", nil, "", false
	}
	if resolvedRoot, err := filepath.EvalSymlinks(rootAbs); err == nil {
		rootAbs = resolvedRoot
	}
	candidate := filepath.Join(rootAbs, filepath.FromSlash(relPath))
	resolved, err := filepath.EvalSymlinks(candidate)
	if err != nil {
		return "", nil, "", false
	}
	relCheck, err := filepath.Rel(rootAbs, resolved)
	if err != nil || relCheck == ".." || strings.HasPrefix(relCheck, ".."+string(filepath.Separator)) {
		return "", nil, "", false
	}
	fi, err := os.Stat(resolved)
	if err != nil || fi.IsDir() {
		return "", nil, "", false
	}
	f, err := os.Open(resolved)
	if err != nil {
		return "", nil, "", false
	}
	defer f.Close()
	buf, err := io.ReadAll(io.LimitReader(f, maxStandardFileBytes))
	if err != nil {
		return "", nil, "", false
	}
	return resolved, fi, string(buf), true
}

func distillStandardMarkdown(raw string, maxRunes int) string {
	if maxRunes <= 0 {
		maxRunes = 420
	}
	cleaned := fencedCodeBlockRe.ReplaceAllString(strings.TrimSpace(raw), "")
	lines := strings.Split(strings.ReplaceAll(cleaned, "\r\n", "\n"), "\n")
	var selected []string
	used := 0
	for _, ln := range lines {
		t := strings.TrimSpace(ln)
		if t == "" {
			continue
		}
		// Skip markdown table divider rows like | --- | --- |
		if strings.HasPrefix(t, "|") && strings.Contains(t, "---") {
			continue
		}
		if strings.HasPrefix(t, "#") {
			t = strings.TrimSpace(strings.TrimLeft(t, "#"))
			if t == "" {
				continue
			}
			t = "【" + t + "】"
		}
		runes := []rune(t)
		if used+len(runes)+1 > maxRunes {
			remain := maxRunes - used - 1
			if remain > 24 {
				selected = append(selected, strings.TrimSpace(string(runes[:remain]))+"…")
			}
			break
		}
		selected = append(selected, t)
		used += len(runes) + 1
	}
	return strings.Join(selected, " ")
}

// buildProjectStandardsBlock discovers repo-level standards files (AGENTS.md, CLAUDE.md,
// docs/UI-SYSTEM.md, etc.) plus project custom files/notes and distills them into a
// low-token prompt block with file pointers for on-demand deep reads.
func buildProjectStandardsBlock(proj protocol.Project, maxRunes int) ([]protocol.ProjectStandardSource, string) {
	if maxRunes <= 0 {
		maxRunes = defaultStandardsBudgetRunes
	}
	type candidate struct {
		rel    string
		source string
	}
	seen := make(map[string]bool)
	var candidates []candidate
	for _, rel := range defaultProjectStandardCandidates {
		if cleaned, ok := cleanStandardRelPath(rel); ok && !seen[cleaned] {
			seen[cleaned] = true
			candidates = append(candidates, candidate{rel: cleaned, source: "auto"})
		}
	}
	for _, rel := range proj.StandardsFiles {
		if cleaned, ok := cleanStandardRelPath(rel); ok && !seen[cleaned] {
			seen[cleaned] = true
			candidates = append(candidates, candidate{rel: cleaned, source: "custom"})
		}
	}

	sources := make([]protocol.ProjectStandardSource, 0, len(candidates))
	perFileBudget := 380
	for _, c := range candidates {
		absPath, fi, content, ok := safeReadStandardFile(proj.RepoPath, c.rel)
		if !ok {
			continue
		}
		summary := distillStandardMarkdown(content, perFileBudget)
		if summary == "" {
			continue
		}
		sources = append(sources, protocol.ProjectStandardSource{
			RelPath:   c.rel,
			AbsPath:   absPath,
			Source:    c.source,
			SizeBytes: fi.Size(),
			UpdatedAt: fi.ModTime(),
			Summary:   summary,
		})
	}

	note := strings.TrimSpace(proj.StandardsNote)
	if note == "" && len(sources) == 0 {
		return sources, ""
	}

	var b strings.Builder
	b.WriteString("[项目规范（自动发现与同步 · 修改涉及前端/核心模块时须遵守，细节按需读原文）]\n")
	budget := maxRunes
	if note != "" {
		noteRunes := []rune(note)
		if len(noteRunes) > 420 {
			note = strings.TrimSpace(string(noteRunes[:420])) + "…"
		}
		line := "- [项目补充规范] " + note + "\n"
		b.WriteString(line)
		budget -= len([]rune(line))
	}
	for _, src := range sources {
		line := fmt.Sprintf("- [%s] %s （全文: %s）\n", src.RelPath, src.Summary, src.AbsPath)
		n := len([]rune(line))
		if n > budget {
			if budget > 90 {
				short := fmt.Sprintf("- [%s] 已启用规范文件，改动相关模块前请读取全文：%s\n", src.RelPath, src.AbsPath)
				b.WriteString(short)
				budget -= len([]rune(short))
			}
			continue
		}
		b.WriteString(line)
		budget -= n
	}
	return sources, strings.TrimSpace(b.String())
}

func (s *Server) handleGetProjectStandards(w http.ResponseWriter, r *http.Request) {
	id := strings.TrimSpace(r.PathValue("id"))
	proj, ok := s.store.GetProject(id)
	if !ok {
		writeErr(w, http.StatusNotFound, errors.New("project not found"))
		return
	}
	sources, block := buildProjectStandardsBlock(proj, defaultStandardsBudgetRunes)
	writeJSON(w, http.StatusOK, protocol.ProjectStandardsResponse{
		ProjectID:      proj.ID,
		RepoPath:       proj.RepoPath,
		StandardsNote:  proj.StandardsNote,
		StandardsFiles: proj.StandardsFiles,
		Sources:        sources,
		InjectedBlock:  block,
	})
}
