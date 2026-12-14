#!/usr/bin/env node
/**
 * Lightweight UI design-system guard for AIO Desktop.
 * Enforces canonical UI rules on components/ui/ and migrated canonical views:
 *   1. No raw <select> elements (use SelectField from components/ui).
 *   2. No hardcoded hex color literals in TSX className/style (use CSS variables).
 */
import fs from 'node:fs'
import path from 'node:path'

const ROOT = path.resolve(import.meta.dirname, '..')
const CHECK_TARGETS = [
  'src/components/ui',
  'src/components/ExtensionSettings.tsx',
  'src/components/ProjectTeamModal.tsx',
  'src/components/ProjectBoardView.tsx',
]

function collectFiles(relPath) {
  const full = path.join(ROOT, relPath)
  if (!fs.existsSync(full)) return []
  const stat = fs.statSync(full)
  if (stat.isFile()) return [full]
  const out = []
  for (const entry of fs.readdirSync(full, { withFileTypes: true })) {
    const child = path.join(full, entry.name)
    if (entry.isDirectory()) {
      out.push(...collectFiles(path.relative(ROOT, child)))
    } else if (entry.name.endsWith('.tsx')) {
      out.push(child)
    }
  }
  return out
}

const RAW_SELECT_RE = /<select\b/
const HEX_COLOR_RE = /#[0-9a-fA-F]{3,8}\b/

const violations = []

for (const target of CHECK_TARGETS) {
  for (const file of collectFiles(target)) {
    const rel = path.relative(ROOT, file)
    const lines = fs.readFileSync(file, 'utf8').split('\n')
    lines.forEach((line, idx) => {
      const trimmed = line.trim()
      if (trimmed.startsWith('//') || trimmed.startsWith('*')) return
      if (RAW_SELECT_RE.test(line)) {
        violations.push(`${rel}:${idx + 1} 禁止使用原生 <select>，请复用 components/ui 的 SelectField`)
      }
      if (HEX_COLOR_RE.test(line)) {
        violations.push(`${rel}:${idx + 1} 禁止硬编码色值 (${line.match(HEX_COLOR_RE)?.[0]})，请使用 index.css 语义变量`)
      }
    })
  }
}

if (violations.length > 0) {
  console.error('UI 规范检查未通过：\n' + violations.map((v) => `  - ${v}`).join('\n'))
  process.exit(1)
}

console.log(`UI 规范检查通过 (${CHECK_TARGETS.join(', ')})`)
