import { useEffect, useState } from 'react'
import { Plus, Trash2 } from 'lucide-react'
import type { DaemonClient } from '../services/daemon'
import type { ExtensionOverview, MCPServer, SkillItem } from '../types'
import { SelectField } from './SelectField'

const targets = ['codex', 'agy', 'claude', 'cursor']

export function ExtensionSettings({ client }: { client: DaemonClient }) {
  const [skills, setSkills] = useState(true)
  const [data, setData] = useState<ExtensionOverview['snapshot']>()
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(false)
  const [retry, setRetry] = useState(0)
  const [adding, setAdding] = useState(false)
  const [source, setSource] = useState('')

  useEffect(() => {
    let active = true
    client.extensionsOverview().then(({ snapshot }) => {
      if (active) setData(snapshot)
    }).catch(() => { if (active) setError('扩展读取失败') })
    return () => { active = false }
  }, [client, retry])

  async function change(action: () => Promise<unknown>) {
    if (busy) return
    setBusy(true)
    setError('')
    try {
      await action()
      setAdding(false)
      setSource('')
      setData(undefined)
      setRetry((v) => v + 1)
    } catch (err) {
      const reason = err instanceof Error ? err.message : ''
      setError(reason.includes('已有同名 MCP 服务') ? reason : '操作失败，请检查来源和目录权限后重试。')
    } finally {
      setBusy(false)
    }
  }

  if (!data) return error ? (
    <p role="alert">{error} <button className="settings-button" onClick={() => {
      setError('')
      setRetry(retry + 1)
    }}>重试</button></p>
  ) : <p role="status" className="settings-note">正在读取扩展…</p>

  const managed = (data.Skills ?? []).filter((s) => s.managed)
  const native = (data.Skills ?? []).filter((s) => !s.managed)
  const servers = data.MCPServers ?? []
  function renderSkill(skill: SkillItem) {
    // The daemon identifies managed skills by directory, independently of the SKILL.md title.
    const dir = skill.source_path.split(/[\\/]/).pop()
    const editable = skill.managed && dir && dir !== '.' && dir !== '..'
    return (
      <div key={skill.source_path} className="settings-row">
        <div className="min-w-0 flex-1">
          <div className="truncate font-medium" title={skill.name}>{skill.name}</div>
          <div className="settings-sub truncate" title={skill.description}>{skill.description}</div>
          <div className="settings-sub">{skill.synced_to?.join(' · ')}</div>
        </div>
        {editable && <ExtensionActions name={skill.name} enabled={skill.enabled} busy={busy}
          toggle={() => void change(() => client.toggleSkill(dir))}
          remove={() => void change(() => client.removeSkill(dir))} />}
      </div>
    )
  }

  return (
    <>
      <div className="settings-actions">
        <div className="settings-options mr-auto">
          {['Skills', 'MCP'].map((label, i) => (
            <button key={label} disabled={busy} aria-pressed={skills === (i === 0)} onClick={() => {
              setSkills(i === 0)
              setAdding(false)
              setError('')
            }}>{label}</button>
          ))}
        </div>
        <button className="settings-button" disabled={busy} aria-expanded={adding}
          onClick={() => { setAdding(!adding); setError('') }}>
          {adding ? '取消' : <><Plus size={14} />{skills ? '导入技能' : '添加服务'}</>}
        </button>
      </div>
      {error && <p className="mt-3" role="alert">{error}</p>}
      {skills ? (
        <>
          {adding && (
            <div className="settings-form">
              <label>技能目录或 Git 仓库地址
                <input value={source} onChange={(e) => setSource(e.target.value)} disabled={busy} placeholder="包含 SKILL.md 的目录" />
              </label>
              <p className="settings-sub">导入会更新同名托管技能，并同步到支持的 Agent。请只使用可信来源。</p>
              <div className="settings-actions">
                <button className="aio-btn-primary" disabled={!source.trim() || busy}
                  onClick={() => void change(() => client.importSkill(source.trim()))}>{busy ? '导入中…' : '导入并同步'}</button>
              </div>
            </div>
          )}
          <h3 className="settings-label mt-5">AIO 管理 · {managed.length}</h3>
          {managed.length ? managed.map(renderSkill) : <p className="settings-note">还没有导入技能。</p>}
          {native.length > 0 && (
            <div className="settings-section">
              <h3 className="settings-label mt-4">Agent 原生 · {native.length}</h3>
              <p className="settings-sub">这些技能由各自的 CLI 管理，在此仅供查看。</p>
              {native.map(renderSkill)}
            </div>
          )}
        </>
      ) : (
        <>
          {adding && <MCPForm servers={servers} busy={busy} save={(server) => void change(() => client.upsertMCP(server))} />}
          <h3 className="settings-label mt-5">AIO 管理 · {servers.length}</h3>
          {!servers.length && <p className="settings-note">还没有添加 MCP 服务。</p>}
          {servers.map((server) => (
            <div className="settings-row" key={server.name}>
              <div className="min-w-0 flex-1">
                <div className="truncate font-medium">{server.name}</div>
                <div className="settings-sub">{server.transport} · {server.agents?.length ? server.agents.join(' · ') : '全部 Agent'}</div>
              </div>
              <ExtensionActions name={server.name} enabled={server.enabled} busy={busy}
                toggle={() => void change(() => client.toggleMCP(server.name))}
                remove={() => void change(() => client.removeMCP(server.name))} />
            </div>
          ))}
        </>
      )}
    </>
  )
}

