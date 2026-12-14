import type {
  AgentPersona,
  ExtensionOverview,
  MCPServer,
  AgentProtoEvent,
  DaemonEvent,
  EndpointConfig,
  FSFileContent,
  FSPreview,
  FSSearchMatch,
  FSTreeEntry,
  GitBranchInfo,
  GitFileDiffContent,
  GitRepoStatus,
  InboxItem,
  InlineDiffComment,
  MemoryItem,
  MemoryKind,
  MemoryScope,
  OpenIDEInfo,
  Project,
  ProjectMember,
  QuickNotesPayload,
  Run,
  RoomMessage,
  RunEventsSnapshot,
  RunningService,
  RunTelemetry,
  SSHHostConfig,
  StateSnapshot,
  Task,
  TaskAssignment,
  TaskGroup,
  TaskOverviewPayload,
  TaskRelayConfig,
  TaskRoomPayload,
  TaskStage,
  TerminalSession,
  UsageTrendReport,
} from '../types'
import { hasDirectorySuffix, isAbsolutePath } from '../utils/previewPath'

const STORAGE_KEY = 'aio_desktop_endpoint_v1'

export function loadSavedEndpoint(): EndpointConfig | null {
  try {
    const raw = localStorage.getItem(STORAGE_KEY)
    if (!raw) return null
    const parsed = JSON.parse(raw) as EndpointConfig
    if (parsed.url) return parsed
  } catch {
    // ignore storage errors
  }
  return null
}

export function saveEndpoint(ep: EndpointConfig): void {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(ep))
  } catch {
    // ignore storage errors
  }
}

export async function resolveInitialEndpoint(): Promise<EndpointConfig | null> {
  if (window.aioDesktop?.isElectron) {
    try {
      const ep = await window.aioDesktop.getEndpoint()
      if (ep?.url) {
        saveEndpoint(ep)
        return ep
      }
    } catch {
      // fall through
    }
  }

  const params = new URLSearchParams(window.location.search)
  const qUrl = params.get('url')?.trim()
  const qToken = params.get('token')?.trim() ?? ''
  if (qUrl) {
    const ep: EndpointConfig = { url: qUrl.replace(/\/+$/, ''), token: qToken }
    saveEndpoint(ep)
    return ep
  }

  // Embedded Web Cockpit served directly by `aio daemon` (`aio web`):
  // 1) If `?token=` was passed on launch, bind to current origin & scrub token from URL bar.
  const isHTTPOrigin =
    window.location.protocol === 'http:' || window.location.protocol === 'https:'
  if (isHTTPOrigin && qToken) {
    const ep: EndpointConfig = { url: window.location.origin, token: qToken }
    saveEndpoint(ep)
    try {
      params.delete('token')
      const cleanQS = params.toString()
      const cleanURL = `${window.location.pathname}${cleanQS ? `?${cleanQS}` : ''}${window.location.hash}`
      window.history.replaceState({}, '', cleanURL)
    } catch {
      // ignore history API restrictions
    }
    return ep
  }

  try {
    const res = await fetch('/__aio_bootstrap', { signal: AbortSignal.timeout(1000) })
    if (res.ok) {
      const ep = (await res.json()) as EndpointConfig
      if (ep.url) {
        saveEndpoint(ep)
        return ep
      }
    }
  } catch {
    // ignore when built statically
  }

  const saved = loadSavedEndpoint()
  if (saved) {
    return saved
  }

  // 2) PWA / bookmark relaunch against the embedded daemon origin using HttpOnly cookie auth.
  if (isHTTPOrigin) {
    try {
      const res = await fetch('/api/health', {
        credentials: 'same-origin',
        signal: AbortSignal.timeout(1200),
      })
      if (res.ok) {
        return { url: window.location.origin, token: '' }
      }
    } catch {
      // not served by daemon
    }
  }

  return null
}

export interface AgentModelCatalog {
  models: string[]
  labels?: Record<string, string>
  efforts?: Record<string, string[]>
  default_efforts?: Record<string, string>
  stale?: boolean
}

export class DaemonClient {
  private memberModels = false
  readonly baseURL: string
  readonly token: string

  constructor(ep: EndpointConfig) {
    this.baseURL = ep.url.replace(/\/+$/, '')
    this.token = ep.token || ''
  }

  private headers(extra?: Record<string, string>): Record<string, string> {
    const h: Record<string, string> = { ...extra }
    if (this.token) {
      h['Authorization'] = `Bearer ${this.token}`
    }
    return h
  }

  async request<T>(method: string, path: string, body?: unknown): Promise<T> {
    const init: RequestInit = {
      method,
      credentials: 'same-origin',
      headers: this.headers(body !== undefined ? { 'Content-Type': 'application/json' } : undefined),
    }
    if (body !== undefined) {
      init.body = JSON.stringify(body)
    }
    const res = await fetch(`${this.baseURL}${path}`, init)
    if (!res.ok) {
      let msg = `HTTP ${res.status}`
      try {
        const errObj = (await res.json()) as { error?: string }
        if (errObj.error) msg = errObj.error
      } catch {
        // ignore
      }
      throw new Error(msg)
    }
    return (await res.json()) as T
  }

