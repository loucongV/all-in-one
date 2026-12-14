import { useLayoutEffect, useMemo } from 'react'
import { createStore, useStore } from 'zustand'
import { policies } from '../../workboard/model'

export const workflowOptions = [
  { value: '', label: '自动', title: '直接协作执行，严格遵循成员自身权限' },
  { value: 'readonly', label: '只读', title: '仅讨论、分析或评审，不修改文件或提交' },
]
export const policyOptions = [
  { value: '', label: '按指令交付' },
  ...Object.entries(policies).map(([value, label]) => ({ value, label })),
]

interface RoomDraft {
  text: string
  images: string[]
  workflow: string
  policy: string
  sending: boolean
  uploading: number
}

function restoreDraft(key: string): RoomDraft {
  const draft: RoomDraft = { text: '', images: [], workflow: '', policy: '', sending: false, uploading: 0 }
  try {
    const saved = JSON.parse(sessionStorage.getItem(key) ?? 'null')
    if (typeof saved?.text === 'string') draft.text = saved.text
    if (Array.isArray(saved?.images) && saved.images.every((p: unknown) => typeof p === 'string')) {
      draft.images = saved.images
    }
    if (workflowOptions.some((o) => o.value === saved?.workflow)) draft.workflow = saved.workflow
    if (policyOptions.some((o) => o.value === saved?.policy)) draft.policy = saved.policy
  } catch { /* Storage may be disabled or contain an outdated draft. */ }
  return draft
}

// Keep the live store across remounts only while an async operation can still
// update the draft, or if the browser cannot save it.
const pendingDrafts = new Map<string, ReturnType<typeof createDraft>>()

function createDraft(key: string) {
  const store = createStore<RoomDraft>(() => restoreDraft(key))
  const flush = () => {
    const { text, images, workflow, policy, sending, uploading } = store.getState()
    let retain = sending || uploading > 0
    try {
      if (!text && !images.length) sessionStorage.removeItem(key)
      else sessionStorage.setItem(key, JSON.stringify({ text, images, workflow, policy }))
    } catch {
      retain = true
    }
    if (retain) pendingDrafts.set(key, entry)
    else pendingDrafts.delete(key)
  }
  const entry = { store, flush }
  // Avoid synchronous storage writes on every keystroke. Uploads and sends
  // can settle after unmount, so persist those changes on completion as well.
  store.subscribe((next, prev) => {
    if (next.images !== prev.images || next.sending !== prev.sending || next.uploading !== prev.uploading) flush()
  })
  return entry
}

export function useRoomDraft(endpoint: string, task: string) {
  const key = 'aio_room_draft:' + JSON.stringify([endpoint, task])
  const { store, flush } = useMemo(() => pendingDrafts.get(key) ?? createDraft(key), [key])
  useLayoutEffect(() => {
    window.addEventListener('pagehide', flush)
    return () => {
      window.removeEventListener('pagehide', flush)
      flush()
    }
  }, [flush])
  return [useStore(store), store.setState] as const
}
