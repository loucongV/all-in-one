import { useCallback, useEffect, useRef, useState } from 'react'
import { Dialog, DialogPanel, DialogTitle } from '@headlessui/react'
import {
  BookOpen, ClipboardList, Inbox, MessagesSquare, PanelsTopLeft, Plus, RefreshCw, Settings2, X,
} from 'lucide-react'
import { SelectField } from '../components/SelectField'
import type { DaemonClient } from '../services/daemon'
import { useAppStore } from '../stores/appStore'
import {
  blank, kinds, modes, policies, progress, selectOptions, states, workflows,
  type Board, type Entry, type Mutate,
} from './model'
import { EntryEditor, History, Projects, Settings, State } from './Controls'
import { WorkItemCard } from './WorkItemCard'
import './workboard.css'

const tabs = {
  entries: { title: '需求池', icon: Inbox },
  items: { title: '工作项', icon: ClipboardList },
  inquiries: { title: '跨项目协作', icon: MessagesSquare },
  decisions: { title: '知识与决策', icon: BookOpen },
  settings: { title: '设置', icon: Settings2 },
}
const path = '/api/workboard'
const message = (err: unknown) => (err instanceof Error ? err.message : String(err))

export default function Workboard({ client, tab }: { client: DaemonClient; tab: string }) {
  const projects = useAppStore((s) => s.projects)
  const tasks = useAppStore((s) => s.tasks)
  const context = useAppStore((s) => s.activeContextId)
  const current = tasks.find((t) => 'task:' + t.id === context)
  const openBoard = useAppStore((s) => s.openBoard)
  const [data, set] = useState<Board>()
  const [err, report] = useState('')
  const [busy, setBusy] = useState(false)
  const [refreshing, setRefreshing] = useState(false)
  const [project, filter] = useState('')
  const [search, find] = useState('')
  const [status, stage] = useState('')
  const [draft, edit] = useState<Entry>()
  const [topic, setTopic] = useState('')
  const [targets, choose] = useState<string[]>(current?.project_id ? [current.project_id] : [])
  const [mode, setMode] = useState('consult')
  const [scope, configure] = useState(current?.project_id ? 'project/' + current.project_id : 'global')
  const view = (id: string, kind: string, show: (text: string) => void) =>
    act(async () => {
      const res = await client.request<{ text: string }>(
        'GET',
        path + '/items/' + encodeURIComponent(id) + '?view=' + kind,
      )
      show(res.text || '暂无内容')
    })
  const [selected, setSelected] = useState('')
  const [destination, target] = useState('')
  const [policy, deliver] = useState('')
  const [flow, workflow] = useState('develop')
  const pending = useRef(false)
  const projectName = (id: string) => projects.find((p) => p.id === id)?.name ?? id
  const close = () => openBoard('')
  const open = (id: string) => {
    const app = useAppStore.getState()
    app.setTaskViewMode(id, 'room')
    app.selectContext('task:' + id, 'agent')
    close()
  }
  const apply = (next: Board) => set((old) => (old && old.revision > next.revision ? old : next))
  const load = useCallback(async (manual = false) => {
    if (manual) setRefreshing(true)
    try {
      const next = await client.request<Board>('GET', path)
      apply(next)
    } catch (error) {
      report(message(error))
    } finally {
      if (manual) setRefreshing(false)
    }
  }, [client])
  useEffect(() => {
    void load()
  }, [load])
  const running =
    data?.items.some((i) => ['checking', 'building', 'delivering'].includes(i.status)) ||
    data?.inquiries.some((i) => ['queued', 'running'].includes(i.status)) ||
    !!Object.keys(data?.services ?? {}).length
  useEffect(() => {
    if (!running || draft) return
    const timer = setInterval(() => {
      if (!pending.current) void load()
    }, 2200)
    return () => clearInterval(timer)
  }, [load, running, draft])
  const act = async (fn: () => Promise<void>) => {
    if (pending.current) return
    pending.current = true
    setBusy(true)
    report('')
    try {
      await fn()
    } catch (error) {
      report(message(error))
    } finally {
      pending.current = false
      setBusy(false)
    }
  }
  const save: Mutate = (params, done) =>
    act(async () => {
      const next = await client.request<Board>('POST', path, {
        ...params,
        revision: data?.revision,
        task: current?.id,
      })
      apply(next)
      done?.()
    })
  const dispatch = (entry: Entry) =>
    act(async () => {
      let task = destination
      if (task.startsWith('new/')) {
        const id = task.slice(4)
        const result = await client.createTask({
          project_id: id,
          title: entry.title,
          agents: [data?.profiles['project/' + id]?.agent || 'codex'],
          work_mode: 'shared',
        })
        task = result.task.id
        target(task)
        await useAppStore.getState().refreshAll()
      }
      const result = await client.postRoomMessage(task, {
        content: '请实施已选需求，核对现有代码、范围与验收条件。' + entry.title,
        entry_id: entry.id,
        workflow: flow,
        policy,
      })
      if (result.warnings?.length) throw new Error(result.warnings.join(' · '))
      open(task)
    })
  const changeTab = (id: string) => {
    openBoard(id)
    edit(undefined)
    report('')
    find('')
    stage('')
    if (project === '-') filter('')
    setSelected('')
  }
  const matched = (ids: string[] | null) =>
    !project || (project === '-' ? !ids?.length : ids?.includes(project))
  const recordView = tab === 'entries' || tab === 'decisions'
  const results = data?.entries.filter(
    (e) =>
      ['decision', 'knowledge'].includes(e.kind) === (tab === 'decisions') &&
      matched(e.projects) &&
      (!status || status === e.status) &&
      [e.id, e.title, e.version, e.detail, e.priority, kinds[e.kind]]
        .join(' ')
        .toLowerCase()
        .includes(search.trim().toLowerCase()),
  )
  const items = data?.items.filter((i) => matched([i.project]) && (!status || i.status === status))
  const itemStates = [...new Set(data?.items.map((i) => i.status))]
  if (status && !itemStates.includes(status)) itemStates.push(status)
  const inquiries = data?.inquiries.filter((i) => matched(i.projects))
  const add = () =>
    edit({
      ...blank,
      kind: tab === 'decisions' ? 'decision' : 'feature',
      status: tab === 'decisions' ? 'confirmed' : 'backlog',
      projects: project === '-' ? [] : project ? [project] : current?.project_id ? [current.project_id] : [],
    })
  const consult = (text: string, ids: string[], method: string) => {
    changeTab('inquiries')
    choose(ids)
    setTopic(text)
    setMode(method)
    filter('')
  }
  return (
    <Dialog open onClose={close} className="relative z-[90]">
      <div className="fixed inset-0 bg-black/30 backdrop-blur-[3px]" aria-hidden />
      <div className="wb-shell fixed inset-0 flex items-start justify-center p-3">
        <DialogPanel className="wb">
          <header>
            <span className="wb-brand"><PanelsTopLeft size={17} /></span>
            <DialogTitle>工作台</DialogTitle>
            <button
              className="wb-icon ml-auto"
              aria-label="刷新工作台"
              title="刷新"
              disabled={busy || refreshing}
              onClick={() => {
                report('')
                void load(true)
              }}
            >
              <RefreshCw size={15} className={refreshing ? 'animate-spin' : ''} />
            </button>
            <button className="wb-icon" aria-label="关闭工作台" title="关闭" onClick={close}>
              <X size={17} />
            </button>
          </header>
          <nav aria-label="工作台导航">
            {Object.entries(tabs).map(([key, { title, icon: Icon }]) => (
              <button key={key} aria-pressed={tab === key} onClick={() => changeTab(key)}>
                <Icon size={15} />{title}
                {key === 'items' && data?.items.some((i) => i.status === 'acceptance') && (
                  <span className="wb-pending" title="有待验收的工作项" />
                )}
              </button>
            ))}
          </nav>
          {err && <div role="alert">{err}</div>}
          {!data ? (
            <p className="wb-empty">{err ? '请检查 daemon 版本或连接后刷新' : '正在加载…'}</p>
          ) : (
            <fieldset key={tab} disabled={busy}>
              {!draft && tab !== 'settings' && (
                <div className="wb-row wb-filters">
                  <SelectField
                    label="筛选项目"
                    value={project}
                    onChange={filter}
                    options={[
                      { value: '', label: '全部项目' },
                      ...(recordView ? [{ value: '-', label: '未归属' }] : []),
                      ...projects.map((p) => ({ value: p.id, label: p.name })),
                    ]}
                  />
                  {tab === 'items' && (
                    <>
                      <SelectField
                        label="筛选工作项状态"
                        value={status}
                        onChange={stage}
                        options={[
                          { value: '', label: '全部状态' },
                          ...itemStates.map((value) => ({ value, label: progress[value] ?? value })),
                        ]}
                      />
                      <small className="ml-auto" role="status">共 {items?.length} 项</small>
                    </>
                  )}
                  {recordView && (
                    <>
                      <SelectField
                        label="筛选状态"
                        value={status}
                        onChange={stage}
                        options={selectOptions({ '': '全部状态', ...states })}
                      />
                      <input
                        className="wb-grow"
                        aria-label="搜索记录"
                        placeholder="搜索标题、内容、版本…"
                        value={search}
                        onChange={(e) => find(e.target.value)}
                      />
                      <button className="wb-main" onClick={add}>
                        <Plus size={14} /> 新增{tab === 'entries' ? '需求' : '记录'}
                      </button>
                    </>
                  )}
                </div>
              )}
              {recordView &&
                (draft ? (
                  <EntryEditor
                    initial={draft}
                    entries={data.entries}
                    save={save}
                    cancel={() => edit(undefined)}
                    open={open}
                  />
                ) : (
                  <>
                    {!results?.length && (
                      <div className="wb-empty">
                        {search || status || project
                          ? '没有符合条件的记录'
                          : tab === 'entries'
                            ? '在会话中说「这个版本先不做」，或手动添加需求。'
                            : '在这里保留业务知识、接口契约与决策依据。'}
                      </div>
                    )}
                    {results?.map((e) => (
                      <article key={e.id} className="wb-card">
                        <div className="wb-row">
                          <State value={e.status} />
                          <strong className="wb-grow">{e.title}</strong>
                          <button onClick={() => edit(e)}>编辑</button>
                        </div>
                        <small>
                          {[
                            kinds[e.kind],
                            e.projects?.map(projectName).join(' / ') || '未归属',
                            e.priority,
                            e.version || '未排期',
                            e.id,
                          ]
                            .filter(Boolean)
                            .join('  ·  ')}
                        </small>
                        {e.detail !== e.title && <p>{e.detail}</p>}
                        {data.items.some((i) => i.entry === e.id) && (
                          <div className="wb-row">
                            {e.projects.map((id) => {
                              const last = data.items.find((i) => i.entry === e.id && i.project === id)
                              return (
                                <span key={id}>
                                  {projectName(id)} {last ? <State value={last.status} /> : '· 未开始'}
                                </span>
                              )
                            })}
                          </div>
                        )}
                        {e.links?.map((id) => (
                          <small key={id}>关联 · {data.entries.find((r) => r.id === id)?.title}</small>
                        ))}
                        <History history={e.history} open={open} />
                        {!!e.projects?.length && (
                          <div className="wb-row">
                            <button onClick={() => consult(e.title + '\n' + e.detail, e.projects, 'discuss')}>
                              发起讨论
                            </button>
                            {tab === 'entries' && (
                              <>
                                <button
                                  onClick={() =>
                                    consult('请评估版本安排与依赖。' + e.title, e.projects, 'plan')
                                  }
                                >
                                  规划版本
                                </button>
                                <button
                                  onClick={() => {
                                    setSelected(selected === e.id ? '' : e.id)
                                    target('')
                                    deliver('')
                                    workflow(e.kind === 'bug' ? 'bugfix' : 'develop')
                                  }}
                                >
                                  转为工作项
                                </button>
                              </>
                            )}
                          </div>
                        )}
                        {selected === e.id && (
                          <div className="wb-row wb-dispatch">
                            <SelectField
                              label="开发会话"
                              value={destination}
                              onChange={target}
                              options={[
                                { value: '', label: '选择开发会话' },
                                ...e.projects.map((id) => ({ value: 'new/' + id, label: '新建独立分支 · ' + projectName(id) })),
                                ...tasks.filter((t) => e.projects.includes(t.project_id)).map((t) => ({
                                  value: t.id, label: projectName(t.project_id) + ' · ' + t.title,
                                })),
                              ]}
                            />
                            <SelectField label="工作流" value={flow} onChange={workflow} options={selectOptions(workflows)} />
                            <SelectField
                              label="交付方式"
                              value={policy}
                              onChange={deliver}
                              options={selectOptions({ '': '按默认策略', ...policies })}
                            />
                            <button
                              className="wb-main"
                              disabled={!destination}
                              onClick={() => void dispatch(e)}
                            >
                              开始开发
                            </button>
                          </div>
                        )}
                      </article>
                    ))}
                  </>
                ))}
              {tab === 'items' && (
                <div className="wb-items">
                  {!items?.length && (
                    <div className="wb-empty">
                      <ClipboardList size={24} />
                      {project || status ? (
                        <>
                          没有符合条件的工作项
                          <button type="button" onClick={() => { filter(''); stage('') }}>清除筛选</button>
                        </>
                      ) : '在项目会话中下发开发指令，或从需求池创建工作项。'}
                    </div>
                  )}
                  {items?.map((item) => (
                    <WorkItemCard
                      key={item.id}
                      item={item}
                      project={projectName(item.project)}
                      hasTask={tasks.some((t) => t.id === item.task)}
                      service={data.services[item.id]}
                      open={open}
                      save={save}
                      view={view}
                    />
                  ))}
                </div>
              )}
              {tab === 'inquiries' && (
                <>
                  <form
                    className="wb-card wb-form"
                    onSubmit={(ev) => {
                      ev.preventDefault()
                      void save({ action: 'ask', text: topic, projects: targets, mode }, () => {
                        setTopic('')
                        filter('')
                      })
                    }}
                  >
                    <Projects value={targets} change={choose} />
                    <textarea
                      aria-label="咨询内容"
                      rows={3}
                      value={topic}
                      onChange={(e) => setTopic(e.target.value)}
                      placeholder="各项目助手只读分析。请写明需要确认的问题与约束。"
                    />
                    <div className="wb-row">
                      <SelectField label="协作方式" value={mode} onChange={setMode} options={selectOptions(modes)} />
                      <small className="wb-grow">
                        {mode === 'discuss' ? '第二轮将互相分享首轮摘要。' : ''}
                        {current ? '答复回到「' + current.title + '」' : '答复保留在工作台'}
                      </small>
                      <button className="wb-main" disabled={!targets.length || !topic.trim()}>
                        发起咨询
                      </button>
                    </div>
                  </form>
                  {inquiries?.map((q) => (
                    <article className="wb-card" key={q.id}>
                      <div className="wb-row">
                        <State value={q.status} />
                        <strong className="wb-grow">{q.topic}</strong>
                        {['incomplete', 'interrupted'].includes(q.status) && (
                          <button onClick={() => void save({ action: 'retry', id: q.id })}>重试</button>
                        )}
                      </div>
                      <small>
                        {modes[q.mode]} · {q.projects.map(projectName).join(' / ')} ·{' '}
                        {new Date(q.updated).toLocaleString()}
                      </small>
                      {q.replies.map((r, index) => (
                        <section key={index}>
                          <b>
                            {projectName(r.project)} · {r.agent} · 第 {r.round} 轮
                          </b>
                          <p>{r.text}</p>
                        </section>
                      ))}
                      {!!q.replies.length && (
                        <div className="wb-row">
                          <button
                            onClick={() => {
                              changeTab('decisions')
                              edit({
                                ...blank,
                                title: q.topic.slice(0, 100),
                                projects: q.projects,
                                kind: 'decision',
                                status: 'candidate',
                                detail: q.replies
                                  .filter((r) => !r.error)
                                  .map((r) => projectName(r.project) + ' · ' + r.text)
                                  .join('\n\n'),
                              })
                            }}
                          >
                            整理为决策
                          </button>
                          <button onClick={() => consult(q.topic + '\n补充问题：', q.projects, q.mode)}>
                            继续咨询
                          </button>
                        </div>
                      )}
                    </article>
                  ))}
                </>
              )}
              {tab === 'settings' && (
                <>
                  <SelectField
                    label="设置范围"
                    value={scope}
                    onChange={configure}
                    options={[
                      { value: 'global', label: '全局默认' },
                      ...(current ? [{ value: 'task/' + current.id, label: '当前会话 · ' + current.title }] : []),
                      ...projects.map((p) => ({ value: 'project/' + p.id, label: '项目 · ' + p.name })),
                    ]}
                  />
                  <Settings key={scope} scope={scope} board={data} save={save} />
                </>
              )}
            </fieldset>
          )}
        </DialogPanel>
      </div>
    </Dialog>
  )
}