  async health(): Promise<{
    ok: boolean
    version?: string
    pid?: number
    active_runs?: number
    active_structured_runs?: number
    binary_changed?: boolean
    started_at?: string
  }> {
    const health = await this.request<{
      ok: boolean
      member_models?: boolean
      version?: string
      pid?: number
      active_runs?: number
      active_structured_runs?: number
      binary_changed?: boolean
      started_at?: string
    }>('GET', '/api/health')
    this.memberModels = Boolean(health.member_models)
    return health
  }

  async getState(): Promise<StateSnapshot> {
    return this.request('GET', '/api/state')
  }

  // --- Terminals ---

  async listTerminals(): Promise<TerminalSession[]> {
    const res = await this.request<{ terminals: TerminalSession[] }>('GET', '/api/terminals')
    return res.terminals ?? []
  }

  async createTerminal(req: {
    context_id?: string
    title?: string
    dir?: string
    shell?: string
    ssh_host?: string
    cols?: number
    rows?: number
  }): Promise<TerminalSession> {
    return this.request('POST', '/api/terminals', req)
  }

  async renameTerminal(id: string, title: string): Promise<TerminalSession> {
    return this.request('PATCH', `/api/terminals/${encodeURIComponent(id)}`, { title })
  }

  async deleteTerminal(id: string): Promise<void> {
    await this.request('DELETE', `/api/terminals/${encodeURIComponent(id)}`)
  }

  async sendTerminalInput(id: string, text: string, submit = false): Promise<void> {
    await this.request('POST', `/api/terminals/${encodeURIComponent(id)}/send-input`, { text, submit })
  }

  async sessionPorts(id: string): Promise<number[]> {
    const res = await this.request<{ ports?: number[] }>('GET', `/api/sessions/${encodeURIComponent(id)}/ports`)
    return res.ports ?? []
  }

  async saveClipboardImage(
    dataBase64: string,
    mime = 'image/png',
    filename = '',
  ): Promise<{ path: string; size: number }> {
    return this.request('POST', '/api/clipboard/image', {
      data_base64: dataBase64,
      mime,
      filename,
    })
  }

  async deleteClipboardImage(path: string): Promise<void> {
    const qs = new URLSearchParams({ path })
    await this.request('DELETE', `/api/clipboard/image?${qs.toString()}`)
  }

  async listSSHHosts(): Promise<SSHHostConfig[]> {
    const res = await this.request<{ hosts: SSHHostConfig[] }>('GET', '/api/ssh/hosts')
    return res.hosts ?? []
  }

  // --- Projects, Tasks & Agent Runs ---

  async addProject(req: { repo_path: string; name?: string }): Promise<Project> {
    return this.request('POST', '/api/projects', req)
  }

  async createTask(req: {
    group_id?: string
    project_id?: string
    free_chat?: boolean
    title?: string
    prompt?: string
    agents?: string[]
    members?: Array<{
      agent: string
      model?: string
      effort?: string
      role?: string
      role_desc?: string
      perm_mode?: 'default' | 'auto' | 'plan' | 'yolo' | string
      is_lead?: boolean
    }>
    role?: string
    work_mode?: 'local' | 'shared' | 'isolated' | ''
    perm_mode?: 'default' | 'auto' | 'plan' | 'yolo'
    magpie_model?: string
  }): Promise<{ task: { id: string }; runs: { id: string }[] }> {
    if (!this.memberModels && req.members?.some((m) => m.model)) {
      const models = new Set(req.members.map((m) => m.model || ''))
      if (models.size > 1) throw new Error('为各成员分别选择模型需要加载新版 daemon。')
      return this.request('POST', '/api/tasks', { ...req, model: req.members[0].model })
    }
    return this.request('POST', '/api/tasks', req)
  }

  async addTaskRuns(
    taskId: string,
    req: {
      agents: string[]
      model?: string
      effort?: string
      role?: string
      role_desc?: string
      prompt?: string
      perm_mode?: 'default' | 'auto' | 'plan' | 'yolo'
      magpie_model?: string
    },
  ): Promise<{ runs?: { id: string }[] }> {
    const result = await this.request<Array<{ id: string }> | { runs?: { id: string }[] }>(
      'POST', `/api/tasks/${encodeURIComponent(taskId)}/runs`, req,
    )
    return Array.isArray(result) ? { runs: result } : result
  }

  // --- Multica-Inspired Personas, Delivery Pipeline, Inbox, Telemetry & Synced Quick Notes ---

  async listPersonas(): Promise<AgentPersona[]> {
    const res = await this.request<{ personas?: AgentPersona[] }>('GET', '/api/personas')
    return res.personas ?? []
  }

