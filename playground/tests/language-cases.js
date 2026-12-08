import { readFileSync } from 'node:fs'

// Shared with the native Rust bridge integration test.
export const LANGUAGE_CASES = JSON.parse(readFileSync(
  new URL('../../tests/fixtures/playground-cases.json', import.meta.url), 'utf8',
))

/** Every language id that must be present in the WASM build. */
export const ALL_LANGUAGE_IDS = Object.keys(LANGUAGE_CASES)

export function defaultMode(language) {
  const entry = LANGUAGE_CASES[language]
  if (!entry) return 'default'
  if (language === 'json') return 'strict'
  return entry.modes[0] ?? 'default'
}
