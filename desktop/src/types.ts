import type { ThemePresetId } from './theme/presets'

export type ThemeMode = ThemePresetId
export type PanelKey = 'agent' | 'editor' | 'terminal'
export type ContextKind = 'task' | 'project' | 'standalone'

export interface EndpointConfig {
  url: string
  token: string
  pid?: number
}

export interface ProjectMember {
  id?: string
  name?: string
  agent: string
  role?: string
  role_desc?: string
  model?: string
  effort?: string
  perm_mode?: 'default' | 'auto' | 'plan' | 'yolo' | string
  is_lead?: boolean
  prompt_prefix?: string
}

export interface Project {
  id: string
  name: string
  description?: string
  repo_path: string
  is_git_repo: boolean
  is_multi_repo?: boolean
  sub_repo_count?: number
  default_work_mode?: 'shared' | 'local' | 'isolated' | string
  team?: ProjectMember[]
  standards_note?: string
  standards_files?: string[]
}

export interface ProjectStandardSource {
  rel_path: string
  abs_path: string
  source: 'auto' | 'custom' | string
  size_bytes: number
  updated_at: string
  summary: string
}

export interface ProjectStandardsResponse {
  project_id: string
  repo_path: string
  standards_note?: string
  standards_files?: string[]
  sources: ProjectStandardSource[]
  injected_block?: string
}

export type MemoryScope = 'global' | 'project' | 'task' | 'member'
export type MemoryKind = 'decision' | 'rule' | 'architecture' | 'fact' | 'summary'

export interface MemoryItem {
  id: string
  scope: MemoryScope
  kind: MemoryKind
  title: string
  content: string
  project_id?: string
  task_id?: string
  role?: string
  pinned?: boolean
  source_msg_id?: string
  created_at: string
  updated_at: string
}

export interface TaskAssignment {
  id: string
  task_id: string
  title: string
  scope?: string
  owner_run_id: string
  owner_label?: string
  status: 'claimed' | 'in_progress' | 'in_review' | 'done'
  worktree_path?: string
  branch?: string
  note?: string
  created_at: string
  updated_at: string
}

export interface InlineDiffComment {
  id: string
  path: string
  line: number
  snippet?: string
  comment: string
}

export type TaskStage = 'plan' | 'build' | 'review' | 'approval' | 'done'

export interface TaskGroup {
  id: string
  name: string
}

export interface Task {
  id: string
  group_id?: string
  pinned_at?: number
  project_id: string
  title: string
  mode: string
  work_mode?: string
  worktree_path?: string
  branch?: string
  prompt: string
  free_chat?: boolean
  lead_run_id?: string
  stage?: TaskStage
  auto_review_agent?: string
  reviewed_run_id?: string
  created_at: string
}

export type RunStatus =
  | 'starting'
  | 'running'
  | 'waiting_input'
  | 'done'
  | 'error'
  | 'stopped'

export interface Run {
  id: string
  task_id: string
  project_id: string
  agent: string
  role?: string
  role_desc?: string
  effort?: string
  model?: string
  magpie_model?: string
  perm_mode: string
  exec_mode?: 'structured' | 'pty' | string
  session_id?: string
  worktree_path: string
  branch: string
  status: RunStatus
  status_detail?: string
  started_at: string
  updated_at: string
}

export interface AgentPersona {
  id: string
  name: string
  short_label: string
  description: string
  default_agent: string
  default_stage: TaskStage
  prompt_prefix: string
}

export interface InboxItem {
  id: string
  kind: 'waiting_input' | 'approval' | 'handoff' | 'error'
  priority: number
  project_id: string
  project_name: string
  task_id: string
  task_title: string
  run_id?: string
  agent?: string
  role?: string
  title: string
  detail: string
  action_hint: string
  updated_at: string
}

export interface PromptEntry {
  text: string
  timestamp?: string
}

