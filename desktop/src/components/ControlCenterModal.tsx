import { useEffect, useState } from 'react'
import { Dialog, DialogBackdrop, DialogPanel, DialogTitle, Tab, TabGroup, TabList, TabPanel, TabPanels } from '@headlessui/react'
import { Bot, ChevronRight, Globe, Puzzle, Users, X } from 'lucide-react'
import type { DaemonClient } from '../services/daemon'
import { useAppStore } from '../stores/appStore'
import type { AgentInfo } from '../types'
import { getThemePreset } from '../theme/presets'
import { AgentBrandIcon, getAgentTone } from './AgentAvatar'
import { ExtensionSettings } from './ExtensionSettings'
import { TeamSettings } from './TeamSettings'
import './ControlCenter.css'

export function ControlCenterModal({ onClose }: { onClose: () => void }) {
  const client = useAppStore((s) => s.client)
  const agents = useAppStore((s) => s.agents)
  const [loadExtensions, setLoadExtensions] = useState(false)
  return (
    <Dialog open onClose={onClose} className="relative z-50">
      <DialogBackdrop className="fixed inset-0 bg-black/35 backdrop-blur-xs" />
      <div className="fixed inset-0 grid place-items-center p-3">
        <DialogPanel className="aio-modal aio-settings">
          <div className="flex items-center justify-between">
            <DialogTitle className="text-[17px] font-semibold">设置</DialogTitle>
            <button className="settings-icon" aria-label="关闭设置" onClick={onClose}><X size={17} /></button>
          </div>
          {client ? (
            <TabGroup key={client.baseURL} onChange={(index) => { if (index === 2) setLoadExtensions(true) }} className="flex min-h-0 flex-1 flex-col">
              <TabList className="settings-tabs" aria-label="设置分类">
                <Tab><Bot />Agent</Tab>
                <Tab><Users />角色与团队</Tab>
                <Tab><Puzzle />扩展</Tab>
              </TabList>
              <TabPanels className="min-h-0 flex-1">
                <TabPanel className="settings-panel" unmount={false}>
                  <AgentSettings client={client} agents={agents} />
                </TabPanel>
                <TabPanel className="settings-panel" unmount={false}>
                  <TeamSettings endpoint={client.baseURL} />
                </TabPanel>
                <TabPanel className="settings-panel" unmount={false}>
                  {loadExtensions && <ExtensionSettings client={client} />}
                </TabPanel>
              </TabPanels>
            </TabGroup>
          ) : <p role="status" className="settings-note">请先连接 AIO 服务。</p>}
        </DialogPanel>
      </div>
    </Dialog>
  )
}

function AgentSettings({ client, agents }: { client: DaemonClient; agents: AgentInfo[] }) {
  const available = agents.filter((a) => a.available)
  const missing = agents.filter((a) => !a.available)
  const [networkOpen, setNetworkOpen] = useState(false)
  const renderAgent = (agent: AgentInfo) => <AgentRow key={agent.name} agent={agent} client={client} />

  return (
    <>
      <h3 className="settings-label">可用 Agent · {available.length}</h3>
      {available.length ? available.map(renderAgent) : (
        <p className="settings-note">未检测到可用的 CLI。可以展开下方列表指定程序路径。</p>
      )}
      {missing.length > 0 && (
        <details className="settings-section" open={available.length === 0 || undefined}>
          <summary><ChevronRight size={14} />未检测到 · {missing.length}</summary>
          {missing.map(renderAgent)}
        </details>
      )}
      <div className="settings-section">
        <button className="settings-row" aria-expanded={networkOpen} onClick={() => setNetworkOpen(!networkOpen)}>
          <Globe size={16} />网络代理
          <ChevronRight className="ml-auto" size={15} />
        </button>
        {networkOpen && <NetworkSettings client={client} />}
      </div>
    </>
  )
}

