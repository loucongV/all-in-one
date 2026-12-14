package fsapi

import (
	"bufio"
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"io/fs"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"sort"
	"strings"
)

// SymbolLocation represents a resolved code definition target for Go-to-Definition.
type SymbolLocation struct {
	Path    string `json:"path"`
	Line    int    `json:"line"`
	Column  int    `json:"column"`
	Preview string `json:"preview"`
	Score   int    `json:"-"`
}

var identRe = regexp.MustCompile(`^[A-Za-z_$][A-Za-z0-9_$]*$`)

// FindDefinitions locates probable symbol declarations inside root without requiring
// an external LSP server (powered by ripgrep when available, with pure-Go fallback).
func FindDefinitions(root, currentRel, symbol, lang string) ([]SymbolLocation, error) {
	absRoot, _, cleanCurrent, err := ResolveSafePath(root, currentRel)
	if err != nil {
		return nil, err
	}
	sym := strings.TrimSpace(symbol)
	if sym == "" || len(sym) > 120 {
		return []SymbolLocation{}, nil
	}
	if !identRe.MatchString(sym) {
		return []SymbolLocation{}, nil
	}

	if lang == "" && cleanCurrent != "" {
		lang = DetectLanguage(cleanCurrent)
	}
	pattern := buildDefinitionRegex(sym, strings.ToLower(lang))
	re, err := regexp.Compile(pattern)
	if err != nil {
		return nil, err
	}

	var locs []SymbolLocation
	if rgPath, err := exec.LookPath("rg"); err == nil {
		if got, err := findDefsWithRipgrep(rgPath, absRoot, pattern, sym); err == nil {
			locs = got
		}
	}
	if locs == nil {
		locs = findDefsWithWalk(absRoot, re, sym)
	}

	// Score and sort: same file > same sub-repo / dir > same language > shortest path.
	curDir := filepath.ToSlash(filepath.Dir(cleanCurrent))
	curTop := topSegment(cleanCurrent)
	curExt := strings.ToLower(filepath.Ext(cleanCurrent))

	for i := range locs {
		score := 0
		if cleanCurrent != "" && locs[i].Path == cleanCurrent {
			score += 50
		}
		if curDir != "" && curDir != "." && filepath.ToSlash(filepath.Dir(locs[i].Path)) == curDir {
			score += 30
		}
		if curTop != "" && topSegment(locs[i].Path) == curTop {
			score += 20
		}
		if curExt != "" && strings.EqualFold(filepath.Ext(locs[i].Path), curExt) {
			score += 25
		}
		if strings.Contains(strings.ToLower(locs[i].Path), "_test.") || strings.Contains(strings.ToLower(locs[i].Path), ".test.") {
			score -= 10
		}
		locs[i].Score = score
	}

	sort.SliceStable(locs, func(i, j int) bool {
		if locs[i].Score != locs[j].Score {
			return locs[i].Score > locs[j].Score
		}
		if locs[i].Path != locs[j].Path {
			return locs[i].Path < locs[j].Path
		}
		return locs[i].Line < locs[j].Line
	})

	if len(locs) > 25 {
		locs = locs[:25]
	}
	return locs, nil
}

func topSegment(rel string) string {
	rel = strings.TrimPrefix(filepath.ToSlash(rel), "./")
	if idx := strings.IndexByte(rel, '/'); idx > 0 {
		return rel[:idx]
	}
	return ""
}

func buildDefinitionRegex(sym, lang string) string {
	q := regexp.QuoteMeta(sym)
	switch lang {
	case "go":
		return fmt.Sprintf(
			`^\s*(func\s+(\([^)]+\)\s+)?%s\b|type\s+%s\b|(var|const)\s+%s\b|%s\s*:=)`,
			q, q, q, q,
		)
	case "typescript", "javascript":
		return fmt.Sprintf(
			`^\s*((export\s+)?(default\s+)?(declare\s+)?(abstract\s+)?(async\s+)?(function\*?|class|interface|type|enum|const|let|var)\s+%s\b|(public|private|protected|readonly|static|async|\s)*%s\s*(\<[^>]*\>)?\s*\([^)]*\)\s*(:|\{))`,
			q, q,
		)
	case "java", "kotlin":
		return fmt.Sprintf(
			`^\s*((public|private|protected|internal|abstract|final|static|sealed|open|data|override|synchronized|\s)*(class|interface|enum|record|@interface|object|fun)\s+%s\b|(public|private|protected|static|final|synchronized|default|abstract|\s)+[\w<>\[\], ?]+\s+%s\s*\()`,
			q, q,
		)
	case "python":
		return fmt.Sprintf(`^\s*(async\s+def|def|class)\s+%s\b`, q)
	case "rust":
		return fmt.Sprintf(`^\s*(pub(\([^)]*\))?\s+)?(async\s+)?(unsafe\s+)?(fn|struct|enum|trait|type|const|static|mod|macro_rules!)\s+%s\b`, q)
	default:
		return fmt.Sprintf(
			`^\s*((export\s+)?(public|private|protected|static|async|pub|\s)*(func|function|def|class|interface|struct|enum|type|trait|record|const|let|var|fn)\s+%s\b)`,
			q,
		)
	}
}

