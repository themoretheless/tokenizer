import { h } from 'vue'
import layouts from '../ui/Playground.ui'

const groups = { presets: 'Engine set', views: 'View', layers: 'Token layer' }
const tags = { shell: 'main', topbar: 'header', controls: 'section', workspace: 'section', 'lower-grid': 'section' }

// Studio keys bind browser-only widgets to the compiled Forma tree.
export default {
  props: ['view', 'layer', 'preset', 'counts'],
  emits: ['view', 'layer', 'preset'],
  setup(state, { slots, emit }) {
    function render({ type, props, action, args, children }) {
      const { key, text } = props
      if (type === 'Text') {
        if (slots[key]) return slots[key]()
        return h(key === 'title' ? 'h1' : 'p', { class: key }, text)
      }
      if (type === 'Button') {
        const event = action.slice('actions.'.length)
        const [value] = args
        const selected = state[event] === value
        return h('button', {
          key: value, type: 'button', class: { selected }, 'aria-pressed': selected,
          onClick: () => emit(event, value),
        }, [text, event === 'preset' ? h('small', state.counts[value] || '…') : null])
      }
      const group = groups[key]
      return h(tags[key] || 'div', {
        key, class: [group ? 'segmented' : key, { 'is-compare': key === 'workspace' && state.view === 'compare' }],
        'aria-label': group,
      }, children.map(render))
    }
    return () => layouts[state.view].map(render)
  },
}
