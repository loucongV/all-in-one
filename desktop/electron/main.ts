import { app, BrowserWindow, ipcMain, shell } from 'electron'
import { spawn, type ChildProcess } from 'node:child_process'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import {
  cleanupAllTunnels,
  connectSSHGateway,
  connectWSLGateway,
  disconnectGateway,
  listActiveGateways,
  listLocalSSHHosts,
  listWslDistros,
} from './gateway'

interface EndpointInfo {
  url: string
  token: string
  pid?: number
}

let mainWindow: BrowserWindow | null = null
let sidecarProc: ChildProcess | null = null
let activeEndpoint: EndpointInfo | null = null

function resolveAioBinary(): string {
  if (process.env.AIO_BIN && fs.existsSync(process.env.AIO_BIN)) {
    return process.env.AIO_BIN
  }
  const candidates = [
    path.resolve(__dirname, '..', '..', 'aio'),
    path.resolve(process.resourcesPath || '', 'bin', process.platform === 'win32' ? 'aio.exe' : 'aio'),
    path.join(os.homedir(), '.aio', 'bin', process.platform === 'win32' ? 'aio.exe' : 'aio'),
    process.platform === 'win32' ? 'aio.exe' : 'aio',
  ]
  for (const c of candidates) {
    if (c.includes(path.sep) && fs.existsSync(c)) {
      return c
    }
  }
  return process.platform === 'win32' ? 'aio.exe' : 'aio'
}

async function probeEndpoint(ep: EndpointInfo): Promise<boolean> {
  try {
    const res = await fetch(`${ep.url}/api/health`, { signal: AbortSignal.timeout(800) })
    return res.ok
  } catch {
    return false
  }
}

async function discoverExistingEndpoint(): Promise<EndpointInfo | null> {
  const file = path.join(os.homedir(), '.aio', 'desktop-endpoint.json')
  try {
    const raw = fs.readFileSync(file, 'utf8')
    const parsed = JSON.parse(raw) as EndpointInfo
    if (parsed.url && (await probeEndpoint(parsed))) {
      return parsed
    }
  } catch {
    // No existing desktop endpoint; fall through to sidecar boot.
  }
  return null
}

async function ensureDaemonEndpoint(): Promise<EndpointInfo> {
  if (activeEndpoint && (await probeEndpoint(activeEndpoint))) {
    return activeEndpoint
  }
  const existing = await discoverExistingEndpoint()
  if (existing) {
    activeEndpoint = existing
    return existing
  }

  const bin = resolveAioBinary()
  const aioDir = path.join(os.homedir(), '.aio')
  fs.mkdirSync(aioDir, { recursive: true })
  // Use a dedicated desktop socket if a legacy TUI daemon already holds daemon.sock without TCP.
  const sockPath = path.join(aioDir, 'desktop-daemon.sock')

  return new Promise<EndpointInfo>((resolve, reject) => {
    const child = spawn(
      bin,
      ['daemon', '--sock', sockPath, '--listen', '127.0.0.1:0', '--print-endpoint'],
      { stdio: ['ignore', 'pipe', 'pipe'] },
    )
    sidecarProc = child

    let settled = false
    let stderrBuf = ''
    const timer = setTimeout(() => {
      if (!settled) {
        settled = true
        reject(new Error(`Timed out waiting for aio daemon (${bin}): ${stderrBuf}`))
      }
    }, 6000)

    child.stdout?.setEncoding('utf8')
    child.stdout?.on('data', (chunk: string) => {
      for (const line of chunk.split('\n')) {
        const prefix = 'AIO_ENDPOINT_JSON='
        if (line.startsWith(prefix)) {
          try {
            const ep = JSON.parse(line.slice(prefix.length)) as EndpointInfo
            activeEndpoint = ep
            if (!settled) {
              settled = true
              clearTimeout(timer)
              resolve(ep)
            }
          } catch {
            // ignore malformed line
          }
        }
      }
    })

    child.stderr?.setEncoding('utf8')
    child.stderr?.on('data', (chunk: string) => {
      stderrBuf += chunk
    })

    child.on('error', (err) => {
      if (!settled) {
        settled = true
        clearTimeout(timer)
        reject(err)
      }
    })

    child.on('exit', (code) => {
      sidecarProc = null
      if (!settled) {
        settled = true
        clearTimeout(timer)
        reject(new Error(`aio daemon exited (${code}): ${stderrBuf}`))
      }
    })
  })
}