  async getInbox(): Promise<InboxItem[]> {
    const res = await this.request<{ items?: InboxItem[] }>('GET', '/api/inbox')
    return res.items ?? []
  }

  async setTaskStage(
    taskId: string,
    stage?: TaskStage,
    autoReviewAgent?: string,
  ): Promise<{ ok: boolean }> {
    const body: { stage?: TaskStage; auto_review_agent?: string } = {}
    if (stage !== undefined) body.stage = stage
    if (autoReviewAgent !== undefined) body.auto_review_agent = autoReviewAgent
    return this.request('POST', `/api/tasks/${encodeURIComponent(taskId)}/stage`, body)
  }

  async triggerTaskReview(
    taskId: string,
    reviewerAgent = '',
  ): Promise<{ run?: { id: string } }> {
    return this.request('POST', `/api/tasks/${encodeURIComponent(taskId)}/trigger-review`, {
      reviewer_agent: reviewerAgent,
    })
  }

  async runTelemetry(runId: string): Promise<RunTelemetry> {
    return this.request('GET', `/api/runs/${encodeURIComponent(runId)}/telemetry`)
  }

  clipboardImageURL(path: string): string {
    const qs = new URLSearchParams({ path })
    if (this.token) qs.set('token', this.token)
    return `${this.baseURL}/api/clipboard/image?${qs.toString()}`
  }

  fsImageURL(path: string, root = ''): string {
    const qs = new URLSearchParams({ path })
    if (root) qs.set('root', root)
    if (this.token) qs.set('token', this.token)
    return `${this.baseURL}/api/fs/image?${qs.toString()}`
  }

  async getQuickNotes(): Promise<QuickNotesPayload> {
    return this.request('GET', '/api/quick-notes')
  }

  async saveQuickNotes(payload: QuickNotesPayload): Promise<void> {
    await this.request('PUT', '/api/quick-notes', payload)
  }

  // --- Task Group Chat Room, Intermediate Artifacts, Relay & Overview ---

  async getTaskRoom(taskId: string): Promise<TaskRoomPayload> {
    return this.request('GET', `/api/tasks/${encodeURIComponent(taskId)}/room`)
  }

  async postRoomMessage(
    taskId: string,
    req: {
      content: string
      images?: string[]
      target_run_ids?: string[]
      audience_run_ids?: string[]
      workflow?: string
      policy?: string
      entry_id?: string
      queue_if_busy?: boolean
      discuss?: boolean
      max_rounds?: number
      target_roles?: string[]
      artifact_name?: string
      artifact_content?: string
      no_dispatch?: boolean
    },
  ): Promise<{ message: RoomMessage; dispatched?: string[]; queued?: string[]; warnings?: string[] }> {
    return this.request('POST', `/api/tasks/${encodeURIComponent(taskId)}/room/messages`, req)
  }

  async roomAction(taskId: string, action: 'cancel' | 'send_now' | 'interrupt_and_send' | 'end_discussion', message_id: string, run_id?: string) {
    return this.request('POST', `/api/tasks/${encodeURIComponent(taskId)}/room/action`, { action, message_id, run_id })
  }

  async updateTaskRelay(taskId: string, cfg: TaskRelayConfig): Promise<TaskRelayConfig> {
    return this.request('PUT', `/api/tasks/${encodeURIComponent(taskId)}/room/relay`, cfg)
  }

  async acceptTaskRoom(
    taskId: string,
    action: 'accept' | 'reopen',
    note = '',
  ): Promise<{ relay: TaskRelayConfig }> {
    return this.request('POST', `/api/tasks/${encodeURIComponent(taskId)}/room/accept`, { action, note })
  }

  async manualRelayMessage(
    taskId: string,
    req: { message_id?: string; target_run_id?: string; target_role?: string; extra_note?: string },
  ): Promise<{ ok: boolean }> {
    return this.request('POST', `/api/tasks/${encodeURIComponent(taskId)}/room/relay-manual`, req)
  }

  async readTaskArtifact(
    taskId: string,
    name: string,
  ): Promise<{ name: string; path: string; size: number; content: string }> {
    return this.request('GET', `/api/tasks/${encodeURIComponent(taskId)}/artifacts/${encodeURIComponent(name)}`)
  }

  taskArtifactRawURL(taskId: string, name: string): string {
    const qs = new URLSearchParams({ raw: '1' })
    if (this.token) qs.set('token', this.token)
    return `${this.baseURL}/api/tasks/${encodeURIComponent(taskId)}/artifacts/${encodeURIComponent(name)}?${qs.toString()}`
  }

  async getTaskOverview(taskId: string): Promise<TaskOverviewPayload> {
    return this.request('GET', `/api/tasks/${encodeURIComponent(taskId)}/overview`)
  }

  async getIDEOpenURL(folder: string, theme = 'linear'): Promise<OpenIDEInfo> {
    const qs = new URLSearchParams({ folder, theme })
    return this.request('GET', `/api/ide/open-url?${qs.toString()}`)
  }

