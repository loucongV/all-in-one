import { execFile, spawn, type ChildProcess } from 'node:child_process'
import fs from 'node:fs'
import net from 'node:net'
import os from 'node:os'
import path from 'node:path'
import { promisify } from 'node:util'

const execFileAsync = promisify(execFile)

export interface GatewayHostConnection {
  id: string
  kind: 'local' | 'ssh' | 'wsl'
  label: string
  url: string
  token: string
}

interface ActiveTunnel {
  id: string
  proc: ChildProcess
  conn: GatewayHostConnection
}

const activeTunnels = new Map<string, ActiveTunnel>()

function getFreeLocalPort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const srv = net.createServer()
    srv.unref()
    srv.on('error', reject)
    srv.listen(0, '127.0.0.1', () => {
      const addr = srv.address()
      const port = typeof addr === 'object' && addr ? addr.port : 0
      srv.close(() => resolve(port))
    })
  })
}

function findLinuxAioBinary(arch: string): string | null {
  const goArch = arch.includes('aarch64') || arch.includes('arm64') ? 'arm64' : 'amd64'
  const candidates = [
    path.resolve(process.resourcesPath || '', 'bin', `aio-linux-${goArch}`),
    path.resolve(__dirname, '..', '..', 'dist', `aio-linux-${goArch}`),
    path.join(os.homedir(), '.aio', 'bin', `aio-linux-${goArch}`),
  ]
  // If running on Linux with matching arch, local ./aio is already a static Linux binary!
  if (process.platform === 'linux' && ((process.arch === 'x64' && goArch === 'amd64') || (process.arch === 'arm64' && goArch === 'arm64'))) {
    candidates.unshift(path.resolve(__dirname, '..', '..', 'aio'))
  }
  for (const c of candidates) {
    if (c && fs.existsSync(c)) return c
  }
  return null
}

/**
 * Discovers installed WSL2 distributions on Windows via `wsl.exe -l -q`.
 */
export async function listWslDistros(): Promise<string[]> {
  if (process.platform !== 'win32') return []
  try {
    const { stdout } = await execFileAsync('wsl.exe', ['-l', '-q'], { encoding: 'buffer', timeout: 4000 })
    // wsl.exe outputs UTF-16LE on Windows.
    const text = stdout.toString('utf16le').replace(/\0/g, '')
    return text
      .split(/\r?\n/)
      .map((s) => s.trim())
      .filter((s) => s.length > 0 && !s.toLowerCase().startsWith('docker-desktop'))
  } catch {
    return []
  }
}

/**
 * Parses ~/.ssh/config locally in Electron Main Process so SSH hosts are always visible.
 */
export function listLocalSSHHosts(): { alias: string; host_name?: string; user?: string; port?: string }[] {
  const cfgPath = path.join(os.homedir(), '.ssh', 'config')
  if (!fs.existsSync(cfgPath)) return []
  const raw = fs.readFileSync(cfgPath, 'utf8')
  const hosts: { alias: string; host_name?: string; user?: string; port?: string }[] = []
  let active: number[] = []

  for (const rawLine of raw.split(/\r?\n/)) {
    const line = rawLine.trim()
    if (!line || line.startsWith('#')) continue
    const m = line.match(/^(\S+)[\s=]+(.+)$/)
    if (!m) continue
    const key = m[1].toLowerCase()
    const val = m[2].replace(/^"|"$/g, '').trim()
    if (key === 'host') {
      active = []
      for (const alias of val.split(/\s+/)) {
        if (/[*?!=]/.test(alias)) continue
        hosts.push({ alias })
        active.push(hosts.length - 1)
      }
    } else if (key === 'hostname') {
      for (const idx of active) if (!hosts[idx].host_name) hosts[idx].host_name = val
    } else if (key === 'user') {
      for (const idx of active) if (!hosts[idx].user) hosts[idx].user = val
    } else if (key === 'port') {
      for (const idx of active) if (!hosts[idx].port) hosts[idx].port = val
    }
  }
  const seen = new Set<string>()
  return hosts.filter((h) => {
    if (seen.has(h.alias)) return false
    seen.add(h.alias)
    return true
  })
}

async function waitHealth(url: string, timeoutMs = 6000): Promise<boolean> {
  const deadline = Date.now() + timeoutMs
  while (Date.now() < deadline) {
    try {
      const res = await fetch(`${url}/api/health`, { signal: AbortSignal.timeout(800) })
      if (res.ok) return true
    } catch {
      // retry
    }
    await new Promise((r) => setTimeout(r, 200))
  }
  return false
}

