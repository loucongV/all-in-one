import { useEffect, useMemo, useState } from 'react'
import { Activity, Pencil, Plus, RefreshCw, Trash2 } from 'lucide-react'
import type { DaemonClient } from '../services/daemon'
import { useAppStore } from '../stores/appStore'
import type { ExtensionOverview, MCPHealthResult, MCPServer, MCPTemplate, SkillItem } from '../types'
import {
  Badge,
  Button,
  EmptyState,
  FieldLabel,
  SegmentedControl,
  SelectField,
  TextArea,
  TextInput,
} from './ui'

const HARNESS_TARGETS = [
  { id: 'codex', label: 'Codex' },
  { id: 'agy', label: 'Antigravity' },
  { id: 'claude', label: 'Claude' },
  { id: 'cursor', label: 'Cursor' },
] as const

type HarnessID = (typeof HARNESS_TARGETS)[number]['id']

function harnessLabel(id: string): string {
  return HARNESS_TARGETS.find((t) => t.id === id)?.label ?? id
}

function shortenPath(path?: string): string {
  if (!path) return ''
  return path.replace(/^\/home\/[^/]+/, '~').replace(/^\/Users\/[^/]+/, '~')
}

function summarizeMCP(server: MCPServer): string {
  if (server.transport === 'http' || server.transport === 'sse') {
    return server.url || '未配置服务地址'
  }
  const parts = [server.command, ...(server.args ?? [])].filter(Boolean)
  return parts.join(' ') || '未配置启动命令'
}

function formatKeyValueMap(map: Record<string, string> | undefined, separator: '=' | ': '): string {
  if (!map) return ''
  return Object.entries(map)
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([k, v]) => `${k}${separator}${v}`)
    .join('\n')
}

function parseKeyValueLines(raw: string, separator: '=' | ':'): { map?: Record<string, string>; error?: string } {
  const lines = raw.split('\n').map((l) => l.trim()).filter(Boolean)
  if (!lines.length) return {}
  const map: Record<string, string> = {}
  for (const line of lines) {
    const idx = line.indexOf(separator)
    if (idx <= 0) {
      return { error: separator === '=' ? `环境变量格式错误：${line}（需为 KEY=VALUE）` : `请求头格式错误：${line}（需为 Header: Value）` }
    }
    const key = line.slice(0, idx).trim()
    const value = line.slice(idx + 1).trim()
    if (!key) {
      return { error: `键名不能为空：${line}` }
    }
    map[key] = value
  }
  return { map }
}