  async createTaskGroup(name: string, task_id?: string): Promise<TaskGroup> {
    return this.request('POST', '/api/task-groups', { name, task_id })
  }

  async renameTaskGroup(id: string, name: string): Promise<TaskGroup> {
    return this.request('PATCH', `/api/task-groups/${encodeURIComponent(id)}`, { name })
  }

  async deleteTaskGroup(id: string): Promise<void> {
    await this.request('DELETE', `/api/task-groups/${encodeURIComponent(id)}`)
  }

  async deleteTask(taskId: string): Promise<void> {
    await this.request('DELETE', `/api/tasks/${encodeURIComponent(taskId)}`)
  }

  async renameTask(taskId: string, title: string): Promise<void> {
    await this.request('PATCH', `/api/tasks/${encodeURIComponent(taskId)}`, { title })
  }

  async updateTask(
    taskId: string,
    patch: { title?: string; lead_run_id?: string; group_id?: string; pinned?: boolean },
  ): Promise<Task> {
    return this.request<Task>('PATCH', `/api/tasks/${encodeURIComponent(taskId)}`, patch)
  }

  async updateProject(
    projectId: string,
    patch: {
      name?: string
      description?: string
      default_work_mode?: string
      team?: ProjectMember[]
      standards_note?: string
      standards_files?: string[]
    },
  ): Promise<Project> {
    return this.request<Project>('PATCH', `/api/projects/${encodeURIComponent(projectId)}`, patch)
  }

  async getProjectStandards(projectId: string): Promise<import('../types').ProjectStandardsResponse> {
    return this.request('GET', `/api/projects/${encodeURIComponent(projectId)}/standards`)
  }

  // --- Four-Layer Memory API ---

  async listMemories(filter?: {
    scope?: MemoryScope
    project_id?: string
    task_id?: string
    role?: string
    q?: string
  }): Promise<MemoryItem[]> {
    const qs = new URLSearchParams()
    if (filter?.scope) qs.set('scope', filter.scope)
    if (filter?.project_id) qs.set('project_id', filter.project_id)
    if (filter?.task_id) qs.set('task_id', filter.task_id)
    if (filter?.role) qs.set('role', filter.role)
    if (filter?.q) qs.set('q', filter.q)
    const suffix = qs.toString() ? `?${qs.toString()}` : ''
    const res = await this.request<{ items: MemoryItem[] }>('GET', `/api/memories${suffix}`)
    return res.items ?? []
  }

  async saveMemory(item: {
    id?: string
    scope: MemoryScope
    kind?: MemoryKind
    title: string
    content: string
    project_id?: string
    task_id?: string
    role?: string
    pinned?: boolean
    source_msg_id?: string
  }): Promise<MemoryItem> {
    return this.request<MemoryItem>('POST', '/api/memories', item)
  }

  async deleteMemory(id: string): Promise<void> {
    await this.request('DELETE', `/api/memories/${encodeURIComponent(id)}`)
  }

  // --- Team Collaboration APIs (Assignments, Cross-Review, Handoff Card, Worktree Isolate) ---

  async listAssignments(taskId: string): Promise<TaskAssignment[]> {
    const res = await this.request<{ assignments: TaskAssignment[] }>(
      'GET',
      `/api/tasks/${encodeURIComponent(taskId)}/assignments`,
    )
    return res.assignments ?? []
  }

  async claimAssignment(
    taskId: string,
    req: { title: string; scope?: string; owner_run_id: string; note?: string },
  ): Promise<TaskAssignment> {
    return this.request<TaskAssignment>(
      'POST',
      `/api/tasks/${encodeURIComponent(taskId)}/assignments`,
      req,
    )
  }

  async updateAssignment(
    taskId: string,
    aid: string,
    patch: { status?: TaskAssignment['status']; owner_run_id?: string; note?: string },
  ): Promise<TaskAssignment> {
    return this.request<TaskAssignment>(
      'PATCH',
      `/api/tasks/${encodeURIComponent(taskId)}/assignments/${encodeURIComponent(aid)}`,
      patch,
    )
  }

  async deleteAssignment(taskId: string, aid: string): Promise<void> {
    await this.request(
      'DELETE',
      `/api/tasks/${encodeURIComponent(taskId)}/assignments/${encodeURIComponent(aid)}`,
    )
  }

  async triggerCrossReview(
    taskId: string,
    req: {
      reviewer_run_id?: string
      mode?: 'review' | 'fix'
      focus?: string
      comments?: Array<Pick<InlineDiffComment, 'path' | 'line' | 'snippet' | 'comment'>>
    },
  ): Promise<{ message: RoomMessage; warnings?: string[] }> {
    return this.request('POST', `/api/tasks/${encodeURIComponent(taskId)}/review`, req)
  }