func findDefsWithRipgrep(rgPath, absRoot, pattern, sym string) ([]SymbolLocation, error) {
	cmd := exec.Command(rgPath,
		"--json",
		"--max-count", "8",
		"--glob", "!.git/*",
		"--glob", "!node_modules/*",
		"--glob", "!dist/*",
		"--glob", "!dist-electron/*",
		"--glob", "!target/*",
		"--glob", "!build/*",
		"--glob", "!vendor/*",
		"-e", pattern,
		".",
	)
	cmd.Dir = absRoot
	out, err := cmd.Output()
	if err != nil {
		var exitErr *exec.ExitError
		if !errors.As(err, &exitErr) || exitErr.ExitCode() != 1 {
			return nil, err
		}
	}

	var locs []SymbolLocation
	scanner := bufio.NewScanner(bytes.NewReader(out))
	scanner.Buffer(make([]byte, 64*1024), 1024*1024)
	for scanner.Scan() {
		var ev struct {
			Type string `json:"type"`
			Data struct {
				Path struct {
					Text string `json:"text"`
				} `json:"path"`
				Lines struct {
					Text string `json:"text"`
				} `json:"lines"`
				LineNumber int `json:"line_number"`
			} `json:"data"`
		}
		if json.Unmarshal(scanner.Bytes(), &ev) != nil || ev.Type != "match" {
			continue
		}
		rel := strings.TrimPrefix(filepath.ToSlash(ev.Data.Path.Text), "./")
		lineText := ev.Data.Lines.Text
		col := 1
		if idx := strings.Index(lineText, sym); idx >= 0 {
			col = idx + 1
		}
		preview := strings.TrimSpace(lineText)
		if len(preview) > 160 {
			preview = preview[:160] + "…"
		}
		locs = append(locs, SymbolLocation{
			Path:    rel,
			Line:    ev.Data.LineNumber,
			Column:  col,
			Preview: preview,
		})
		if len(locs) >= 80 {
			break
		}
	}
	return locs, nil
}

func findDefsWithWalk(absRoot string, re *regexp.Regexp, sym string) []SymbolLocation {
	var locs []SymbolLocation
	_ = filepath.WalkDir(absRoot, func(p string, d fs.DirEntry, err error) error {
		if err != nil {
			return nil
		}
		if d.IsDir() {
			if p != absRoot && defaultIgnoredDirs[d.Name()] {
				return filepath.SkipDir
			}
			return nil
		}
		if len(locs) >= 80 {
			return filepath.SkipAll
		}
		info, err := d.Info()
		if err != nil || info.Size() > 512*1024 {
			return nil
		}
		raw, err := os.ReadFile(p)
		if err != nil || isLikelyBinary(raw) {
			return nil
		}
		rel, err := filepath.Rel(absRoot, p)
		if err != nil {
			return nil
		}
		rel = filepath.ToSlash(rel)
		scanner := bufio.NewScanner(bytes.NewReader(raw))
		lineNo := 0
		for scanner.Scan() {
			lineNo++
			line := scanner.Text()
			if re.MatchString(line) {
				col := 1
				if idx := strings.Index(line, sym); idx >= 0 {
					col = idx + 1
				}
				locs = append(locs, SymbolLocation{
					Path:    rel,
					Line:    lineNo,
					Column:  col,
					Preview: strings.TrimSpace(line),
				})
				if len(locs) >= 80 {
					return filepath.SkipAll
				}
			}
		}
		return nil
	})
	return locs
}