function ExtensionActions({ name, enabled, busy, toggle, remove }: {
  name: string; enabled: boolean; busy: boolean; toggle: () => void; remove: () => void
}) {
  const [confirm, setConfirm] = useState(false)
  if (confirm) return (
    <div className="settings-actions">
      <button className="settings-button" disabled={busy} onClick={() => setConfirm(false)}>取消</button>
      <button className="settings-button text-rose-500" disabled={busy} onClick={remove}>确认移除</button>
    </div>
  )
  return (
    <>
      <button role="switch" className="settings-switch" aria-checked={enabled} aria-label={name} disabled={busy} onClick={toggle} />
      <button className="settings-icon" aria-label={'移除 ' + name} disabled={busy} onClick={() => setConfirm(true)}><Trash2 size={14} /></button>
    </>
  )
}

function MCPForm({ servers, busy, save }: { servers: MCPServer[]; busy: boolean; save: (server: MCPServer) => void }) {
  const [name, setName] = useState('')
  const [transport, setTransport] = useState<MCPServer['transport']>('stdio')
  const [command, setCommand] = useState('')
  const [args, setArgs] = useState('')
  const [url, setUrl] = useState('')
  const [agents, setAgents] = useState<string[]>([])
  const duplicate = servers.some((s) => s.name === name)
  const valid = /^[a-z0-9](?:[a-z0-9_-]*[a-z0-9])?$/.test(name)
  const complete = transport === 'stdio' ? command.trim() : /^https?:\/\/[^\s]+$/.test(url.trim())
  return (
    <fieldset disabled={busy} className="settings-form">
      <label>服务名称<input value={name} placeholder="小写字母、数字、连字符或下划线" onChange={(e) => setName(e.target.value)} /></label>
      {duplicate && <p role="alert">已有同名服务。</p>}
      {!valid && name && <p role="alert">请使用小写字母或数字开头和结尾。</p>}
      <SelectField label="传输方式" value={transport} options={['stdio', 'http', 'sse'].map((value) => ({ value, label: value }))}
        onChange={(value) => setTransport(value as MCPServer['transport'])} />
      {transport === 'stdio' ? (
        <>
          <label>启动命令<input value={command} placeholder="如 npx" onChange={(e) => setCommand(e.target.value)} /></label>
          <label>参数<textarea value={args} rows={2} placeholder="每行一个参数" onChange={(e) => setArgs(e.target.value)} /></label>
        </>
      ) : <label>服务地址<input type="url" value={url} onChange={(e) => setUrl(e.target.value)} /></label>}
      <div className="flex flex-wrap gap-3">
        <span>同步到</span>
        {targets.map((agent) => (
          <label key={agent} className="inline-flex items-center gap-1">
            <input type="checkbox" checked={agents.includes(agent)} onChange={(e) => setAgents(e.target.checked
              ? [...agents, agent] : agents.filter((a) => a !== agent))} />{agent}
          </label>
        ))}
      </div>
      <div className="settings-actions">
        <button className="aio-btn-primary" disabled={!valid || duplicate || !complete || !agents.length}
          onClick={() => save({ name, transport, agents, enabled: true, ...(transport === 'stdio'
            ? { command: command.trim(), args: args.split('\n').filter((arg) => arg.trim()) }
            : { url: url.trim() }) })}>添加并同步</button>
      </div>
    </fieldset>
  )
}