  async sendHandoffCard(
    taskId: string,
    req: {
      from_run_id?: string
      to_run_id: string
      summary?: string
      next_step?: string
      read_only?: boolean
    },
  ): Promise<{ message: RoomMessage; warnings?: string[] }> {
    return this.request('POST', `/api/tasks/${encodeURIComponent(taskId)}/handoff-card`, req)
  }

  async isolateRunWorktree(taskId: string, runId: string): Promise<Run> {
    return this.request<Run>(
      'POST',
      `/api/tasks/${encodeURIComponent(taskId)}/runs/${encodeURIComponent(runId)}/isolate`,
    )
  }

  async listAgentModels(agent: string, refresh = false): Promise<AgentModelCatalog> {
    if (!this.memberModels) {
      await this.health()
      if (!this.memberModels) throw new Error('当前服务版本尚未支持模型列表')
    }
    return this.request<AgentModelCatalog>('GET', `/api/agents/${encodeURIComponent(agent)}/models${refresh ? '?refresh=1' : ''}`)
  }

  async updateRun(
    runId: string,
    patch: { role?: string; role_desc?: string; model?: string; effort?: string },
  ): Promise<Run> {
    if (!this.memberModels && patch.model !== undefined) throw new Error('更改已有成员的模型需要加载新版 daemon。')
    return this.request<Run>('PATCH', `/api/runs/${encodeURIComponent(runId)}`, patch)
  }

  async adoptTask(taskId: string, req: { winner_run_id: string; strategy: 'squash' | 'merge' | 'rebase'; commit_msg?: string }): Promise<{ merged_branch: string; target_branch: string; warnings?: string[] }> {
    return this.request('POST', `/api/tasks/${encodeURIComponent(taskId)}/adopt`, req)
  }

  async deleteRun(runId: string): Promise<void> {
    await this.request('DELETE', `/api/runs/${encodeURIComponent(runId)}`)
  }

  async sendRunInput(runId: string, text: string, submit = true): Promise<void> {
    await this.request('POST', `/api/runs/${encodeURIComponent(runId)}/send-input`, { text, submit })
  }

  // --- Structured Native Protocol APIs (agy / codex) ---

  async getRunEvents(runId: string, afterSeq = 0, room = false): Promise<RunEventsSnapshot> {
    const qs = afterSeq > 0 ? `?after=${afterSeq}` : room ? '?view=room' : ''
    return this.request('GET', `/api/runs/${encodeURIComponent(runId)}/events${qs}`)
  }

  async sendRunMessage(
    runId: string,
    req: {
      text: string
      images?: string[]
      perm_mode?: 'default' | 'auto' | 'plan' | 'yolo'
      model?: string
    },
  ): Promise<{ ok: boolean }> {
    return this.request('POST', `/api/runs/${encodeURIComponent(runId)}/message`, req)
  }

  async interruptRun(runId: string): Promise<{ ok: boolean }> {
    return this.request('POST', `/api/runs/${encodeURIComponent(runId)}/interrupt`)
  }

  async compactRun(
    runId: string,
  ): Promise<{ ok: boolean; mode: string; message: string }> {
    return this.request('POST', `/api/runs/${encodeURIComponent(runId)}/compact`)
  }

  async answerRoomQuestion(taskId: string, messageId: string, answers: Record<string, string>) {
    return this.request<{ queued: boolean; saved: boolean }>(
      'POST', `/api/tasks/${encodeURIComponent(taskId)}/room/questions/${encodeURIComponent(messageId)}/answer`, { answers },
    )
  }

  async answerRunQuestion(runId: string, approvalId: string, answers: Record<string, string>) {
    return this.request('POST', `/api/runs/${encodeURIComponent(runId)}/approval`, { approval_id: approvalId, answers })
  }

  async respondRunApproval(
    runId: string,
    approvalId: string,
    decision: 'accept' | 'acceptForSession' | 'decline',
  ): Promise<{ ok: boolean }> {
    return this.request('POST', `/api/runs/${encodeURIComponent(runId)}/approval`, {
      approval_id: approvalId,
      decision,
    })
  }

  async handoffRunMode(
    runId: string,
    mode: 'pty' | 'structured',
    permMode?: 'default' | 'auto' | 'plan' | 'yolo',
  ): Promise<Run> {
    const body: Record<string, unknown> = { mode }
    if (permMode) body.perm_mode = permMode
    return this.request('POST', `/api/runs/${encodeURIComponent(runId)}/handoff`, body)
  }

