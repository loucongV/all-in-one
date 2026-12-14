import hljs from 'highlight.js/lib/common'
import dockerfile from 'highlight.js/lib/languages/dockerfile'

// Register a few popular infra grammars beyond highlight.js/lib/common's 37 languages
// while keeping the bundle ~1 MB smaller than the full 190-language highlight.js import.
hljs.registerLanguage('dockerfile', dockerfile)

export default hljs
