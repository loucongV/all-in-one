import { contextBridge, ipcRenderer } from 'electron'

export interface GatewayHostConnection {
  id: string
  kind: 'local' | 'ssh' | 'wsl'
  label: string
  url: string
  token: string
}

export interface AioDesktopBridge {
  isElectron: boolean
  platform: string
  getEndpoint: () => Promise<{ url: string; token: string; pid?: number }>
  openExternal: (url: string) => Promise<void>
  onShortcut: (cb: (action: string) => void) => () => void
  gatewayDiscover: () => Promise<{
    wslDistros: string[]
    sshHosts: { alias: string; host_name?: string; user?: string; port?: string }[]
    active: GatewayHostConnection[]
  }>
  gatewayConnectSSH: (hostAlias: string) => Promise<GatewayHostConnection>
  gatewayConnectWSL: (distro: string) => Promise<GatewayHostConnection>
  gatewayDisconnect: (id: string) => Promise<{ ok: boolean }>
}

const bridge: AioDesktopBridge = {
  isElectron: true,
  platform: process.platform,
  getEndpoint: () => ipcRenderer.invoke('aio:get-endpoint'),
  openExternal: (url: string) => ipcRenderer.invoke('aio:open-external', url),
  onShortcut: (cb: (action: string) => void) => {
    const handler = (_event: Electron.IpcRendererEvent, action: string) => cb(action)
    ipcRenderer.on('aio:shortcut', handler)
    return () => ipcRenderer.removeListener('aio:shortcut', handler)
  },
  gatewayDiscover: () => ipcRenderer.invoke('aio:gateway-discover'),
  gatewayConnectSSH: (hostAlias: string) => ipcRenderer.invoke('aio:gateway-connect-ssh', hostAlias),
  gatewayConnectWSL: (distro: string) => ipcRenderer.invoke('aio:gateway-connect-wsl', distro),
  gatewayDisconnect: (id: string) => ipcRenderer.invoke('aio:gateway-disconnect', id),
}

contextBridge.exposeInMainWorld('aioDesktop', bridge)