  subscribeRunEvents(
    runId: string,
    afterSeq: number,
    onEvent: (ev: AgentProtoEvent) => void,
    onStatus?: (connected: boolean) => void,
  ): () => void {
    let closed = false
    let ws: WebSocket | null = null
    let reconnectTimer: number | null = null
    let lastSeq = afterSeq

    const connect = () => {
      if (closed) return
      const params: Record<string, string> = {}
      if (lastSeq > 0) params.after = String(lastSeq)
      ws = new WebSocket(this.wsURL(`/ws/runs/${encodeURIComponent(runId)}/events`, params))
      ws.onopen = () => onStatus?.(true)
      ws.onmessage = (msg) => {
        try {
          const parsed = JSON.parse(String(msg.data)) as AgentProtoEvent
          if (parsed.seq && parsed.seq > lastSeq) {
            lastSeq = parsed.seq
          }
          onEvent(parsed)
        } catch {
          // ignore malformed frame
        }
      }
      ws.onclose = () => {
        onStatus?.(false)
        if (!closed) {
          reconnectTimer = window.setTimeout(connect, 1500)
        }
      }
      ws.onerror = () => {
        ws?.close()
      }
    }

    connect()
    return () => {
      closed = true
      if (reconnectTimer !== null) window.clearTimeout(reconnectTimer)
      ws?.close()
    }
  }

  async restartRun(
    id: string,
    mode: 'auto' | 'fresh' = 'auto',
    permMode?: 'default' | 'auto' | 'plan' | 'yolo',
  ): Promise<void> {
    const body: Record<string, unknown> = {
      mode,
      cols: 120,
      rows: 34,
    }
    if (permMode) {
      body.perm_mode = permMode
    }
    await this.request('POST', `/api/runs/${encodeURIComponent(id)}/restart`, body)
  }

  async stopRun(id: string): Promise<void> {
    await this.request('POST', `/api/runs/${encodeURIComponent(id)}/stop`)
  }

  // --- Workspace Filesystem ---

  async listDirs(
    path = '',
    hidden = false,
  ): Promise<{
    path: string
    parent: string
    home: string
    is_git_repo?: boolean
    dirs: Array<{ name: string; path: string; is_git_repo?: boolean }>
  }> {
    const qs = new URLSearchParams()
    if (path) qs.set('path', path)
    if (hidden) qs.set('hidden', '1')
    return this.request('GET', `/api/fs/dirs?${qs.toString()}`)
  }

  async listFSTree(root: string, relPath = '', depth = 2): Promise<FSTreeEntry[]> {
    const qs = new URLSearchParams({ root, path: relPath, depth: String(depth) })
    const res = await this.request<{ entries: FSTreeEntry[] }>('GET', `/api/fs/tree?${qs.toString()}`)
    return res.entries ?? []
  }

  async readFSFile(root: string, relPath: string): Promise<FSFileContent> {
    const qs = new URLSearchParams({ root, path: relPath })
    return this.request('GET', `/api/fs/file?${qs.toString()}`)
  }

  async readExternalFSFile(absPath: string): Promise<FSFileContent> {
    const qs = new URLSearchParams({ path: absPath })
    return this.request('GET', `/api/fs/external-file?${qs.toString()}`)
  }

  async readFSPreview(root: string, path: string): Promise<FSPreview> {
    const absolute = isAbsolutePath(path)
    if (!hasDirectorySuffix(path)) {
      try {
        return absolute ? await this.readExternalFSFile(path) : await this.readFSFile(root, path)
      } catch (err) {
        // Extensionless files and directories look alike. Only the daemon can distinguish them.
        if (!(err instanceof Error) || err.message !== 'path is a directory') throw err
      }
    }
    if (!absolute) return { entries: await this.listFSTree(root, path, 1) }

    // Tree paths are relative to the listed folder. Keep external children absolute
    // so opening them still goes through the read-only external file checks.
    const entries = await this.listFSTree(path, '', 1)
    const prefix = path.replace(/[\\/]+$/, '') + '/'
    return { entries: entries.map((entry) => ({ ...entry, path: prefix + entry.path })) }
  }

  async writeFSFile(root: string, relPath: string, content: string): Promise<void> {
    await this.request('PUT', '/api/fs/file', { root, path: relPath, content })
  }

  async applyFSOp(root: string, op: 'mkdir' | 'create' | 'rename' | 'delete', path: string, newPath?: string): Promise<void> {
    await this.request('POST', '/api/fs/ops', { root, op, path, new_path: newPath })
  }

  async searchFS(root: string, query: string): Promise<FSSearchMatch[]> {
    const qs = new URLSearchParams({ root, q: query })
    const res = await this.request<{ matches: FSSearchMatch[] }>('GET', `/api/fs/search?${qs.toString()}`)
    return res.matches ?? []
  }

  async listAllFiles(root: string, limit = 5000): Promise<string[]> {
    const qs = new URLSearchParams({ root, limit: String(limit) })
    const res = await this.request<{ files: string[] }>('GET', `/api/fs/files?${qs.toString()}`)
    return res.files ?? []
  }

  async findDefinitions(
    root: string,
    file: string,
    symbol: string,
    lang: string,
  ): Promise<{ path: string; line: number; column: number; preview: string }[]> {
    const qs = new URLSearchParams({ root, file, symbol, lang })
    const res = await this.request<{
      definitions: { path: string; line: number; column: number; preview: string }[]
    }>('GET', `/api/fs/definition?${qs.toString()}`)
    return res.definitions ?? []
  }

