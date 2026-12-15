import assert from 'node:assert/strict'
import { fileURLToPath } from 'node:url'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { createServer } from 'vite'

const server = await createServer({
  root: fileURLToPath(new URL('..', import.meta.url)),
  configFile: false,
  esbuild: { jsx: 'automatic' },
  server: { middlewareMode: true, hmr: false },
  optimizeDeps: { noDiscovery: true },
})
try {
  const { projectLiveRunState } = await server.ssrLoadModule('/src/modes/agent/LiveActivityTrace.tsx')
  const { RoomMessageRow } = await server.ssrLoadModule('/src/modes/agent/RoomMessageRow.tsx')
  const { DaemonClient } = await server.ssrLoadModule('/src/services/daemon.ts')
  const reason = '未收到构建结果'
  const events = [
    { seq: 1, type: 'turn_start' },
    { seq: 2, type: 'text_delta', text: '检查构建' },
    { seq: 3, type: 'tool_use', tool_name: 'run_command', item_id: 'tool-1' },
    { seq: 4, type: 'turn_complete', status: 'incomplete', error: reason },
  ]
  const state = projectLiveRunState(events)
  assert.equal(state.busy, false)
  assert.equal(state.lastCompleted.incompleteReason, reason)
  assert.equal(state.lastCompleted.tools.length, 1)
  assert.deepEqual(state.errors, [])
  assert.equal(projectLiveRunState([...events, { seq: 5, type: 'turn_start' }]).lastCompleted, undefined)

  const message = {
    id: 'm', kind: 'agent', task_id: 't', sender_run_id: 'r', sender_agent: 'agy', sender_label: 'agy',
    content: '检查构建', tools: [{ name: 'run_command', is_error: true }],
    incomplete_reason: reason, can_resume: true,
  }
  const row = (m, onResume) => renderToStaticMarkup(createElement(RoomMessageRow, { message: m, runs: [], onResume }))
  const partial = row(message, async () => {})
  assert.match(partial, /未完成/)
  assert.match(partial, /继续执行/)
  assert.ok(partial.includes(reason))
  assert.doesNotMatch(partial, /已执行|animate-spin|circle-check/)
  assert.doesNotMatch(row(message), /继续执行/)
  const empty = row({ ...message, content: '', tools: [] }, async () => {})
  assert.ok(empty.includes(reason) && empty.includes('继续执行'))
  assert.doesNotMatch(empty, /animate-spin|circle-check/)
  assert.doesNotMatch(row({ ...message, incomplete_reason: undefined }), /未完成|继续执行/)

  const client = new DaemonClient({ url: 'http://127.0.0.1', token: '' })
  let request
  client.postRoomMessage = async (task, body) => { request = { task, body } }
  await client.resumeIncompleteTurn(message)
  assert.equal(request.task, 't')
  assert.deepEqual(request.body.target_run_ids, ['r'])
  assert.equal(request.body.resume_message_id, 'm')
  await assert.rejects(client.resumeIncompleteTurn({ ...message, sender_run_id: undefined }))
  console.log('Incomplete progress, room history and single-member resume checks passed.')
} finally {
  await server.close()
}
