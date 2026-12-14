import { createStore } from 'zustand'
import type { InlineDiffComment } from '../../types'

interface EditorState {
  tab: 'diff' | 'files'
  railWidth: number
  railCollapsed: boolean
  fileQuery: string
  selectedFilePath: string | null
  mdPreview: boolean
  selectedDiffPath: string | null
  diffViewMode: 'diff' | 'source' | 'preview'
  showNoiseFiles: boolean
  onlyChangedHunks: boolean
  comments: InlineDiffComment[]
  draftLine: { path: string; line: number; snippet: string } | null
  draftComment: string
  reviewRunId: string
  submittingReview: boolean
  reviewNotice: string
}

function initialRailWidth() {
  try {
    const saved = Number(localStorage.getItem('aio_code_rail_width_v1'))
    if (saved >= 160 && saved <= 420) return saved
  } catch { /* Use the default width. */ }
  return 240
}

// Keep user choices and pending reviews, never the file contents or polling timers.
export function createEditorView(rootDir: string) {
  return {
    rootDir,
    expandedPaths: new Set<string>(),
    scrollTop: 0,
    railTop: 0,
    store: createStore<EditorState>(() => ({
      tab: 'diff',
      railWidth: initialRailWidth(),
      railCollapsed: false,
      fileQuery: '',
      selectedFilePath: null,
      mdPreview: true,
      selectedDiffPath: null,
      diffViewMode: 'diff',
      showNoiseFiles: false,
      onlyChangedHunks: true,
      comments: [],
      draftLine: null,
      draftComment: '',
      reviewRunId: '',
      submittingReview: false,
      reviewNotice: '',
    })),
  }
}

export type EditorView = ReturnType<typeof createEditorView>
