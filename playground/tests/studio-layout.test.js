import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import { test } from 'node:test'
import { runProcess } from '../server/process.js'
import { PRESETS } from '../src/catalog.js'

// One cargo run per test file; the crate build dominates both tests.
let layoutsPromise
function compileLayouts() {
  layoutsPromise ??= readFile(new URL('../ui/Playground.ui', import.meta.url), 'utf8')
    .then((source) => runProcess('cargo',
      ['run', '--quiet', '--locked', '-p', 'themoretheless-tokenizer-forma', '--example', 'playground_layout'],
      { cwd: new URL('../../', import.meta.url), source }))
    .then((stdout) => JSON.parse(stdout))
  return layoutsPromise
}

function flatten(nodes) {
  return nodes.flatMap(node => [node, ...flatten(node.children)])
}

test('Studio layout exposes the right browser widgets and actions in each view', async () => {
  const layouts = await compileLayouts()
  for (const [view, expected] of Object.entries({
    single: ['dialect', 'editor', 'output', 'tokens', 'diagnostics'],
    compare: ['against', 'dialect', 'editor', 'output', 'comparison', 'diff'],
    matrix: ['matrix'],
  })) {
    const nodes = flatten(layouts[view])
    const keys = nodes.map(node => node.props.key)
    for (const key of ['language', 'example', 'status', ...expected]) assert.ok(keys.includes(key), key)
    assert.equal(keys.includes('matrix'), view === 'matrix')
    assert.equal(keys.includes('comparison'), view === 'compare')
    assert.equal(keys.includes('editor'), view !== 'matrix')
    assert.equal(keys.includes('tokens'), view === 'single')
    assert.deepEqual(nodes.filter(node => node.action === 'actions.view').map(node => node.args[0]),
      ['single', 'compare', 'matrix'])
  }
})

test('every Studio button names an action the browser host implements', async () => {
  const layouts = await compileLayouts()
  const buttons = flatten(layouts.single).filter(node => node.type === 'Button')
  assert.ok(buttons.length > 0)
  for (const button of buttons) {
    // StudioLayout slices the event name out of the action, so a button without
    // a click action would render as a no-op instead of failing the build.
    assert.match(button.action ?? '', /^actions\.(preset|view|layer)$/, button.props.text)
    assert.equal(button.args.length, 1, button.props.text)
  }
  const argOf = (action) => buttons.filter(button => button.action === action).map(button => button.args[0])
  // Preset ids and labels live both in the Forma layout and in the browser
  // catalog; a drift would silently show a count of "…" and an empty matrix.
  assert.deepEqual(argOf('actions.preset'), ['', ...PRESETS.map(preset => preset.id)])
  assert.deepEqual(argOf('actions.view'), ['single', 'compare', 'matrix'])
  assert.deepEqual(argOf('actions.layer'), ['semantic', 'syntax'])
})
