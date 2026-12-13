import { ref, watch } from 'vue'
import { sampleFor, defaultModeFor } from './languages.js'
import { depthOf, depthLabel } from './catalog.js'

export const MAX_RENDERED_TOKENS = 4000

export function tokenPreview(tokens, page = 0) {
  const start = page * MAX_RENDERED_TOKENS
  return tokens.slice(start, start + MAX_RENDERED_TOKENS)
}

export function useMatrix({ view, layer, preset, engines }, runTokenizer) {
  const batchRows = ref([])
  const batchProgress = ref({ done: 0, total: 0 })
  const batchRunning = ref(false)

  function presetIds(presetId) {
    if (!presetId) return Object.keys(engines.value)
    return Object.keys(engines.value).filter((id) => engines.value[id].presets.includes(presetId))
  }

  watch([view, preset, layer, engines], async ([activeView, selectedPreset, selectedLayer, catalog], _, onCleanup) => {
    if (activeView !== 'matrix') return
    // A late tokenizer response must neither publish a stale row nor start the next request.
    let cancelled = false
    onCleanup(() => {
      cancelled = true
      batchRunning.value = false
    })
    const ids = presetIds(selectedPreset)
    batchRunning.value = true
    batchRows.value = []
    batchProgress.value = { done: 0, total: ids.length }
    for (const id of ids.sort((a, b) => a.localeCompare(b))) {
      const started = performance.now()
      let row
      try {
        const payload = await runTokenizer({
          source: sampleFor(id),
          language: id,
          mode: defaultModeFor(id),
          layer: selectedLayer,
        })
        const depth = depthOf(payload.tokens)
        row = {
          id,
          family: catalog[id]?.family ?? '?',
          depth: depthLabel(catalog[id]),
          presets: catalog[id]?.presets ?? [],
          tokens: payload.tokens.length,
          kinds: depth.kinds,
          specific: depth.specific,
          diagnostics: payload.diagnostics.length,
          valid: payload.valid,
          ms: Math.round(performance.now() - started),
          note: '',
        }
      } catch (cause) {
        row = { id, family: '?', depth: '?', presets: [], tokens: 0, kinds: 0, specific: 0, diagnostics: 0, valid: false, ms: 0, note: cause.message }
      }
      if (cancelled) return
      batchRows.value.push(row)
      batchProgress.value = { done: batchRows.value.length, total: ids.length }
    }
    batchRunning.value = false
  }, { immediate: true })

  return { batchRows, batchProgress, batchRunning, presetIds }
}
