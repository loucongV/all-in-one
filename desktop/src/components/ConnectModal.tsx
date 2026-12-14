import { useEffect, useState } from 'react'
import { Cloud, Laptop, PlugZap, Server, Terminal as TerminalIcon, X } from 'lucide-react'
import { resolveInitialEndpoint } from '../services/daemon'
import { useAppStore } from '../stores/appStore'
import type { GatewayHostConnection, SSHHostConfig } from '../types'

export function ConnectModal() {
  const {
    endpoint,
    connecting,
    connectError,
    connected,
    hostLabel,
    sshHosts: daemonSSHHosts,
    connect,
    setShowConnectModal,
  } = useAppStore()

  const [tab, setTab] = useState<'gateway' | 'manual'>('gateway')
  const [url, setUrl] = useState(endpoint?.url ?? 'http://127.0.0.1:19876')
  const [token, setToken] = useState(endpoint?.token ?? '')
  const [customSSH, setCustomSSH] = useState('')
  const [wslDistros, setWslDistros] = useState<string[]>([])
  const [localSSHHosts, setLocalSSHHosts] = useState<SSHHostConfig[]>([])
  const [activeGateways, setActiveGateways] = useState<GatewayHostConnection[]>([])
  const [gwBusy, setGwBusy] = useState<string | null>(null)
  const [gwErr, setGwErr] = useState<string | null>(null)

  const isElectron = Boolean(window.aioDesktop?.isElectron)
  const sshHosts = localSSHHosts.length > 0 ? localSSHHosts : daemonSSHHosts

  useEffect(() => {
    if (!window.aioDesktop?.gatewayDiscover) return
    void window.aioDesktop
      .gatewayDiscover()
      .then((res) => {
        setWslDistros(res.wslDistros ?? [])
        setLocalSSHHosts(res.sshHosts ?? [])
        setActiveGateways(res.active ?? [])
      })
      .catch(() => {})
  }, [])

  const handleManualSubmit = (e: React.FormEvent) => {
    e.preventDefault()
    if (!url.trim()) return
    void connect({ url: url.trim().replace(/\/+$/, ''), token: token.trim() }, 'Custom Remote')
  }

  const handleSwitchLocal = async () => {
    setGwBusy('local')
    setGwErr(null)
    try {
      const ep = await resolveInitialEndpoint()
      if (!ep) throw new Error('未检测到本机 aio daemon，请切到「手动连接」输入地址或先启动本机引擎')
      await connect(ep, 'Local')
    } catch (ex) {
      setGwErr(ex instanceof Error ? ex.message : String(ex))
    } finally {
      setGwBusy(null)
    }
  }

  const handleConnectSSH = async (alias: string) => {
    const trimmed = alias.trim()
    if (!trimmed) return
    if (!window.aioDesktop?.gatewayConnectSSH) {
      setGwErr(
        `当前在浏览器模式：请先在远端启动 ~/.aio/bin/aio daemon --listen 127.0.0.1:19876，再用 ssh -N -L 19876:127.0.0.1:19876 ${trimmed} 建隧道后在「手动连接」接入；或使用 Electron 桌面端享受一键全自动部署连接。`,
      )
      return
    }
    setGwBusy(`ssh:${trimmed}`)
    setGwErr(null)
    try {
      const conn = await window.aioDesktop.gatewayConnectSSH(trimmed)
      await connect({ url: conn.url, token: conn.token }, conn.label)
    } catch (ex) {
      setGwErr(ex instanceof Error ? ex.message : String(ex))
    } finally {
      setGwBusy(null)
    }
  }

  const handleConnectWSL = async (distro: string) => {
    if (!window.aioDesktop?.gatewayConnectWSL) return
    setGwBusy(`wsl:${distro}`)
    setGwErr(null)
    try {
      const conn = await window.aioDesktop.gatewayConnectWSL(distro)
      await connect({ url: conn.url, token: conn.token }, conn.label)
    } catch (ex) {
      setGwErr(ex instanceof Error ? ex.message : String(ex))
    } finally {
      setGwBusy(null)
    }
  }

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/65 p-4 backdrop-blur-xs">
      <div className="aio-modal w-full max-w-lg rounded-xl p-5">
        <div className="mb-4 flex items-center justify-between">
          <div className="flex items-center gap-2">
            <PlugZap className="h-4 w-4 text-sky-400" />
            <h3 className="text-sm font-semibold">主机与 Remote Gateway 连接</h3>
            <span className="rounded bg-white/5 px-1.5 py-0.5 text-[10px]" style={{ color: 'var(--text-muted)' }}>
              当前: {hostLabel}
            </span>
          </div>
          {connected && (
            <button
              type="button"
              onClick={() => setShowConnectModal(false)}
              className="rounded p-1 hover:bg-white/10"
            >
              <X className="h-4 w-4" />
            </button>
          )}
        </div>

        {/* Mode Tabs */}
        <div
          className="mb-4 flex gap-1 rounded-lg border p-0.5 text-xs"
          style={{ backgroundColor: 'var(--bg-canvas)', borderColor: 'var(--border-subtle)' }}
        >
          <button
            type="button"
            onClick={() => setTab('gateway')}
            className="flex-1 rounded-md py-1.5 font-medium"
            style={{
              backgroundColor: tab === 'gateway' ? 'var(--bg-panel)' : 'transparent',
              color: tab === 'gateway' ? 'var(--text-primary)' : 'var(--text-secondary)',
            }}
          >
            本机 / WSL2 / SSH Gateway
          </button>
          <button
            type="button"
            onClick={() => setTab('manual')}
            className="flex-1 rounded-md py-1.5 font-medium"
            style={{
              backgroundColor: tab === 'manual' ? 'var(--bg-panel)' : 'transparent',
              color: tab === 'manual' ? 'var(--text-primary)' : 'var(--text-secondary)',
            }}
          >
            手动直连 (URL + Token)
          </button>
        </div>

        {tab === 'gateway' ? (
          <div className="space-y-4 text-xs">
            {/* Local Machine */}
            <div>
              <div className="mb-1.5 text-[10px] font-semibold uppercase" style={{ color: 'var(--text-muted)' }}>
                本机引擎
              </div>
              <button
                type="button"
                disabled={gwBusy !== null}
                onClick={() => void handleSwitchLocal()}
                className="flex w-full items-center justify-between rounded-lg border px-3 py-2.5 text-left transition hover:border-sky-500/50"
                style={{ backgroundColor: 'var(--bg-canvas)', borderColor: 'var(--border-subtle)' }}
              >
                <span className="flex items-center gap-2 font-medium">
                  <Laptop className="h-4 w-4 text-sky-400" />
                  本机 (Local Daemon)
                </span>
                <span className="text-[11px]" style={{ color: 'var(--text-muted)' }}>
                  {gwBusy === 'local' ? '连接中…' : hostLabel === 'Local' && connected ? '当前已连' : '切换'}
                </span>
              </button>
            </div>

            {/* WSL2 Distros (Windows) */}
            {wslDistros.length > 0 && (
              <div>
                <div className="mb-1.5 text-[10px] font-semibold uppercase" style={{ color: 'var(--text-muted)' }}>
                  WSL2 Linux 发行版（免隧道直连）
                </div>
                <div className="space-y-1.5">
                  {wslDistros.map((d) => (
                    <button
                      key={d}
                      type="button"
                      disabled={gwBusy !== null}
                      onClick={() => void handleConnectWSL(d)}
                      className="flex w-full items-center justify-between rounded-lg border px-3 py-2 text-left transition hover:border-emerald-500/50"
                      style={{ backgroundColor: 'var(--bg-canvas)', borderColor: 'var(--border-subtle)' }}
                    >
                      <span className="flex items-center gap-2 font-medium">
                        <TerminalIcon className="h-4 w-4 text-emerald-400" />
                        WSL: {d}
                      </span>
                      <span className="text-[11px] text-emerald-400">
                        {gwBusy === `wsl:${d}` ? '拉起 WSL 引擎…' : '一键进入'}
                      </span>
                    </button>
                  ))}
                </div>
              </div>
            )}

            {/* SSH Remote Gateway */}
            <div>
              <div className="mb-1.5 flex items-center justify-between">
                <span className="text-[10px] font-semibold uppercase" style={{ color: 'var(--text-muted)' }}>
                  SSH Remote Gateway（类 IDEA Gateway · 自动部署静态引擎）
                </span>
                {!isElectron && (
                  <span className="text-[10px] text-amber-400">Electron 桌面端支持一键全自动</span>
                )}
              </div>

              <form
                onSubmit={(e) => {
                  e.preventDefault()
                  void handleConnectSSH(customSSH)
                }}
                className="mb-2 flex gap-1.5"
              >
                <input
                  value={customSSH}
                  onChange={(e) => setCustomSSH(e.target.value)}
                  placeholder="输入 SSH 别名或 user@host（复用 ~/.ssh/config）"
                  className="min-w-0 flex-1 rounded-lg border px-2.5 py-1.5 font-mono text-xs outline-none focus:border-sky-500"
                  style={{ backgroundColor: 'var(--bg-canvas)', borderColor: 'var(--border-subtle)' }}
                />
                <button
                  type="submit"
                  disabled={!customSSH.trim() || gwBusy !== null}
                  className="rounded-lg bg-sky-500 px-3 py-1.5 font-semibold text-slate-950 disabled:opacity-40"
                >
                  连接
                </button>
              </form>

              <div className="max-h-44 space-y-1 overflow-y-auto">
                {sshHosts.map((h) => {
                  const active = activeGateways.some((g) => g.id === `ssh:${h.alias}`)
                  return (
                    <button
                      key={h.alias}
                      type="button"
                      disabled={gwBusy !== null}
                      onClick={() => void handleConnectSSH(h.alias)}
                      className="flex w-full items-center justify-between rounded-lg border px-3 py-2 text-left transition hover:border-sky-500/50"
                      style={{ backgroundColor: 'var(--bg-canvas)', borderColor: 'var(--border-subtle)' }}
                    >
                      <span className="flex min-w-0 items-center gap-2">
                        {active ? (
                          <Cloud className="h-4 w-4 shrink-0 text-emerald-400" />
                        ) : (
                          <Server className="h-4 w-4 shrink-0 text-sky-400" />
                        )}
                        <span className="truncate font-medium">{h.alias}</span>
                        {h.host_name && (
                          <span className="truncate font-mono text-[10px]" style={{ color: 'var(--text-muted)' }}>
                            {h.user ? `${h.user}@` : ''}
                            {h.host_name}
                          </span>
                        )}
                      </span>
                      <span className="ml-2 shrink-0 text-[11px] text-sky-400">
                        {gwBusy === `ssh:${h.alias}` ? '部署并建隧道中…' : active ? '重连' : 'Gateway 连接'}
                      </span>
                    </button>
                  )
                })}
                {sshHosts.length === 0 && (
                  <div className="rounded-lg border border-dashed p-3 text-center text-[11px]" style={{ borderColor: 'var(--border-subtle)', color: 'var(--text-muted)' }}>
                    未在 ~/.ssh/config 检测到主机，可在上方直接输入 user@host 连接
                  </div>
                )}
              </div>
            </div>

            {(gwErr || connectError) && (
              <div className="rounded-lg border border-rose-500/30 bg-rose-500/10 px-3 py-2 text-xs text-rose-300">
                {gwErr || connectError}
              </div>
            )}
          </div>
        ) : (
          <form onSubmit={handleManualSubmit} className="space-y-3 text-xs">
            <p className="leading-relaxed" style={{ color: 'var(--text-secondary)' }}>
              启动带 TCP 监听的引擎后，填写地址与 Token 直连：
              <code
                className="mt-1.5 block rounded border px-2.5 py-1.5 font-mono text-[11px] text-sky-400"
                style={{ backgroundColor: 'var(--bg-canvas)', borderColor: 'var(--border-subtle)' }}
              >
                ./aio daemon --listen 127.0.0.1:19876
              </code>
            </p>

            <div>
              <label className="mb-1 block text-[11px] font-medium" style={{ color: 'var(--text-secondary)' }}>
                Daemon 地址
              </label>
              <input
                value={url}
                onChange={(e) => setUrl(e.target.value)}
                placeholder="http://127.0.0.1:19876"
                className="w-full rounded-lg border px-3 py-2 text-xs outline-none focus:border-sky-500"
                style={{ backgroundColor: 'var(--bg-canvas)', borderColor: 'var(--border-subtle)' }}
              />
            </div>

            <div>
              <label className="mb-1 block text-[11px] font-medium" style={{ color: 'var(--text-secondary)' }}>
                Bearer Token（在 ~/.aio/desktop-endpoint.json 查看）
              </label>
              <input
                value={token}
                onChange={(e) => setToken(e.target.value)}
                placeholder="自动生成或自定义 Token"
                className="w-full rounded-lg border px-3 py-2 font-mono text-xs outline-none focus:border-sky-500"
                style={{ backgroundColor: 'var(--bg-canvas)', borderColor: 'var(--border-subtle)' }}
              />
            </div>

            {connectError && (
              <div className="rounded-lg border border-rose-500/30 bg-rose-500/10 px-3 py-2 text-xs text-rose-300">
                连接失败：{connectError}
              </div>
            )}

            <div className="flex justify-end gap-2 pt-1">
              <button
                type="submit"
                disabled={connecting}
                className="rounded-lg bg-sky-500 px-4 py-2 text-xs font-semibold text-slate-950 transition hover:bg-sky-400 disabled:opacity-50"
              >
                {connecting ? '连接中…' : '立即连接'}
              </button>
            </div>
          </form>
        )}
      </div>
    </div>
  )
}
