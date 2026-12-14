package handoff

import (
	"fmt"
	"os/exec"
	"strings"

	"github.com/charmbracelet/x/ansi"
	"github.com/loucongV/all-in-one/internal/protocol"
)

// Preset defines a structured handoff role template.
type Preset struct {
	ID          string
	Name        string
	Desc        string
	Instruction string
}

// Presets returns curated cross-agent handoff roles.
func Presets() []Preset {
	return []Preset{
		{
			ID:          "continue",
			Name:        "无缝继续实现 (Continue)",
			Desc:        "接力前序 Agent 的全部改动与进度，继续完成剩余功能",
			Instruction: "请先核对以上改动与当前代码状态，在此基础上无缝继续完成剩余需求并运行相关测试验证。",
		},
		{
			ID:          "review",
			Name:        "交叉 Code Review (Review)",
			Desc:        "换一个模型审阅当前分支改动，重点排查 Bug、并发安全与边界条件",
			Instruction: "请作为严格的代码审阅者，基于上述 git 改动逐文件检查逻辑缺陷、边界条件、并发安全与测试覆盖，列出具体问题并直接给出修复方案。",
		},
		{
			ID:          "fix",
			Name:        "排障与测试验收 (Fix & Verify)",
			Desc:        "根据前序终端报错或失败用例，定位根因并彻底修复通过测试",
			Instruction: "请结合上述改动与终端最新输出，运行构建和测试定位所有失败或警告，彻底修复后再次全量验证。",
		},
	}
}

// ContextInput contains raw information gathered from the source run & worktree.
type ContextInput struct {
	ProjectName  string
	TaskTitle    string
	TaskPrompt   string
	SourceAgent  string
	TargetAgent  string
	Branch       string
	BaseBranch   string
	BaseCommit   string
	WorktreePath string
	ScreenTail   string
	Preset       Preset
	ExtraNote    string
}

// Summary holds both structured telemetry and the ready-to-send Markdown brief.
type Summary struct {
	GitStatus    string
	DiffStat     string
	RecentLog    string
	CleanTail    string
	Brief        string
	ChangedFiles int
}

// CollectAndBuild inspects the run's git worktree and builds a clean, concise Handoff Brief.
func CollectAndBuild(in ContextInput) Summary {
	var sum Summary
	if in.WorktreePath != "" {
		sum.GitStatus = runGitQuiet(in.WorktreePath, "status", "--short")
		if in.BaseCommit != "" {
			sum.DiffStat = runGitQuiet(in.WorktreePath, "diff", "--stat", in.BaseCommit)
			sum.RecentLog = runGitQuiet(in.WorktreePath, "log", "--oneline", "-n", "5", in.BaseCommit+"..HEAD")
		} else {
			sum.DiffStat = runGitQuiet(in.WorktreePath, "diff", "--stat")
		}
		if sum.GitStatus != "" {
			sum.ChangedFiles = len(strings.Split(strings.TrimSpace(sum.GitStatus), "\n"))
		}
	}
	sum.CleanTail = extractMeaningfulTail(in.ScreenTail, 18)
	sum.Brief = FormatBrief(in, sum)
	return sum
}

// FormatBrief renders the structured handoff prompt fed to the target agent.
func FormatBrief(in ContextInput, sum Summary) string {
	var b strings.Builder
	b.WriteString(fmt.Sprintf("# 跨 Agent 任务接力 (%s -> %s)\n", in.SourceAgent, in.TargetAgent))
	b.WriteString(fmt.Sprintf("- **项目 / 任务**：%s / %s\n", in.ProjectName, in.TaskTitle))
	if in.Branch != "" {
		b.WriteString(fmt.Sprintf("- **当前分支 / 目录**：`%s` (%s)\n", in.Branch, in.WorktreePath))
	} else if in.WorktreePath != "" {
		b.WriteString(fmt.Sprintf("- **工作目录**：`%s`\n", in.WorktreePath))
	}
	if strings.TrimSpace(in.TaskPrompt) != "" {
		b.WriteString(fmt.Sprintf("- **原始任务需求**：%s\n", strings.TrimSpace(in.TaskPrompt)))
	}

	if sum.DiffStat != "" {
		b.WriteString("\n## 前序代码变更统计 (git diff --stat)\n```\n")
		b.WriteString(truncateLines(sum.DiffStat, 20))
		b.WriteString("\n```\n")
	} else if sum.GitStatus != "" {
		b.WriteString("\n## 当前工作区文件状态 (git status --short)\n```\n")
		b.WriteString(truncateLines(sum.GitStatus, 20))
		b.WriteString("\n```\n")
	}

	if sum.RecentLog != "" {
		b.WriteString("\n## 分支近期提交\n```\n")
		b.WriteString(sum.RecentLog)
		b.WriteString("\n```\n")
	}

	if sum.CleanTail != "" {
		b.WriteString(fmt.Sprintf("\n## 前序 %s 终端最新进展摘录\n```\n%s\n```\n", in.SourceAgent, sum.CleanTail))
	}

	b.WriteString("\n## 交接指令\n")
	if in.Preset.Instruction != "" {
		b.WriteString(in.Preset.Instruction + "\n")
	}
	if extra := strings.TrimSpace(in.ExtraNote); extra != "" {
		b.WriteString("\n**补充重点**：" + extra + "\n")
	}
	return strings.TrimSpace(b.String())
}

func runGitQuiet(dir string, args ...string) string {
	fullArgs := append([]string{"-C", dir}, args...)
	out, err := exec.Command("git", fullArgs...).Output()
	if err != nil {
		return ""
	}
	return strings.TrimSpace(string(out))
}

func extractMeaningfulTail(raw string, maxLines int) string {
	if strings.TrimSpace(raw) == "" {
		return ""
	}
	plain := ansi.Strip(strings.ReplaceAll(raw, "\r\n", "\n"))
	var kept []string
	for _, line := range strings.Split(plain, "\n") {
		l := strings.TrimRight(line, " \t\r")
		if strings.TrimSpace(l) == "" {
			continue
		}
		kept = append(kept, l)
	}
	if len(kept) > maxLines {
		kept = kept[len(kept)-maxLines:]
	}
	return strings.Join(kept, "\n")
}

func truncateLines(s string, maxLines int) string {
	lines := strings.Split(strings.TrimSpace(s), "\n")
	if len(lines) <= maxLines {
		return strings.Join(lines, "\n")
	}
	return strings.Join(lines[:maxLines], "\n") + fmt.Sprintf("\n... (+%d more lines)", len(lines)-maxLines)
}

// PickDefaultTargetAgent selects the best available agent different from sourceAgent.
func PickDefaultTargetAgent(sourceAgent string, agents []protocol.AgentInfo) string {
	for _, a := range agents {
		if a.Available && a.Name != sourceAgent {
			return a.Name
		}
	}
	for _, a := range agents {
		if a.Available {
			return a.Name
		}
	}
	return ""
}