function createWindow(): void {
  mainWindow = new BrowserWindow({
    width: 1440,
    height: 920,
    minWidth: 960,
    minHeight: 620,
    backgroundColor: '#0A0B0D',
    title: 'All-in-One',
    icon: path.join(__dirname, app.isPackaged ? '../dist/icon.png' : '../../assets/icon.png'),
    autoHideMenuBar: true,
    titleBarStyle: process.platform === 'darwin' ? 'hiddenInset' : 'default',
    webPreferences: {
      preload: path.join(__dirname, 'preload.cjs'),
      contextIsolation: true,
      nodeIntegration: false,
    },
  })

  // Intercept browser-reserved shortcuts so Terminal & Editor modes own Ctrl/Cmd+T, W, D, 1..3, B, F.
  mainWindow.webContents.on('before-input-event', (event, input) => {
    if (input.type !== 'keyDown') return
    const mod = process.platform === 'darwin' ? input.meta : input.control
    if (!mod || input.alt) return

    const k = input.key.toLowerCase()
    const send = (action: string) => {
      event.preventDefault()
      mainWindow?.webContents.send('aio:shortcut', action)
    }

    if (k === 't' && !input.shift) return send('new-tab')
    if (k === 'w' && !input.shift) return send('close-pane')
    if (k === 'd' && !input.shift) return send('split-right')
    if (k === 'd' && input.shift) return send('split-down')
    if (k === 'b' && !input.shift) return send('toggle-sidebar')
    if (k === 'f' && !input.shift) return send('find-in-pane')
    if (k === '1' && !input.shift) return send('mode-agent')
    if (k === '2' && !input.shift) return send('mode-terminal')
    if (k === '3' && !input.shift) return send('mode-editor')
  })

  mainWindow.webContents.setWindowOpenHandler(({ url }) => {
    void shell.openExternal(url)
    return { action: 'deny' }
  })

  const devUrl = process.env.AIO_DEV_URL
  if (devUrl) {
    void mainWindow.loadURL(devUrl)
  } else {
    void mainWindow.loadFile(path.join(__dirname, '..', 'dist', 'index.html'))
  }
}

ipcMain.handle('aio:get-endpoint', async () => {
  return ensureDaemonEndpoint()
})

ipcMain.handle('aio:open-external', async (_ev, url: string) => {
  if (url && /^https?:\/\//i.test(url)) {
    await shell.openExternal(url)
  }
})

ipcMain.handle('aio:gateway-discover', async () => {
  const [wslDistros, sshHosts] = await Promise.all([
    listWslDistros(),
    Promise.resolve(listLocalSSHHosts()),
  ])
  return {
    wslDistros,
    sshHosts,
    active: listActiveGateways(),
  }
})

ipcMain.handle('aio:gateway-connect-ssh', async (_ev, hostAlias: string) => {
  return connectSSHGateway(hostAlias)
})

ipcMain.handle('aio:gateway-connect-wsl', async (_ev, distro: string) => {
  return connectWSLGateway(distro)
})

ipcMain.handle('aio:gateway-disconnect', async (_ev, id: string) => {
  disconnectGateway(id)
  return { ok: true }
})

app.whenReady().then(async () => {
  try {
    await ensureDaemonEndpoint()
  } catch (err) {
    console.error('[aio-desktop] sidecar startup failed:', err)
  }
  createWindow()

  app.on('activate', () => {
    if (BrowserWindow.getAllWindows().length === 0) {
      createWindow()
    }
  })
})

app.on('window-all-closed', () => {
  if (process.platform !== 'darwin') {
    app.quit()
  }
})

// Intentionally leave detached/existing daemon alive; clean up local SSH tunnels on quit.
app.on('before-quit', () => {
  cleanupAllTunnels()
  if (sidecarProc && process.env.AIO_STOP_SIDECAR_ON_QUIT === '1') {
    sidecarProc.kill('SIGTERM')
  }
})
