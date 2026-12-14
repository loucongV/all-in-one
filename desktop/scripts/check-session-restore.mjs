import assert from 'node:assert/strict'
import { fileURLToPath } from 'node:url'
import { createServer } from 'vite'

// Run the real store without starting a browser, opening a port or contacting a daemon.
const server = await createServer({
  root: fileURLToPath(new URL('..', import.meta.url)),
  configFile: false,
  server: { middlewareMode: true, hmr: false },
  optimizeDeps: { noDiscovery: true },
})
try {
  const { useAppStore } = await server.ssrLoadModule('/src/stores/appStore.ts')
  const { createEditorView } = await server.ssrLoadModule('/src/modes/editor/editorView.ts')
  const a = 'task:first'
  const b = 'task:second'
  const { getState, setState } = useAppStore
  const app = getState()
  const layout = () => getState().getContextLayout(getState().activeContextId)

  let calls = 0
  let finish
  const client = {
    createTerminal: ({ context_id }) => {
      calls++
      return new Promise((resolve) => {
        finish = () => resolve({ id: 'shell-' + calls, context_id, title: 'test', alive: true })
      })
    },
  }
  setState({ client })
  app.selectContext(a)
  app.openFilePreview({ path: 'notes.md' })
  app.setLayoutRatios({ docRatio: 0.38, topBottomRatio: 0.7 })
  const opening = app.togglePanel('terminal')
  await app.togglePanel('terminal')
  const reopening = app.togglePanel('terminal')
  assert.equal(calls, 1)
  app.selectContext(b)
  finish()
  await Promise.all([opening, reopening])
  assert.equal(getState().activeContextId, b)
  assert.equal(layout().showTerminal, false)
  assert.equal(layout().filePreview, null)
  assert.equal(getState().contextTerminals[a].tabs.length, 1)

  app.toggleTerminalPosition()
  app.setTerminalRightRatio(0.35)
  app.setLayoutRatios({ docRatio: 0.6 })
  await app.togglePanel('editor')
  const editor = createEditorView('/shared')
  editor.store.setState({ tab: 'files', selectedFilePath: 'src/main.ts' })
  app.rememberEditor(b, editor)
  app.openFilePreview({ path: 'late.md' }, a)
  assert.equal(layout().filePreview, null)

  app.selectContext(a)
  assert.equal(layout().filePreview.path, 'late.md')
  assert.equal(layout().docRatio, 0.38)
  assert.equal(layout().showTerminal, true)
  assert.equal(layout().topBottomRatio, 0.7)
  assert.equal(layout().terminalPosition, 'bottom')
  assert.equal(layout().editorView, undefined)
  const split = app.splitActivePane('horizontal')
  finish()
  await split
  const pane = getState().contextTerminals[a].tabs[0].activePaneId
  app.toggleZoomPane(pane)
  app.setSearchPane(pane)
  await app.focusSoloPanel('terminal')
  app.closeFilePreview()

  app.selectContext(b)
  assert.equal(layout().soloPanel, 'editor')
  assert.equal(layout().terminalPosition, 'right')
  assert.equal(layout().terminalRightRatio, 0.35)
  assert.equal(layout().editorView.store.getState().selectedFilePath, 'src/main.ts')
  app.selectContext(a)
  assert.equal(layout().soloPanel, 'terminal')
  assert.equal(layout().filePreview, null)
  assert.equal(getState().contextTerminals[a].zoomedPaneId, pane)
  assert.equal(getState().contextTerminals[a].searchPaneId, pane)
  assert.equal(calls, 2)

  app.selectContext('task:third')
  const slow = app.togglePanel('terminal')
  await app.togglePanel('terminal')
  finish()
  await slow
  assert.equal(layout().showTerminal, false)
  await app.togglePanel('terminal')
  assert.equal(calls, 3)
  console.log('Session layout, preview, editor, terminal and delayed creation checks passed.')
} finally {
  await server.close()
}