/**
 * IDEA Gateway-style SSH remote engine connector:
 * 1. Probes remote arch & ~/.aio/bin/aio
 * 2. Auto-uploads matching static Go binary if missing (works on air-gapped intranets!)
 * 3. Reuses or launches remote aio daemon on 127.0.0.1:0
 * 4. Opens an encrypted SSH local port-forwarding tunnel with keepalive
 */
export async function connectSSHGateway(hostAlias: string): Promise<GatewayHostConnection> {
  const id = `ssh:${hostAlias}`
  const existing = activeTunnels.get(id)
  if (existing && (await waitHealth(existing.conn.url, 1200))) {
    return existing.conn
  }
  if (existing) {
    existing.proc.kill('SIGTERM')
    activeTunnels.delete(id)
  }

  // 1. Probe remote OS/arch and existing binary
  const probeScript = 'echo "UNAME=$(uname -sm)"; [ -x "$HOME/.aio/bin/aio" ] && echo "HAS_BIN=1" || echo "HAS_BIN=0"'
  const { stdout: probeOut } = await execFileAsync(
    'ssh',
    ['-o', 'BatchMode=yes', '-o', 'ConnectTimeout=10', hostAlias, probeScript],
    { timeout: 15000 },
  )
  const unameLine = probeOut.split('\n').find((l) => l.startsWith('UNAME='))?.slice(6).trim() ?? 'Linux x86_64'
  const hasBin = probeOut.includes('HAS_BIN=1')

  // 2. Auto-upload static Linux binary if missing
  if (!hasBin) {
    const localBin = findLinuxAioBinary(unameLine)
    if (!localBin) {
      throw new Error(
        `远端 ${hostAlias} 未安装 ~/.aio/bin/aio，且本地未找到对应架构 (${unameLine}) 的静态二进制缓存（请先执行 make dist）。`,
      )
    }
    await new Promise<void>((resolve, reject) => {
      const upload = spawn(
        'ssh',
        [
          '-o', 'BatchMode=yes',
          hostAlias,
          'mkdir -p "$HOME/.aio/bin" && cat > "$HOME/.aio/bin/aio.tmp" && chmod +x "$HOME/.aio/bin/aio.tmp" && mv "$HOME/.aio/bin/aio.tmp" "$HOME/.aio/bin/aio"',
        ],
        { stdio: ['pipe', 'ignore', 'pipe'] },
      )
      let errText = ''
      upload.stderr?.on('data', (d) => (errText += String(d)))
      upload.on('error', reject)
      upload.on('close', (code) => {
        if (code === 0) resolve()
        else reject(new Error(`上传远端 aio 失败 (exit ${code}): ${errText}`))
      })
      fs.createReadStream(localBin).pipe(upload.stdin!)
    })
  }

  // 3. Ensure remote daemon is running and read its loopback endpoint + token
  const ensureDaemonScript = `
set -e
EP="$HOME/.aio/desktop-endpoint.json"
if [ -f "$EP" ]; then
  URL=$(grep -o '"url"[[:space:]]*:[[:space:]]*"[^"]*"' "$EP" | head -n1 | sed 's/.*:"\\([^"]*\\)"/\\1/')
  if [ -n "$URL" ] && curl -sf --max-time 1 "$URL/api/health" >/dev/null 2>&1; then
    cat "$EP"
    exit 0
  fi
fi
mkdir -p "$HOME/.aio"
nohup "$HOME/.aio/bin/aio" daemon --sock "$HOME/.aio/gateway.sock" --listen 127.0.0.1:0 >"$HOME/.aio/gateway.log" 2>&1 </dev/null &
for i in $(seq 1 40); do
  if [ -f "$EP" ]; then
    URL=$(grep -o '"url"[[:space:]]*:[[:space:]]*"[^"]*"' "$EP" | head -n1 | sed 's/.*:"\\([^"]*\\)"/\\1/')
    if [ -n "$URL" ] && curl -sf --max-time 1 "$URL/api/health" >/dev/null 2>&1; then
      cat "$EP"
      exit 0
    fi
  fi
  sleep 0.15
done
echo "REMOTE_DAEMON_TIMEOUT" >&2
exit 1
`
  const { stdout: epRaw } = await execFileAsync(
    'ssh',
    ['-o', 'BatchMode=yes', '-o', 'ConnectTimeout=10', hostAlias, ensureDaemonScript],
    { timeout: 20000 },
  )
  const remoteEp = JSON.parse(epRaw.trim()) as { url: string; token: string }
  const remotePort = new URL(remoteEp.url).port
  if (!remotePort) {
    throw new Error(`无法解析远端端口: ${remoteEp.url}`)
  }

  // 4. Establish encrypted SSH local port forwarding tunnel
  const localPort = await getFreeLocalPort()
  const tunnel = spawn(
    'ssh',
    [
      '-N',
      '-o', 'ExitOnForwardFailure=yes',
      '-o', 'ServerAliveInterval=15',
      '-o', 'ServerAliveCountMax=3',
      '-L', `127.0.0.1:${localPort}:127.0.0.1:${remotePort}`,
      hostAlias,
    ],
    { stdio: 'ignore' },
  )

  const localURL = `http://127.0.0.1:${localPort}`
  const ok = await waitHealth(localURL, 6000)
  if (!ok) {
    tunnel.kill('SIGTERM')
    throw new Error(`SSH 隧道建立超时 (${hostAlias})`)
  }

  const conn: GatewayHostConnection = {
    id,
    kind: 'ssh',
    label: `SSH: ${hostAlias}`,
    url: localURL,
    token: remoteEp.token || '',
  }
  activeTunnels.set(id, { id, proc: tunnel, conn })
  tunnel.on('exit', () => {
    if (activeTunnels.get(id)?.proc === tunnel) {
      activeTunnels.delete(id)
    }
  })
  return conn
}