  async openExternalIDE(root: string, path: string, line = 1, editor = 'auto'): Promise<{ editor: string }> {
    return this.request('POST', '/api/fs/open-external', { root, path, line, editor })
  }

  // --- Embedded OpenVSCode Server IDE ---

  async ideStatus(): Promise<{
    status: {
      supported: boolean
      version: string
      installed: boolean
      installing: boolean
      install_stage?: string
      install_pct?: number
      running: boolean
      starting: boolean
      port?: number
      base_path: string
      binary_path?: string
      install_dir: string
      last_error?: string
      installed_extensions?: string[]
      installing_extensions?: string[]
    }
    presets: {
      id: string
      name: string
      description: string
      extensions: string[]
      installed: boolean
      installing: boolean
    }[]
  }> {
    return this.request('GET', '/api/ide/status')
  }

  async installIDE(autoStart = true): Promise<void> {
    await this.request('POST', '/api/ide/install', { auto_start: autoStart })
  }

  async uninstallIDE(): Promise<void> {
    await this.request('DELETE', '/api/ide/install')
  }

  async startIDE(): Promise<void> {
    await this.request('POST', '/api/ide/start')
  }

  async stopIDE(): Promise<void> {
    await this.request('POST', '/api/ide/stop')
  }

  async installIDEExtensions(extensions: string[]): Promise<void> {
    await this.request('POST', '/api/ide/extensions/install', { extensions })
  }

  ideFrameURL(folder: string, theme = 'linear'): string {
    const qs = new URLSearchParams()
    if (this.token) qs.set('tkn', this.token)
    if (folder) qs.set('folder', folder)
    if (theme) qs.set('aio_theme', theme)
    return `${this.baseURL}/ide/?${qs.toString()}`
  }

  // --- Ecosystem APIs (M3 Control Center & Handoff) ---

  async getProxyConfig(): Promise<{ mode: string; http_proxy?: string; https_proxy?: string; all_proxy?: string }> {
    return this.request('GET', '/api/config/proxy')
  }

  async updateProxyConfig(cfg: { mode: string; http_proxy?: string; https_proxy?: string; all_proxy?: string }): Promise<void> {
    await this.request('PUT', '/api/config/proxy', cfg)
  }

  async magpieOverview(): Promise<any> {
    return this.request('GET', '/api/magpie/overview')
  }

  async magpieAddPreset(preset: string, apiKey: string): Promise<any> {
    return this.request('POST', '/api/magpie/provider/preset', { preset, api_key: apiKey })
  }

  async magpieAddCustom(req: { name: string; base_url: string; api_key: string; models: string }): Promise<any> {
    return this.request('POST', '/api/magpie/provider/custom', req)
  }

  async magpieTestProvider(id: string): Promise<any> {
    return this.request('POST', `/api/magpie/provider/${encodeURIComponent(id)}/test`)
  }

  async magpieRemoveProvider(id: string): Promise<any> {
    return this.request('DELETE', `/api/magpie/provider/${encodeURIComponent(id)}`)
  }

  async magpieBind(agent: string, route: string): Promise<any> {
    return this.request('POST', '/api/magpie/bind', { agent, route })
  }

  async magpieRedact(key: string, enabled: boolean): Promise<any> {
    return this.request('POST', '/api/magpie/redact', { key, enabled })
  }

  async magpieSync(): Promise<any> {
    return this.request('POST', '/api/magpie/sync')
  }

  async extensionsOverview(): Promise<ExtensionOverview> {
    return this.request('GET', '/api/extensions/overview')
  }

  async importSkill(source: string): Promise<unknown> {
    return this.request('POST', '/api/extensions/skills/import', { source })
  }

  async toggleSkill(dirName: string): Promise<unknown> {
    return this.request('POST', '/api/extensions/skills/toggle', { dir_name: dirName })
  }

  async removeSkill(name: string): Promise<unknown> {
    return this.request('DELETE', `/api/extensions/skills/${encodeURIComponent(name)}`)
  }

  async upsertMCP(srv: MCPServer): Promise<unknown> {
    return this.request('POST', '/api/extensions/mcp', srv)
  }

  async toggleMCP(name: string): Promise<unknown> {
    return this.request('POST', '/api/extensions/mcp/toggle', { name })
  }

  async removeMCP(name: string): Promise<unknown> {
    return this.request('DELETE', `/api/extensions/mcp/${encodeURIComponent(name)}`)
  }

  async handoffPresets(): Promise<{ id: string; label: string; description: string }[]> {
    const res = await this.request<{ presets: { id: string; label: string; description: string }[] }>('GET', '/api/handoff/presets')
    return res.presets ?? []
  }

  async handoffPreview(req: { source_run_id: string; target_agent: string; preset_id: string; custom_note?: string }): Promise<{ brief: string; summary: any }> {
    return this.request('POST', '/api/handoff/preview', req)
  }

  async handoffSend(req: { source_run_id: string; target_run_id?: string; target_agent: string; preset_id: string; custom_note?: string; brief?: string }): Promise<any> {
    return this.request('POST', '/api/handoff/send', req)
  }