export interface RunTelemetry {
  agent?: string
  session_id?: string
  model?: string
  context_used?: number
  context_window?: number
  context_pct?: number
  cache_read?: number
  cache_hit_pct?: number
  turn_count?: number
  prompts?: PromptEntry[]
  ports?: number[]
}

export interface QuickNoteItem {
  id: string
  title: string
  content: string
  pinned?: boolean
  updated_at: number
}

export interface QuickNotesPayload {
  items: QuickNoteItem[]
  scratchpad: string
}

export interface OpenIDEInfo {
  supported: boolean
  installed: boolean
  installing: boolean
  install_stage?: string
  install_pct?: number
  running: boolean
  starting: boolean
  version?: string
  url?: string
  folder?: string
  ssh_forward_cmd?: string
  last_error?: string
}

export interface MCPServer {
  name: string
  transport: 'stdio' | 'http' | 'sse'
  command?: string
  args?: string[]
  url?: string
  enabled: boolean
  agents?: string[]
}

export interface SkillItem {
  name: string
  description: string
  source_path: string
  managed: boolean
  enabled: boolean
  synced_to: string[] | null
}

export interface ExtensionOverview {
  snapshot: { Skills: SkillItem[] | null; MCPServers: MCPServer[] | null }
}

export interface AgentInfo {
  path?: string
  custom_path?: string
  name: string
  label: string
  binary: string
  available: boolean
  supports_magpie?: boolean
  supports_structured?: boolean
}

export interface AgentQuota {
  agent: string
  state: 'ok' | 'low' | 'limited' | 'unknown' | string
  remaining_pct?: number
  used_pct?: number
  summary: string
  detail?: string
  reset_at?: string
  updated_at?: string
}

export interface StateSnapshot {
  task_groups?: TaskGroup[] | null
  projects: Project[]
  tasks: Task[]
  runs: Run[]
  agents: AgentInfo[]
  quotas?: AgentQuota[]
}

export interface TerminalSession {
  id: string
  context_id?: string
  title: string
  dir: string
  shell: string
  ssh_host?: string
  alive: boolean
  cols?: number
  rows?: number
  created_at: string
}

export interface SSHHostConfig {
  alias: string
  host_name?: string
  user?: string
  port?: string
  identity_file?: string
  proxy_jump?: string
}

export interface DaemonEvent {
  type: string
  run_id?: string
  msg?: string
  at: string
}

export interface PTYMessage {
  type: 'raw' | 'screen' | 'input' | 'paste' | 'resize' | 'scroll' | 'closed'
  data?: string
  cols?: number
  rows?: number
  delta?: number
}

// --- Structured Native Protocol Events (agy stream-json / codex app-server) ---

export type AgentEventType =
  | 'session_init'
  | 'user_message'
  | 'turn_start'
  | 'text_delta'
  | 'thinking_delta'
  | 'tool_use'
  | 'tool_output_delta'
  | 'tool_result'
  | 'question'
  | 'approval_request'
  | 'approval_resolved'
  | 'usage'
  | 'turn_complete'
  | 'status'
  | 'error'

export interface AgentUsage {
  input_tokens?: number
  output_tokens?: number
  cached_tokens?: number
  thinking_tokens?: number
  total_tokens?: number
  context_tokens?: number
  context_window?: number
}

export interface AgentProtoEvent {
  seq: number
  run_id: string
  turn_id?: string
  item_id?: string
  type: AgentEventType
  timestamp: string
  agent?: string
  external_session_id?: string
  model?: string
  text?: string
  images?: string[]
  tool_name?: string
  tool_summary?: string
  tool_input?: unknown
  tool_output?: string
  is_error?: boolean
  duration_ms?: number
  questions?: InputQuestion[]
  nonblocking?: boolean
  approval_id?: string
  approval_kind?: string
  approval_detail?: string
  approval_decision?: string
  status?: string
  usage?: AgentUsage
  error?: string
}

