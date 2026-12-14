package magpie

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"os/exec"
	"strings"
	"sync"
	"time"

	"github.com/charmbracelet/x/ansi"
	"github.com/loucongV/all-in-one/internal/adapter"
)

// ProviderTemplate describes a one-click vendor preset for the guided Magpie wizard.
type ProviderTemplate struct {
	ID          string
	Name        string
	Region      string // "国内" | "全球" | "自定义"
	Desc        string
	Placeholder string
	IsCustom    bool
}

// CuratedTemplates lists the most commonly used Magpie presets in friendly Chinese labels.
func CuratedTemplates() []ProviderTemplate {
	return []ProviderTemplate{
		{ID: "deepseek", Name: "DeepSeek 深度求索", Region: "国内", Desc: "官方 DeepSeek-V3 / R1 API，性价比极高", Placeholder: "sk-..."},
		{ID: "openrouter", Name: "OpenRouter", Region: "全球", Desc: "一个 Key 聚合 Claude / GPT / Gemini / DeepSeek 全系列", Placeholder: "sk-or-v1-..."},
		{ID: "siliconflow", Name: "硅基流动 SiliconFlow", Region: "国内", Desc: "国内直连高速推理（DeepSeek / Qwen / Kimi 等）", Placeholder: "sk-..."},
		{ID: "volcengine", Name: "火山方舟 Volcengine Ark", Region: "国内", Desc: "字节跳动火山引擎托管 DeepSeek / 豆包模型", Placeholder: "API Key"},
		{ID: "moonshot-cn", Name: "Kimi / Moonshot (国内)", Region: "国内", Desc: "月之暗面国内节点（kimi-k2 / moonshot）", Placeholder: "sk-..."},
		{ID: "zhipu", Name: "智谱 GLM", Region: "国内", Desc: "智谱开放平台 GLM 系列编程模型", Placeholder: "API Key"},
		{ID: "qwen-cn", Name: "通义千问 Qwen (国内)", Region: "国内", Desc: "阿里云百炼 / DashScope 国内节点", Placeholder: "sk-..."},
		{ID: "anthropic", Name: "Anthropic 官方", Region: "全球", Desc: "直连 Claude Sonnet / Opus 官方 API", Placeholder: "sk-ant-..."},
		{ID: "openai", Name: "OpenAI 官方", Region: "全球", Desc: "直连 GPT / o-series 官方 API", Placeholder: "sk-..."},
		{ID: "google", Name: "Google Gemini", Region: "全球", Desc: "Google AI Studio Gemini API", Placeholder: "AIza..."},
		{ID: "custom", Name: "自定义 OpenAI 兼容中转站", Region: "自定义", Desc: "填写任意中转站 Base URL + API Key + 模型列表", Placeholder: "sk-...", IsCustom: true},
	}
}

// ProviderInfo summarizes one provider returned by `magpie providers`.
type ProviderInfo struct {
	ID            string
	Name          string
	Host          string
	Status        string
	ModelsSummary string
	RawLine       string
}

// ModelOption represents one selectable `provider/model` route from `magpie models`.
type ModelOption struct {
	Route       string
	Provider    string
	DisplayName string
	Efforts     string
}

// AgentBinding represents one detected agent row from `magpie ls`.
type AgentBinding struct {
	AgentLabel string
	AgentKey   string // claude | codex | cursor | kimi | opencode | ""
	Model      string
	ConfigPath string
	Available  bool
}

// Snapshot holds the full inspected state of the local Magpie installation.
type Snapshot struct {
	Available      bool
	Binary         string
	GatewayURL     string
	Providers      []ProviderInfo
	Models         []ModelOption
	Bindings       []AgentBinding
	RedactEnabled  bool
	RedactPersonal bool
	Error          string
}

func resolveBin() (string, bool) {
	return adapter.ResolveMagpie()
}

func runMagpieCmd(ctx context.Context, timeout time.Duration, args ...string) (string, error) {
	bin, ok := resolveBin()
	if !ok {
		return "", errors.New("未检测到 magpie CLI，请先安装")
	}
	if timeout <= 0 {
		timeout = 10 * time.Second
	}
	cctx, cancel := context.WithTimeout(ctx, timeout)
	defer cancel()

	cmd := exec.CommandContext(cctx, bin, args...)
	var out, errBuf bytes.Buffer
	cmd.Stdout = &out
	cmd.Stderr = &errBuf
	err := cmd.Run()
	combined := strings.TrimSpace(ansi.Strip(out.String()))
	errStr := strings.TrimSpace(ansi.Strip(errBuf.String()))
	if err != nil {
		if errStr != "" {
			return combined, errors.New(errStr)
		}
		if combined != "" {
			return combined, errors.New(combined)
		}
		return "", err
	}
	return combined, nil
}

