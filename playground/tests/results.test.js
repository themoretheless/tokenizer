import assert from 'node:assert/strict'
import test from 'node:test'
import { effectScope, nextTick, ref } from 'vue'
import { useMatrix, tokenPreview } from '../src/results.js'

test('matrix isolates each layer, restarts once per preset and stops on exit', async (t) => {
  const scope = effectScope()
  t.after(() => scope.stop())
  const view = ref('matrix')
  const layer = ref('semantic')
  const preset = ref('')
  const engines = ref({})
  const calls = []
  const resolve = []
  const tokenize = ({ language, layer }) => new Promise((done) => {
    calls.push([language, layer])
    resolve.push((count) => done({ tokens: Array(count).fill({ kind: 'number' }), diagnostics: [], valid: true }))
  })
  const { batchRows, batchProgress, batchRunning } = scope.run(() =>
    useMatrix({ view, layer, preset, engines }, tokenize))
  engines.value = { yaml: { presets: [] }, json: { presets: ['formats'] } }
  await nextTick()
  assert.deepEqual(calls, [['json', 'semantic']])
  layer.value = 'syntax'
  await nextTick()
  assert.deepEqual(calls[1], ['json', 'syntax'])
  resolve[0](10)
  resolve[1](1)
  await nextTick()
  assert.deepEqual(calls.slice(2), [['yaml', 'syntax']])
  resolve[2](2)
  await nextTick()
  assert.deepEqual(batchRows.value.map(row => row.tokens), [1, 2])
  assert.equal(batchRunning.value, false)

  layer.value = 'semantic'
  await nextTick()
  assert.deepEqual(batchProgress.value, { done: 0, total: 2 })
  preset.value = 'formats'
  await nextTick()
  assert.deepEqual(calls.slice(3), [['json', 'semantic'], ['json', 'semantic']])
  resolve[3](3)
  resolve[4](4)
  await nextTick()
  assert.deepEqual(batchRows.value.map(row => row.tokens), [4])
  preset.value = ''
  await nextTick()
  view.value = 'single'
  await nextTick()
  resolve[5](5)
  await nextTick()
  assert.equal(calls.length, 6)
  assert.equal(batchRows.value.length, 0)
  assert.equal(batchRunning.value, false)
})

test('token previews cap rendered rows without truncating the full analysis', () => {
  for (const count of [0, 4000, 4001, 100000]) {
    const tokens = Array.from({ length: count }, (_, index) => ({ index }))
    const preview = tokenPreview(tokens)
    assert.equal(preview.length, Math.min(4000, count))
    assert.equal(preview.at(-1), tokens[preview.length - 1])
    assert.equal(tokens.length, count)
  }
})

test('later table pages preserve original token indices and cover the tail', () => {
  const tokens = Array.from({ length: 8001 }, (_, index) => ({ index }))
  assert.equal(tokenPreview(tokens, 1)[0].index, 4000)
  assert.deepEqual(tokenPreview(tokens, 2), [{ index: 8000 }])
})