function isValidMCPName(name: string): boolean {
  const trimmed = name.trim()
  if (!trimmed) return false
  return !/[\s/\\"'[\]]/.test(trimmed)
}

export function ExtensionSettings({ client }: { client: DaemonClient }) {
  const detectedAgents = useAppStore((s) => s.agents)
  const [tab, setTab] = useState<'skills' | 'mcp'>('skills')
  const [overview, setOverview] = useState<ExtensionOverview>()
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(false)
  const [reloadTick, setReloadTick] = useState(0)

  // Skills form state
  const [addingSkill, setAddingSkill] = useState(false)
  const [skillSource, setSkillSource] = useState('')

  // MCP view & editor state
  const [harnessFilter, setHarnessFilter] = useState<'all' | HarnessID>('all')
  const [addingMCP, setAddingMCP] = useState(false)
  const [editingMCPName, setEditingMCPName] = useState<string | null>(null)
  const [testingName, setTestingName] = useState<string | null>(null)
  const [healthByName, setHealthByName] = useState<Record<string, MCPHealthResult>>({})

  const defaultHarnesses = useMemo<HarnessID[]>(() => {
    const available = HARNESS_TARGETS
      .map((t) => t.id)
      .filter((id) => detectedAgents.some((a) => a.name === id && a.available))
    return available.length ? available : ['codex', 'agy']
  }, [detectedAgents])

  useEffect(() => {
    let active = true
    client.extensionsOverview().then((res) => {
      if (active) setOverview(res)
    }).catch(() => {
      if (active) setError('扩展读取失败')
    })
    return () => { active = false }
  }, [client, reloadTick])

  async function runAction(action: () => Promise<unknown>, onDone?: () => void) {
    if (busy) return
    setBusy(true)
    setError('')
    try {
      await action()
      onDone?.()
      setReloadTick((v) => v + 1)
    } catch (err) {
      const reason = err instanceof Error ? err.message : ''
      setError(reason || '操作失败，请检查配置和目录权限后重试。')
    } finally {
      setBusy(false)
    }
  }

  async function runHealthTest(server: MCPServer) {
    if (testingName) return
    setTestingName(server.name)
    try {
      const res = await client.testMCP(server)
      setHealthByName((prev) => ({ ...prev, [server.name]: res }))
    } catch (err) {
      const detail = err instanceof Error ? err.message : '连接探测失败'
      setHealthByName((prev) => ({ ...prev, [server.name]: { ok: false, detail, latency_ms: 0 } }))
    } finally {
      setTestingName(null)
    }
  }

  if (!overview) {
    return error ? (
      <p role="alert" className="flex items-center gap-2">
        <span>{error}</span>
        <Button size="xs" variant="secondary" onClick={() => { setError(''); setReloadTick((v) => v + 1) }}>重试</Button>
      </p>
    ) : <p role="status" className="settings-note">正在读取扩展…</p>
  }

  const data = overview.snapshot
  const templates = overview.mcp_templates ?? []
  const managedSkills = (data.Skills ?? []).filter((s) => s.managed)
  const nativeSkills = (data.Skills ?? []).filter((s) => !s.managed)
  const allServers = data.MCPServers ?? []

  const filteredServers = allServers.filter((srv) => {
    if (harnessFilter === 'all') return true
    const effective = srv.agents?.length ? srv.agents : HARNESS_TARGETS.map((t) => t.id)
    return effective.includes(harnessFilter) || Boolean(srv.synced_to?.includes(harnessFilter))
  })
  const managedMCPs = filteredServers.filter((s) => s.managed)
  const nativeMCPs = filteredServers.filter((s) => !s.managed)

  function renderSkill(skill: SkillItem) {
    // The daemon identifies managed skills by directory, independently of the SKILL.md title.
    const dir = skill.source_path.split(/[\\/]/).pop()
    const editable = skill.managed && dir && dir !== '.' && dir !== '..'
    return (
      <div key={skill.source_path} className="settings-row">
        <div className="min-w-0 flex-1">
          <div className="truncate font-medium" title={skill.name}>{skill.name}</div>
          <div className="settings-sub truncate" title={skill.description}>{skill.description}</div>
          <div className="settings-sub">{skill.synced_to?.map(harnessLabel).join(' · ')}</div>
        </div>
        {editable && (
          <ExtensionActions
            name={skill.name}
            enabled={skill.enabled}
            busy={busy}
            toggle={() => void runAction(() => client.toggleSkill(dir))}
            remove={() => void runAction(() => client.removeSkill(dir))}
          />
        )}
      </div>
    )
  }

  function renderMCPRow(server: MCPServer) {
    const isEditing = editingMCPName === server.name
    const isTesting = testingName === server.name
    const health = healthByName[server.name]
    const targetList = server.agents?.length ? server.agents : HARNESS_TARGETS.map((t) => t.id)
    const extraCount = server.transport === 'stdio'
      ? Object.keys(server.env ?? {}).length
      : Object.keys(server.headers ?? {}).length
    const summary = summarizeMCP(server)

    return (
      <div key={server.name} className="border-b border-[var(--border-subtle)] last:border-b-0">
        <div className="settings-row items-start">
          <div className="min-w-0 flex-1">
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="truncate font-medium" title={server.name}>{server.name}</span>
              <Badge tone="neutral">{server.transport}</Badge>
              {!server.enabled && <Badge tone="warning">已停用</Badge>}
              {extraCount > 0 && (
                <Badge tone="neutral">
                  {server.transport === 'stdio' ? `${extraCount} 项环境变量` : `${extraCount} 项请求头`}
                </Badge>
              )}
            </div>
            <div className="settings-sub truncate font-mono" title={summary}>{summary}</div>
            <div className="mt-1.5 flex flex-wrap items-center gap-1">
              {targetList.map((ag) => {
                const synced = server.enabled && Boolean(server.synced_to?.includes(ag))
                return (
                  <Badge key={ag} tone={synced ? 'accent' : 'neutral'}>
                    {harnessLabel(ag)}
                  </Badge>
                )
              })}
              {!server.managed && server.source && (
                <span className="settings-sub ml-1 truncate" title={server.source}>
                  {shortenPath(server.source)}
                </span>
              )}
            </div>
            {health && (
              <div className="mt-1.5">
                <Badge tone={health.ok ? 'success' : 'danger'}>{health.detail}</Badge>
              </div>
            )}
          </div>
          <div className="flex shrink-0 items-center gap-1">
            <button
              type="button"
              className="settings-icon"
              aria-label={`测试 ${server.name}`}
              title="测试连接 / 检查命令"
              disabled={busy || Boolean(testingName)}
              onClick={() => void runHealthTest(server)}
            >
              <Activity size={14} className={isTesting ? 'animate-pulse' : undefined} />
            </button>
            <button
              type="button"
              className="settings-icon"
              aria-label={`编辑 ${server.name}`}
              aria-expanded={isEditing}
              title={server.managed ? '编辑配置与同步目标' : '编辑并纳入 AIO 管理 / 同步到其他 Harness'}
              disabled={busy}
              onClick={() => {
                setError('')
                setAddingMCP(false)
                setEditingMCPName(isEditing ? null : server.name)
              }}
            >
              <Pencil size={14} />
            </button>
            <ExtensionActions
              name={server.name}
              enabled={server.enabled}
              busy={busy}
              toggle={() => void runAction(() => client.toggleMCP(server.name))}
              remove={() => void runAction(() => client.removeMCP(server.name), () => {
                if (editingMCPName === server.name) setEditingMCPName(null)
              })}
            />
          </div>
        </div>
        {isEditing && (
          <MCPForm
            mode="edit"
            initial={server}
            existingNames={allServers.map((s) => s.name)}
            defaultHarnesses={defaultHarnesses}
            busy={busy}
            testing={isTesting}
            onTest={(draft) => void runHealthTest(draft)}
            onCancel={() => { setEditingMCPName(null); setError('') }}
            onSave={(draft) => void runAction(() => client.upsertMCP(draft), () => setEditingMCPName(null))}
          />
        )}
      </div>
    )
  }

  const isAdding = tab === 'skills' ? addingSkill : addingMCP

  return (
    <>
      <div className="flex flex-wrap items-center gap-2">
        <SegmentedControl
          className="mr-auto w-auto"
          compact
          value={tab}
          onChange={(next) => {
            if (busy) return
            setTab(next)
            setAddingSkill(false)
            setAddingMCP(false)
            setEditingMCPName(null)
            setError('')
          }}
          options={[
            { value: 'skills', label: `Skills (${managedSkills.length + nativeSkills.length})` },
            { value: 'mcp', label: `MCP (${allServers.length})` },
          ]}
        />
        <Button
          size="sm"
          variant="ghost"
          aria-label="刷新扩展列表"
          title="重新扫描本机 Harness 配置"
          disabled={busy}
          icon={<RefreshCw size={13} />}
          onClick={() => {
            setError('')
            setReloadTick((v) => v + 1)
          }}
        />
        <Button
          size="sm"
          variant={isAdding ? 'secondary' : 'primary'}
          disabled={busy}
          aria-expanded={isAdding}
          icon={isAdding ? undefined : <Plus size={14} />}
          onClick={() => {
            setError('')
            if (tab === 'skills') {
              setAddingSkill(!addingSkill)
            } else {
              setEditingMCPName(null)
              setAddingMCP(!addingMCP)
            }
          }}
        >
          {isAdding ? '取消' : tab === 'skills' ? '导入技能' : '添加 MCP'}
        </Button>
      </div>

      {error && <p className="mt-3" role="alert">{error}</p>}

      {tab === 'skills' ? (
        <>
          {addingSkill && (
            <div className="settings-form">
              <div>
                <FieldLabel htmlFor="aio-skill-source">技能目录或 Git 仓库地址</FieldLabel>
                <TextInput
                  id="aio-skill-source"
                  value={skillSource}
                  onChange={(e) => setSkillSource(e.target.value)}
                  disabled={busy}
                  placeholder="包含 SKILL.md 的本地目录或 GitHub 地址"
                />
              </div>
              <p className="settings-sub">导入会更新同名托管技能，并同步到支持的 Agent。请只使用可信来源。</p>
              <div className="flex flex-wrap items-center justify-end gap-2">
                <Button
                  size="sm"
                  variant="primary"
                  loading={busy}
                  disabled={!skillSource.trim() || busy}
                  onClick={() => void runAction(() => client.importSkill(skillSource.trim()), () => {
                    setAddingSkill(false)
                    setSkillSource('')
                  })}
                >
                  导入并同步
                </Button>
              </div>
            </div>
          )}
          <h3 className="settings-label mt-5">AIO 管理 · {managedSkills.length}</h3>
          {managedSkills.length ? managedSkills.map(renderSkill) : <p className="settings-note">还没有导入技能。</p>}
          {nativeSkills.length > 0 && (
            <div className="settings-section">
              <h3 className="settings-label mt-4">Agent 原生 · {nativeSkills.length}</h3>
              <p className="settings-sub">这些技能由各自的 CLI 管理，在此仅供查看。</p>
              {nativeSkills.map(renderSkill)}
            </div>
          )}
        </>
      ) : (
        <>
          <div className="mt-3 flex flex-wrap items-center gap-1.5" role="group" aria-label="按 Harness 筛选 MCP">
            <Button
              size="xs"
              variant={harnessFilter === 'all' ? 'secondary' : 'ghost'}
              aria-pressed={harnessFilter === 'all'}
              onClick={() => setHarnessFilter('all')}
            >
              全部 ({allServers.length})
            </Button>
            {HARNESS_TARGETS.map((target) => {
              const count = allServers.filter((srv) => {
                const effective = srv.agents?.length ? srv.agents : HARNESS_TARGETS.map((t) => t.id)
                return effective.includes(target.id) || Boolean(srv.synced_to?.includes(target.id))
              }).length
              return (
                <Button
                  key={target.id}
                  size="xs"
                  variant={harnessFilter === target.id ? 'secondary' : 'ghost'}
                  aria-pressed={harnessFilter === target.id}
                  onClick={() => setHarnessFilter(target.id)}
                >
                  {target.label} ({count})
                </Button>
              )
            })}
          </div>

          {addingMCP && (
            <MCPForm
              mode="create"
              existingNames={allServers.map((s) => s.name)}
              templates={templates}
              defaultHarnesses={defaultHarnesses}
              busy={busy}
              testing={testingName === '__draft__'}
              onTest={(draft) => void runHealthTest({ ...draft, name: '__draft__' })}
              testResult={healthByName['__draft__']}
              onCancel={() => { setAddingMCP(false); setError('') }}
              onSave={(draft) => void runAction(() => client.upsertMCP(draft), () => {
                setAddingMCP(false)
                setHealthByName((prev) => {
                  const next = { ...prev }
                  delete next['__draft__']
                  return next
                })
              })}
            />
          )}

          {filteredServers.length === 0 ? (
            <EmptyState className="mt-4">
              <div className="font-medium text-[var(--text-primary)]">
                {allServers.length === 0 ? '还没有配置 MCP 服务' : `当前 ${harnessLabel(harnessFilter)} 下暂无 MCP 服务`}
              </div>
              <p className="mt-1">可直接添加新的 MCP 服务，或将其他 Harness 现有的 MCP 编辑并同步到此 Harness。</p>
            </EmptyState>
          ) : (
            <>
              <div className="mt-4">
                <h3 className="settings-label">AIO 统一管理 · {managedMCPs.length}</h3>
                {managedMCPs.length > 0 ? (
                  managedMCPs.map(renderMCPRow)
                ) : (
                  <p className="settings-sub">新增或编辑任意 MCP 后，将在此统一管理并跨 Harness 同步。</p>
                )}
              </div>

              {nativeMCPs.length > 0 && (
                <div className="settings-section">
                  <h3 className="settings-label mt-4">Harness 现有 · {nativeMCPs.length}</h3>
                  <p className="settings-sub">
                    自动发现自本机 Harness 配置文件；可直接启停、测试、移除，或点击编辑同步到其他 Harness。
                  </p>
                  {nativeMCPs.map(renderMCPRow)}
                </div>
              )}
            </>
          )}
        </>
      )}
    </>
  )
}

function ExtensionActions({ name, enabled, busy, toggle, remove }: {
  name: string; enabled: boolean; busy: boolean; toggle: () => void; remove: () => void
}) {
  const [confirm, setConfirm] = useState(false)
  if (confirm) {
    return (
      <div className="flex flex-wrap items-center justify-end gap-1.5">
        <Button size="xs" variant="secondary" disabled={busy} onClick={() => setConfirm(false)}>取消</Button>
        <Button size="xs" variant="danger" disabled={busy} onClick={remove}>确认移除</Button>
      </div>
    )
  }
  return (
    <>
      <button
        type="button"
        role="switch"
        className="settings-switch"
        aria-checked={enabled}
        aria-label={enabled ? `停用 ${name}` : `启用 ${name}`}
        title={enabled ? '点击停用' : '点击启用'}
        disabled={busy}
        onClick={toggle}
      />
      <button
        type="button"
        className="settings-icon"
        aria-label={'移除 ' + name}
        title="移除"
        disabled={busy}
        onClick={() => setConfirm(true)}
      >
        <Trash2 size={14} />
      </button>
    </>
  )
}

function MCPForm({
  mode,
  initial,
  existingNames,
  templates = [],
  defaultHarnesses,
  busy,
  testing,
  testResult,
  onTest,
  onCancel,
  onSave,
}: {
  mode: 'create' | 'edit'
  initial?: MCPServer
  existingNames: string[]
  templates?: MCPTemplate[]
  defaultHarnesses: HarnessID[]
  busy: boolean
  testing: boolean
  testResult?: MCPHealthResult
  onTest: (server: MCPServer) => void
  onCancel: () => void
  onSave: (server: MCPServer) => void
}) {
  const [name, setName] = useState(initial?.name ?? '')
  const [transport, setTransport] = useState<MCPServer['transport']>(initial?.transport ?? 'stdio')
  const [command, setCommand] = useState(initial?.command ?? '')
  const [args, setArgs] = useState((initial?.args ?? []).join('\n'))
  const [url, setUrl] = useState(initial?.url ?? '')
  const [envText, setEnvText] = useState(formatKeyValueMap(initial?.env, '='))
  const [headersText, setHeadersText] = useState(formatKeyValueMap(initial?.headers, ': '))
  const [agents, setAgents] = useState<string[]>(() => {
    if (initial) {
      return initial.agents?.length ? [...initial.agents] : HARNESS_TARGETS.map((t) => t.id)
    }
    return [...defaultHarnesses]
  })
  const [kvError, setKvError] = useState('')

  const trimmedName = name.trim()
  const duplicate = mode === 'create' && existingNames.includes(trimmedName)
  const validName = isValidMCPName(trimmedName)
  const endpointComplete = transport === 'stdio'
    ? Boolean(command.trim())
    : /^https?:\/\/[^\s]+$/.test(url.trim())

  function applyTemplate(tpl: MCPTemplate) {
    setKvError('')
    if (tpl.id !== 'custom-stdio' && tpl.id !== 'custom-http') {
      setName(tpl.id)
    }
    setTransport(tpl.transport)
    if (tpl.transport === 'stdio') {
      setCommand(tpl.command ?? '')
      setArgs(tpl.args ? tpl.args.split(/\s+/).filter(Boolean).join('\n') : '')
      setUrl('')
    } else {
      setUrl(tpl.url ?? '')
      setCommand('')
      setArgs('')
    }
  }

  function buildPayload(): MCPServer | null {
    setKvError('')
    if (transport === 'stdio') {
      const parsedEnv = parseKeyValueLines(envText, '=')
      if (parsedEnv.error) {
        setKvError(parsedEnv.error)
        return null
      }
      return {
        name: trimmedName,
        transport,
        command: command.trim(),
        args: args.split('\n').map((l) => l.trim()).filter(Boolean),
        env: parsedEnv.map,
        agents,
        enabled: initial ? initial.enabled : true,
      }
    }
    const parsedHeaders = parseKeyValueLines(headersText, ':')
    if (parsedHeaders.error) {
      setKvError(parsedHeaders.error)
      return null
    }
    return {
      name: trimmedName,
      transport,
      url: url.trim(),
      headers: parsedHeaders.map,
      agents,
      enabled: initial ? initial.enabled : true,
    }
  }

  const canSubmit = validName && !duplicate && endpointComplete && agents.length > 0 && !busy

  return (
    <fieldset disabled={busy} className="settings-form">
      {mode === 'create' && templates.length > 0 && (
        <div>
          <FieldLabel>快捷模板（可选）</FieldLabel>
          <div className="flex flex-wrap gap-1.5">
            {templates.map((tpl) => (
              <Button
                key={tpl.id}
                size="xs"
                variant="secondary"
                title={tpl.desc}
                onClick={() => applyTemplate(tpl)}
              >
                {tpl.name}
              </Button>
            ))}
          </div>
        </div>
      )}

      {mode === 'edit' && !initial?.managed && (
        <p className="settings-sub">
          保存后将把该 Harness 原生 MCP 纳入 AIO 统一托管，并按下方勾选同步到对应 Harness。
        </p>
      )}

      <div>
        <FieldLabel htmlFor={`mcp-name-${mode}`}>服务名称</FieldLabel>
        <TextInput
          id={`mcp-name-${mode}`}
          value={name}
          readOnly={mode === 'edit'}
          placeholder="如 fetch、github、workhub"
          onChange={(e) => setName(e.target.value)}
        />
        {duplicate && <p role="alert" className="mt-1">已存在同名 MCP 服务，请直接在列表中编辑它或更换名称。</p>}
        {!validName && name && <p role="alert" className="mt-1">名称不能包含空白、引号、方括号或斜杠。</p>}
      </div>

      <SelectField
        label="传输方式"
        value={transport}
        options={[
          { value: 'stdio', label: 'stdio（本地命令）' },
          { value: 'http', label: 'http（Streamable HTTP）' },
          { value: 'sse', label: 'sse（Server-Sent Events）' },
        ]}
        onChange={(value) => {
          setTransport(value as MCPServer['transport'])
          setKvError('')
        }}
      />

      {transport === 'stdio' ? (
        <>
          <div>
            <FieldLabel htmlFor={`mcp-cmd-${mode}`}>启动命令</FieldLabel>
            <TextInput
              id={`mcp-cmd-${mode}`}
              value={command}
              placeholder="如 npx / uvx / node / 本地可执行文件路径"
              onChange={(e) => setCommand(e.target.value)}
            />
          </div>
          <div>
            <FieldLabel htmlFor={`mcp-args-${mode}`}>启动参数（每行一个，可选）</FieldLabel>
            <TextArea
              id={`mcp-args-${mode}`}
              value={args}
              rows={2}
              placeholder={'-y\n@modelcontextprotocol/server-filesystem\n.'}
              onChange={(e) => setArgs(e.target.value)}
            />
          </div>
          <div>
            <FieldLabel htmlFor={`mcp-env-${mode}`}>环境变量（每行 KEY=VALUE，可选）</FieldLabel>
            <TextArea
              id={`mcp-env-${mode}`}
              value={envText}
              rows={2}
              placeholder="API_TOKEN=..."
              onChange={(e) => { setEnvText(e.target.value); setKvError('') }}
            />
          </div>
        </>
      ) : (
        <>
          <div>
            <FieldLabel htmlFor={`mcp-url-${mode}`}>服务地址</FieldLabel>
            <TextInput
              id={`mcp-url-${mode}`}
              type="url"
              value={url}
              placeholder="https://example.com/mcp"
              onChange={(e) => setUrl(e.target.value)}
            />
          </div>
          <div>
            <FieldLabel htmlFor={`mcp-headers-${mode}`}>HTTP 请求头（每行 Header: Value，可选）</FieldLabel>
            <TextArea
              id={`mcp-headers-${mode}`}
              value={headersText}
              rows={2}
              placeholder="Authorization: Bearer ..."
              onChange={(e) => { setHeadersText(e.target.value); setKvError('') }}
            />
          </div>
        </>
      )}

      <div>
        <FieldLabel>同步到 Harness</FieldLabel>
        <div className="flex flex-wrap gap-2">
          {HARNESS_TARGETS.map((target) => {
            const checked = agents.includes(target.id)
            return (
              <label
                key={target.id}
                className="inline-flex cursor-pointer items-center gap-1.5 rounded-[8px] border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1 text-[12px] text-[var(--text-primary)]"
              >
                <input
                  type="checkbox"
                  checked={checked}
                  onChange={(e) => setAgents(e.target.checked
                    ? [...agents, target.id]
                    : agents.filter((a) => a !== target.id))}
                />
                <span>{target.label}</span>
              </label>
            )
          })}
        </div>
        {agents.length === 0 && <p role="alert" className="mt-1">请至少选择一个目标 Harness。</p>}
      </div>

      {kvError && <p role="alert">{kvError}</p>}
      {testResult && (
        <div>
          <Badge tone={testResult.ok ? 'success' : 'danger'}>{testResult.detail}</Badge>
        </div>
      )}

      <div className="flex flex-wrap items-center justify-end gap-2">
        <Button size="sm" variant="ghost" onClick={onCancel}>取消</Button>
        <Button
          size="sm"
          variant="secondary"
          loading={testing}
          disabled={!endpointComplete || busy || testing}
          icon={<Activity size={13} />}
          onClick={() => {
            const payload = buildPayload()
            if (payload) onTest(payload)
          }}
        >
          测试
        </Button>
        <Button
          size="sm"
          variant="primary"
          loading={busy}
          disabled={!canSubmit}
          onClick={() => {
            const payload = buildPayload()
            if (payload) onSave(payload)
          }}
        >
          {mode === 'create' ? '添加并同步' : '保存并同步'}
        </Button>
      </div>
    </fieldset>
  )
}