// Inspect gathers current Magpie providers, models, agent bindings, and privacy settings in parallel.
func Inspect(ctx context.Context) Snapshot {
	bin, ok := resolveBin()
	if !ok {
		return Snapshot{Available: false}
	}
	snap := Snapshot{
		Available: true,
		Binary:    bin,
	}

	var wg sync.WaitGroup
	var provOut, modOut, lsOut, setOut string
	var provErr error

	wg.Add(4)
	go func() {
		defer wg.Done()
		provOut, provErr = runMagpieCmd(ctx, 8*time.Second, "providers")
	}()
	go func() {
		defer wg.Done()
		modOut, _ = runMagpieCmd(ctx, 8*time.Second, "models")
	}()
	go func() {
		defer wg.Done()
		lsOut, _ = runMagpieCmd(ctx, 8*time.Second, "ls")
	}()
	go func() {
		defer wg.Done()
		setOut, _ = runMagpieCmd(ctx, 8*time.Second, "settings", "list", "--json")
	}()
	wg.Wait()

	if provErr != nil {
		snap.Error = provErr.Error()
	}
	snap.Providers = ParseProvidersOutput(provOut)
	snap.Models, snap.GatewayURL = ParseModelsOutput(modOut)
	snap.Bindings = ParseLSOutput(lsOut)
	snap.RedactEnabled, snap.RedactPersonal = ParsePrivacySettingsJSON(setOut)
	return snap
}

// ListModels quickly fetches only the available `provider/model` routes for dropdown selectors.
func ListModels(ctx context.Context) ([]ModelOption, error) {
	out, err := runMagpieCmd(ctx, 6*time.Second, "models")
	if err != nil {
		return nil, err
	}
	models, _ := ParseModelsOutput(out)
	return models, nil
}

// AddPresetProvider runs `magpie provider add <preset> <key>`.
func AddPresetProvider(ctx context.Context, preset, apiKey string) (string, error) {
	preset = strings.TrimSpace(preset)
	apiKey = strings.TrimSpace(apiKey)
	if preset == "" {
		return "", errors.New("请选择一个供应商模板")
	}
	if apiKey == "" {
		return "", errors.New("API Key 不能为空")
	}
	return runMagpieCmd(ctx, 15*time.Second, "provider", "add", preset, apiKey)
}

// AddCustomProvider runs `magpie provider add <name> url=<url> key=<key> [models=<models>]`.
func AddCustomProvider(ctx context.Context, name, baseURL, apiKey, models string) (string, error) {
	name = strings.TrimSpace(name)
	baseURL = strings.TrimSpace(baseURL)
	apiKey = strings.TrimSpace(apiKey)
	models = strings.TrimSpace(models)
	if name == "" {
		return "", errors.New("自定义供应商名称不能为空")
	}
	if baseURL == "" {
		return "", errors.New("Base URL 不能为空（例如 https://relay.example.com/v1）")
	}
	args := []string{"provider", "add", name, "url=" + baseURL}
	if apiKey != "" {
		args = append(args, "key="+apiKey)
	}
	if models != "" {
		args = append(args, "models="+models)
	}
	return runMagpieCmd(ctx, 15*time.Second, args...)
}

// TestProvider runs `magpie provider test <id>`.
func TestProvider(ctx context.Context, id string) (string, error) {
	id = strings.TrimSpace(id)
	if id == "" {
		return "", errors.New("provider ID 不能为空")
	}
	return runMagpieCmd(ctx, 15*time.Second, "provider", "test", id)
}

// RemoveProvider runs `magpie provider rm <id>`.
func RemoveProvider(ctx context.Context, id string) (string, error) {
	id = strings.TrimSpace(id)
	if id == "" {
		return "", errors.New("provider ID 不能为空")
	}
	return runMagpieCmd(ctx, 10*time.Second, "provider", "rm", id)
}

// SetAgentModel binds an agent (`claude`, `codex`, `cursor`, `kimi`, `opencode`) to a route,
// or resets it to its official default when route is empty or "default".
func SetAgentModel(ctx context.Context, agentKey, route string) (string, error) {
	agentKey = strings.TrimSpace(agentKey)
	route = strings.TrimSpace(route)
	if agentKey == "" {
		return "", errors.New("未识别的 Agent")
	}
	if route == "" {
		route = "default"
	}
	return runMagpieCmd(ctx, 10*time.Second, agentKey, route)
}

// SetRedact toggles Magpie's prompt secret redaction (`redact` or `redactPersonal`).
func SetRedact(ctx context.Context, key string, enabled bool) (string, error) {
	if key != "redact" && key != "redactPersonal" {
		return "", fmt.Errorf("unsupported privacy key: %s", key)
	}
	val := "off"
	if enabled {
		val = "on"
	}
	return runMagpieCmd(ctx, 8*time.Second, "settings", "set", key, val)
}

// SyncCatalog refreshes Magpie's provider model catalog.
func SyncCatalog(ctx context.Context) (string, error) {
	return runMagpieCmd(ctx, 25*time.Second, "sync")
}

// --- Pure Parsers (unit-tested against real magpie CLI output) ---