/**
 * WSL2 Gateway connector (Windows -> WSL2 Linux distro via native WSL2 localhost forwarding).
 */
export async function connectWSLGateway(distro: string): Promise<GatewayHostConnection> {
  if (process.platform !== 'win32') {
    throw new Error('WSL2 Gateway 仅在 Windows 宿主机桌面端可用')
  }
  const ensureScript = `
set -e
EP="$HOME/.aio/desktop-endpoint.json"
if [ -f "$EP" ]; then
  URL=$(grep -o '"url"[[:space:]]*:[[:space:]]*"[^"]*"' "$EP" | head -n1 | sed 's/.*:"\\([^"]*\\)"/\\1/')
  if [ -n "$URL" ] && curl -sf --max-time 1 "$URL/api/health" >/dev/null 2>&1; then
    cat "$EP"
    exit 0
  fi
fi
BIN="$HOME/.aio/bin/aio"
if [ ! -x "$BIN" ]; then
  BIN=$(command -v aio || true)
fi
if [ -z "$BIN" ]; then
  echo "WSL 中未找到 aio 二进制（请将 aio-linux-amd64 放入 ~/.aio/bin/aio）" >&2
  exit 1
fi
mkdir -p "$HOME/.aio"
nohup "$BIN" daemon --listen 127.0.0.1:0 >"$HOME/.aio/wsl-gateway.log" 2>&1 </dev/null &
for i in $(seq 1 40); do
  if [ -f "$EP" ]; then
    URL=$(grep -o '"url"[[:space:]]*:[[:space:]]*"[^"]*"' "$EP" | head -n1 | sed 's/.*:"\\([^"]*\\)"/\\1/')
    if [ -n "$URL" ] && curl -sf --max-time 1 "$URL/api/health" >/dev/null 2>&1; then
      cat "$EP"
      exit 0
    fi
  fi
  sleep 0.15
done
exit 1
`
  const { stdout } = await execFileAsync('wsl.exe', ['-d', distro, '--', 'bash', '-lc', ensureScript], {
    timeout: 20000,
  })
  const ep = JSON.parse(stdout.trim()) as { url: string; token: string }
  return {
    id: `wsl:${distro}`,
    kind: 'wsl',
    label: `WSL: ${distro}`,
    url: ep.url,
    token: ep.token || '',
  }
}

export function disconnectGateway(id: string): void {
  const t = activeTunnels.get(id)
  if (t) {
    t.proc.kill('SIGTERM')
    activeTunnels.delete(id)
  }
}

export function listActiveGateways(): GatewayHostConnection[] {
  return Array.from(activeTunnels.values()).map((t) => t.conn)
}

export function cleanupAllTunnels(): void {
  for (const [, t] of activeTunnels) {
    t.proc.kill('SIGTERM')
  }
  activeTunnels.clear()
}