export interface InputQuestion {
  id: string
  header?: string
  question: string
  options?: { label: string; description?: string }[]
  isOther?: boolean
  isSecret?: boolean
}

export interface PendingApproval {
  questions?: InputQuestion[]
  nonblocking?: boolean
  id: string
  run_id: string
  turn_id?: string
  item_id?: string
  kind: string
  title: string
  detail?: string
  created_at: string
}

export interface RunEventsSnapshot {
  run: Run
  run_id: string
  active: boolean
  busy: boolean
  external_session?: string
  last_seq: number
  events: AgentProtoEvent[]
  pending_approvals: PendingApproval[]
  usage?: AgentUsage
}

// --- Filesystem & Git API Types (M2 Lightweight Editor) ---

export interface FilePreviewTarget {
  path: string
  rootDir?: string
  line?: number
  endLine?: number
  title?: string
  inlineContent?: string
}

export interface FSTreeEntry {
  name: string
  path: string
  is_dir: boolean
  size?: number
  has_children?: boolean
  children?: FSTreeEntry[]
}

export interface FSFileContent {
  path: string
  content: string
  language: string
  size: number
  binary?: boolean
  too_large?: boolean
}

export type FSPreview = FSFileContent | { entries: FSTreeEntry[] }

export interface FSSearchMatch {
  path: string
  line: number
  column: number
  preview: string
}

export interface GitFileStatus {
  path: string
  repo_rel_path?: string
  repo_file_path?: string
  index_status: string
  worktree_status: string
  staged: boolean
  unstaged: boolean
  untracked: boolean
  status_label: string // M | A | D | R | U
}

export interface GitSubRepoStatus {
  rel_path: string
  name: string
  branch: string
  ahead?: number
  behind?: number
  files: GitFileStatus[]
}

export interface GitRepoStatus {
  is_repo: boolean
  is_multi_repo?: boolean
  root: string
  branch: string
  ahead?: number
  behind?: number
  files: GitFileStatus[]
  repos?: GitSubRepoStatus[]
}

export interface GitFileDiffContent {
  path: string
  language: string
  original: string
  modified: string
  staged: boolean
}

export interface GitBranchInfo {
  name: string
  current: boolean
}

export interface WorkspaceContext {
  id: string // task:<id> | project:<id> | standalone
  kind: ContextKind
  title: string
  subtitle?: string
  rootDir: string
  branch?: string
  projectId?: string
  taskId?: string
}

// --- Task Group Chat Room, Intermediate Artifacts & User-Orchestrated Relay ---

export type RoomMessageKind = 'user' | 'agent' | 'system'
export type RoomVerdict = '' | 'pass' | 'bug'
export type RelayCondition = 'always' | 'on_bug' | 'on_pass'

export interface RoomToolStep {
  name: string
  summary?: string
  output?: string
  is_error?: boolean
  duration_ms?: number
}

export interface RoomMessage {
  work_task_id?: string
  questions?: InputQuestion[]
  reply_to?: string
  id: string
  task_id: string
  round: number
  kind: RoomMessageKind
  sender_run_id?: string
  sender_agent?: string
  sender_role?: string
  sender_label: string
  targets?: string[]
  target_run_ids?: string[]
  discussion_round?: number
  content: string
  images?: string[]
  thinking?: string
  tools?: RoomToolStep[]
  duration_ms?: number
  summary?: string
  verdict?: RoomVerdict
  artifacts?: string[]
  relayed_by_rule?: string
  created_at: string
}

export interface RelayRule {
  id: string
  from_role: string
  condition: RelayCondition
  to_role: string
  prompt?: string
}

export interface TaskRelayConfig {
  enabled: boolean
  paused: boolean
  round: number
  max_rounds: number
  acceptance: 'none' | 'pending' | 'accepted'
  rules: RelayRule[]
  updated_at?: string
}