// ParseProvidersOutput parses `magpie providers` rows such as:
//
//	Codex  codex  chatgpt.com  ● signed in as user@example.com  10 of 10 models · fetched 24h ago
func ParseProvidersOutput(raw string) []ProviderInfo {
	var out []ProviderInfo
	for _, line := range strings.Split(raw, "\n") {
		trimmed := strings.TrimSpace(ansi.Strip(line))
		if trimmed == "" || strings.HasPrefix(strings.ToLower(trimmed), "no providers") {
			continue
		}
		if strings.HasPrefix(trimmed, "http://") || strings.HasPrefix(trimmed, "https://") {
			continue
		}
		cols := splitDoubleSpaceCols(trimmed)
		if len(cols) < 2 {
			continue
		}
		p := ProviderInfo{
			Name:    cols[0],
			ID:      cols[1],
			RawLine: trimmed,
		}
		if len(cols) >= 3 {
			p.Host = cols[2]
		}
		if len(cols) >= 4 {
			p.Status = cols[3]
		}
		if len(cols) >= 5 {
			p.ModelsSummary = strings.Join(cols[4:], " · ")
		}
		out = append(out, p)
	}
	return out
}

// ParseModelsOutput parses `magpie models` output into structured ModelOption entries and optional gateway URL.
func ParseModelsOutput(raw string) (models []ModelOption, gatewayURL string) {
	for _, line := range strings.Split(raw, "\n") {
		trimmed := strings.TrimSpace(ansi.Strip(line))
		if trimmed == "" {
			continue
		}
		if strings.HasPrefix(trimmed, "http://") || strings.HasPrefix(trimmed, "https://") {
			gatewayURL = trimmed
			continue
		}
		cols := splitDoubleSpaceCols(trimmed)
		if len(cols) == 0 {
			continue
		}
		route := cols[0]
		slash := strings.IndexByte(route, '/')
		if slash <= 0 || slash >= len(route)-1 || strings.ContainsAny(route, " \t") {
			continue
		}
		opt := ModelOption{
			Route:    route,
			Provider: route[:slash],
		}
		if len(cols) >= 2 {
			opt.DisplayName = cols[1]
		}
		if len(cols) >= 3 {
			opt.Efforts = cols[2]
		}
		models = append(models, opt)
	}
	return models, gatewayURL
}

// ParseLSOutput parses `magpie ls` agent rows.
func ParseLSOutput(raw string) []AgentBinding {
	var out []AgentBinding
	for _, line := range strings.Split(raw, "\n") {
		trimmed := strings.TrimSpace(ansi.Strip(line))
		if trimmed == "" {
			continue
		}
		cols := splitDoubleSpaceCols(trimmed)
		if len(cols) < 2 {
			continue
		}
		label := cols[0]
		key := mapMagpieAgentLabelToKey(label)
		if key == "" {
			continue
		}
		modelCol := cols[1]
		cfgPath := ""
		if len(cols) >= 3 {
			cfgPath = cols[len(cols)-1]
			if len(cols) > 3 {
				modelCol = strings.Join(cols[1:len(cols)-1], "  ")
			}
		}
		avail := !strings.Contains(strings.ToLower(modelCol), "cli not found")
		out = append(out, AgentBinding{
			AgentLabel: label,
			AgentKey:   key,
			Model:      modelCol,
			ConfigPath: cfgPath,
			Available:  avail,
		})
	}
	return out
}

func mapMagpieAgentLabelToKey(label string) string {
	l := strings.ToLower(strings.TrimSpace(label))
	switch {
	case strings.Contains(l, "claude"):
		return "claude"
	case strings.Contains(l, "codex"):
		return "codex"
	case strings.Contains(l, "cursor"):
		return "cursor"
	case strings.Contains(l, "kimi"):
		return "kimi"
	case strings.Contains(l, "opencode"):
		return "opencode"
	case strings.Contains(l, "gemini"):
		return "gemini"
	default:
		return ""
	}
}

// ParsePrivacySettingsJSON extracts `redact` and `redactPersonal` booleans from `magpie settings list --json`.
func ParsePrivacySettingsJSON(raw string) (redact, redactPersonal bool) {
	raw = strings.TrimSpace(raw)
	if raw == "" {
		return false, false
	}
	var items []struct {
		Key   string `json:"key"`
		Value any    `json:"value"`
	}
	if err := json.Unmarshal([]byte(raw), &items); err != nil {
		return false, false
	}
	for _, it := range items {
		b, ok := it.Value.(bool)
		if !ok {
			continue
		}
		switch it.Key {
		case "redact":
			redact = b
		case "redactPersonal":
			redactPersonal = b
		}
	}
	return redact, redactPersonal
}

// splitDoubleSpaceCols splits a CLI tabular line by runs of 2+ spaces.
func splitDoubleSpaceCols(s string) []string {
	var cols []string
	var cur strings.Builder
	spaceRun := 0
	for _, r := range s {
		if r == ' ' || r == '\t' {
			spaceRun++
			if spaceRun == 2 {
				if cur.Len() > 0 {
					cols = append(cols, strings.TrimSpace(cur.String()))
					cur.Reset()
				}
			}
			continue
		}
		if spaceRun == 1 && cur.Len() > 0 {
			cur.WriteByte(' ')
		}
		spaceRun = 0
		cur.WriteRune(r)
	}
	if cur.Len() > 0 {
		cols = append(cols, strings.TrimSpace(cur.String()))
	}
	return cols
}