function AgentRow({ agent, client }: { agent: AgentInfo; client: DaemonClient }) {
  const dark = useAppStore((s) => getThemePreset(s.theme).isDark)
  const tone = getAgentTone(agent.name)
  const [editing, setEditing] = useState(false)
  const [path, setPath] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState('')
  const resolved = agent.path || agent.custom_path || agent.binary

  async function save() {
    if (busy) return
    setBusy(true)
    setError('')
    try {
      const result = await client.request<{ agents: AgentInfo[] }>('POST', '/api/agents/binary', {
        name: agent.name, path: path.trim(),
      })
      if (useAppStore.getState().client === client) useAppStore.setState({ agents: result.agents })
      setEditing(false)
    } catch {
      setError('无法更新路径。请检查程序是否存在且有执行权限。')
    } finally {
      setBusy(false)
    }
  }

  return (
    <div className="settings-agent">
      <button className="settings-row" aria-expanded={editing} aria-label={`配置 ${agent.label}`} disabled={busy}
        onClick={() => {
          setError('')
          setPath(agent.custom_path ?? '')
          setEditing(!editing)
        }}>
        <span className="grid size-9 shrink-0 place-items-center rounded-xl"
          style={{ color: dark ? tone.darkFg : tone.lightFg, background: dark ? tone.darkBg : tone.lightBg }}>
          <AgentBrandIcon agent={agent.name} className="size-5" />
        </span>
        <span className="min-w-0 flex-1">
          <span className="font-medium">{agent.label}</span>
          <span className="settings-sub truncate" title={resolved}>{resolved}</span>
        </span>
        {agent.available && <span className="size-1.5 rounded-full bg-emerald-500" aria-label="可用" />}
        <ChevronRight size={15} />
      </button>
      {editing && (
        <form className="settings-form" onSubmit={(e) => { e.preventDefault(); void save() }}>
          <label>CLI 可执行文件路径
            <input placeholder={`留空自动查找 ${agent.binary}`} autoComplete="off"
              value={path} disabled={busy} onChange={(e) => setPath(e.target.value)} />
          </label>
          {error && <p role="alert">{error}</p>}
          <div className="settings-actions">
            <button type="button" className="settings-button" disabled={busy} onClick={() => setEditing(false)}>取消</button>
            <button className="aio-btn-primary" disabled={busy || path.trim() === (agent.custom_path ?? '')}>
              {busy ? '保存中…' : '保存路径'}
            </button>
          </div>
        </form>
      )}
    </div>
  )
}

type ProxySettings = Awaited<ReturnType<DaemonClient['getProxyConfig']>>
const networkModes = [['auto', '自动继承'], ['direct', '直连'], ['manual', '手动配置']] as const

function NetworkSettings({ client }: { client: DaemonClient }) {
  const [config, setConfig] = useState<ProxySettings>()
  const [retry, setRetry] = useState(0)
  const [error, setError] = useState('')
  const [saved, setSaved] = useState(false)
  const [busy, setBusy] = useState(false)
  useEffect(() => {
    let active = true
    setError('')
    client.getProxyConfig().then((data) => {
      if (active) setConfig({ ...data, mode: data.mode || 'auto' })
    }).catch(() => { if (active) setError('网络设置读取失败') })
    return () => { active = false }
  }, [client, retry])

  if (!config) return error ? (
    <p role="alert">{error} <button className="settings-button" onClick={() => setRetry(retry + 1)}>重试</button></p>
  ) : <p role="status" className="settings-note">正在读取网络设置…</p>

  async function save() {
    if (busy || !config) return
    setBusy(true)
    setError('')
    try {
      // The daemon replaces the full proxy configuration, including per-agent exclusions.
      await client.updateProxyConfig(config)
      setSaved(true)
    } catch {
      setError('保存失败，请检查连接后重试。')
    } finally {
      setBusy(false)
    }
  }

  function update(patch: Partial<ProxySettings>) {
    setConfig((prev) => prev && { ...prev, ...patch })
    setSaved(false)
    setError('')
  }

  return (
    <form className="settings-form" onSubmit={(e) => { e.preventDefault(); void save() }}>
      <div className="settings-options">
        {networkModes.map(([mode, text]) => (
          <button type="button" disabled={busy} key={mode} aria-pressed={config.mode === mode}
            onClick={() => update({ mode })}>{text}</button>
        ))}
      </div>
      {config.mode === 'manual' && (['http_proxy', 'https_proxy', 'all_proxy'] as const).map((key) => (
        <label key={key}>{key.toUpperCase()}
          <input autoComplete="off" disabled={busy} type="password" placeholder="未设置" value={config[key] ?? ''}
            onChange={(e) => update({ [key]: e.target.value })} />
        </label>
      ))}
      {error && <p role="alert">{error}</p>}
      <div className="settings-actions">
        {saved && <span role="status" className="settings-sub">代理已保存</span>}
        <button className="aio-btn-primary" disabled={busy || saved}>保存代理</button>
      </div>
    </form>
  )
}