export interface TaskArtifactInfo {
  name: string
  size: number
  round?: number
  is_image?: boolean
  modified_at: string
}

export interface RoomQueueItem {
  run_id: string
  message_id: string
  held: boolean
  deferred?: boolean
  content?: string
  images?: string[]
}

export interface RoomDiscussion {
  message_id: string
  round: number
  max_rounds?: number
  answered: number
  total: number
}

export interface TaskRoomPayload {
  default_run_ids?: string[]
  queue?: RoomQueueItem[]
  discussion?: RoomDiscussion | null
  task: Task
  relay: TaskRelayConfig
  messages: RoomMessage[]
  artifacts: TaskArtifactInfo[]
  artifacts_dir: string
  runs: Run[]
}

export interface TranscriptToolCall {
  name: string
  summary?: string
  output?: string
}

export interface TranscriptChatMessage {
  id: string
  role: 'user' | 'assistant'
  text: string
  thinking?: string
  tools?: TranscriptToolCall[]
  images?: string[]
  model?: string
  timestamp?: string
}

export interface RunConversationOverview {
  run: Run
  label: string
  model?: string
  session_id?: string
  total_count: number
  messages: TranscriptChatMessage[]
  available: boolean
  updated_at?: string
}

export interface TaskOverviewPayload {
  task: Task
  relay: TaskRelayConfig
  messages: RoomMessage[]
  artifacts: TaskArtifactInfo[]
  artifacts_dir: string
  conversations: RunConversationOverview[]
}

export interface UsageBreakdown {
  total_tokens: number
  input_tokens: number
  cached_tokens: number
  output_tokens: number
  turns: number
}

export interface DailyUsageBucket {
  date: string
  date_label: string
  weekday: string
  is_today: boolean
  total_tokens: number
  input_tokens: number
  cached_tokens: number
  output_tokens: number
  turns: number
  by_agent: Record<string, UsageBreakdown>
}

export interface AgentUsageSummary {
  agent: string
  total_tokens: number
  input_tokens: number
  cached_tokens: number
  output_tokens: number
  turns: number
  share_pct: number
  cache_hit_pct: number
}

export interface TopSessionUsage {
  id: string
  task_id?: string
  project_id?: string
  title: string
  project_name: string
  agent: string
  total_tokens: number
  cached_tokens: number
  turns: number
  last_active_at: string
}

export interface UsageTrendReport {
  days: number
  generated_at: string
  total_tokens: number
  input_tokens: number
  cached_tokens: number
  output_tokens: number
  total_turns: number
  active_days: number
  avg_daily_tokens: number
  avg_daily_turns: number
  cache_hit_pct: number
  top_agent: string
  prev_period_total: number
  delta_pct?: number
  daily: DailyUsageBucket[]
  by_agent: AgentUsageSummary[]
  top_sessions: TopSessionUsage[]
}

export interface RunningService {
  pid: number
  port: number
  address: string
  url: string
  name: string
  process_name: string
  command: string
  work_dir?: string
  project_name?: string
  in_project: boolean
}

export interface GatewayHostConnection {
  id: string
  kind: 'local' | 'ssh' | 'wsl'
  label: string
  url: string
  token: string
}

declare global {
  interface Window {
    aioDesktop?: {
      isElectron: boolean
      platform: string
      getEndpoint: () => Promise<EndpointConfig>
      openExternal: (url: string) => Promise<void>
      onShortcut: (cb: (action: string) => void) => () => void
      gatewayDiscover?: () => Promise<{
        wslDistros: string[]
        sshHosts: SSHHostConfig[]
        active: GatewayHostConnection[]
      }>
      gatewayConnectSSH?: (hostAlias: string) => Promise<GatewayHostConnection>
      gatewayConnectWSL?: (distro: string) => Promise<GatewayHostConnection>
      gatewayDisconnect?: (id: string) => Promise<{ ok: boolean }>
    }
  }
}