  async getUsageTrend(days = 7, refresh = false): Promise<UsageTrendReport> {
    const qs = new URLSearchParams({ days: String(days) })
    if (refresh) qs.set('refresh', '1')
    return this.request<UsageTrendReport>('GET', `/api/stats/usage?${qs.toString()}`)
  }

  async listServices(root?: string): Promise<RunningService[]> {
    const qs = root ? `?${new URLSearchParams({ root }).toString()}` : ''
    const res = await this.request<{ services?: RunningService[] }>('GET', `/api/services${qs}`)
    return res.services ?? []
  }

  async stopService(pid: number): Promise<{ ok: boolean }> {
    return this.request<{ ok: boolean }>('POST', `/api/services/${pid}/stop`)
  }

  async probeQuota(): Promise<void> {
    await this.request('POST', '/api/quota/probe')
  }

  async gitStatus(root: string): Promise<GitRepoStatus> {
    const qs = new URLSearchParams({ root })
    return this.request('GET', `/api/git/status?${qs.toString()}`)
  }

  async gitFileDiff(root: string, relPath: string, staged = false): Promise<GitFileDiffContent> {
    const qs = new URLSearchParams({ root, path: relPath, staged: staged ? '1' : '0' })
    return this.request('GET', `/api/git/file-diff?${qs.toString()}`)
  }

  async gitStage(root: string, paths: string[], repoRel = ''): Promise<void> {
    await this.request('POST', '/api/git/stage', { root, paths, repo_rel: repoRel })
  }

  async gitUnstage(root: string, paths: string[], repoRel = ''): Promise<void> {
    await this.request('POST', '/api/git/unstage', { root, paths, repo_rel: repoRel })
  }

  async gitDiscard(root: string, path: string): Promise<void> {
    await this.request('POST', '/api/git/discard', { root, path })
  }

  async gitCommit(root: string, message: string, repoRel = ''): Promise<string> {
    const res = await this.request<{ output: string }>('POST', '/api/git/commit', {
      root,
      message,
      repo_rel: repoRel,
    })
    return res.output ?? ''
  }

  async gitBranches(root: string): Promise<GitBranchInfo[]> {
    const qs = new URLSearchParams({ root })
    const res = await this.request<{ branches: GitBranchInfo[] }>('GET', `/api/git/branches?${qs.toString()}`)
    return res.branches ?? []
  }

  // --- WebSockets ---

  wsURL(path: string, extraParams?: Record<string, string>): string {
    const u = new URL(this.baseURL)
    u.protocol = u.protocol === 'https:' ? 'wss:' : 'ws:'
    u.pathname = path
    if (extraParams) {
      for (const [k, v] of Object.entries(extraParams)) {
        u.searchParams.set(k, v)
      }
    }
    if (this.token) {
      u.searchParams.set('token', this.token)
    }
    return u.toString()
  }

  ptyWSURL(sessionId: string, cols?: number, rows?: number): string {
    const params: Record<string, string> = { mode: 'raw' }
    if (cols && cols >= 10) params.cols = String(cols)
    if (rows && rows >= 4) params.rows = String(rows)
    return this.wsURL(`/ws/runs/${encodeURIComponent(sessionId)}/pty`, params)
  }

  subscribeEvents(onEvent: (ev: DaemonEvent) => void, onStatus?: (connected: boolean) => void): () => void {
    let closed = false
    let ws: WebSocket | null = null
    let reconnectTimer: number | null = null

    const connect = () => {
      if (closed) return
      ws = new WebSocket(this.wsURL('/ws/events'))
      ws.onopen = () => onStatus?.(true)
      ws.onmessage = (ev) => {
        try {
          const parsed = JSON.parse(String(ev.data)) as DaemonEvent
          onEvent(parsed)
        } catch {
          // ignore
        }
      }
      ws.onclose = () => {
        onStatus?.(false)
        if (!closed) {
          reconnectTimer = window.setTimeout(connect, 1500)
        }
      }
      ws.onerror = () => {
        ws?.close()
      }
    }

    connect()
    return () => {
      closed = true
      if (reconnectTimer !== null) window.clearTimeout(reconnectTimer)
      ws?.close()
    }
  }
}

export function bytesToBase64(bytes: Uint8Array): string {
  let binary = ''
  const chunkSize = 0x8000
  for (let i = 0; i < bytes.length; i += chunkSize) {
    binary += String.fromCharCode(...bytes.subarray(i, i + chunkSize))
  }
  return btoa(binary)
}

export function stringToBase64(text: string): string {
  return bytesToBase64(new TextEncoder().encode(text))
}

export function base64ToBytes(b64: string): Uint8Array {
  const binary = atob(b64)
  const out = new Uint8Array(binary.length)
  for (let i = 0; i < binary.length; i++) {
    out[i] = binary.charCodeAt(i)
  }
  return out
}
