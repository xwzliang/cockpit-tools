import assert from 'node:assert/strict';
import { afterEach, beforeEach, test } from 'node:test';
import {
  ANTIGRAVITY_RUNTIME_TARGET_STORAGE_KEY,
  getAntigravityRuntimeTarget,
  getSavedAntigravityRuntimeTarget,
  initializeAntigravityRuntimeTarget,
  resolveAntigravityNavigationTarget,
  setAntigravityRuntimeTarget,
} from './antigravityRuntimeTarget';

let values: Map<string, string>;
const originalWindow = Object.getOwnPropertyDescriptor(globalThis, 'window');
beforeEach(() => {
  values = new Map();
  Object.defineProperty(globalThis, 'window', {
    configurable: true,
    value: Object.assign(new EventTarget(), {
      localStorage: {
        getItem: (key: string) => values.get(key) ?? null,
        setItem: (key: string, value: string) => { values.set(key, value); },
      },
    }),
  });
});
afterEach(() => {
  if (originalWindow) Object.defineProperty(globalThis, 'window', originalWindow);
  else Reflect.deleteProperty(globalThis, 'window');
});

test('a persisted Antigravity selection wins over startup detection', async () => {
  values.set(ANTIGRAVITY_RUNTIME_TARGET_STORAGE_KEY, 'antigravity');
  await initializeAntigravityRuntimeTarget(async () => { throw new Error('must not scan'); });
  assert.equal(getAntigravityRuntimeTarget(), 'antigravity');
});
test('an explicit IDE selection is also preserved', async () => {
  setAntigravityRuntimeTarget('antigravity_ide');
  await initializeAntigravityRuntimeTarget(async () => 'antigravity');
  assert.equal(getAntigravityRuntimeTarget(), 'antigravity_ide');
});
test('first launch discovers and persists an installed runtime', async () => {
  assert.equal(getSavedAntigravityRuntimeTarget(), null);
  await initializeAntigravityRuntimeTarget(async () => 'antigravity');
  assert.equal(values.get(ANTIGRAVITY_RUNTIME_TARGET_STORAGE_KEY), 'antigravity');
  await initializeAntigravityRuntimeTarget(async () => { throw new Error('must not rescan'); });
});
test('a selection made during startup detection wins, even if it equals the default', async () => {
  let resolve!: (value: 'antigravity') => void;
  const initialization = initializeAntigravityRuntimeTarget(
    () => new Promise(done => { resolve = done; }),
  );
  setAntigravityRuntimeTarget('antigravity_ide');
  resolve('antigravity');
  await initialization;
  assert.equal(getAntigravityRuntimeTarget(), 'antigravity_ide');
});
test('invalid saved values do not suppress first-launch detection', async () => {
  values.set(ANTIGRAVITY_RUNTIME_TARGET_STORAGE_KEY, 'obsolete');
  await initializeAntigravityRuntimeTarget(async () => 'antigravity');
  assert.equal(getAntigravityRuntimeTarget(), 'antigravity');
});
test('dashboard navigation uses the selected view instead of the group default', () => {
  assert.equal(resolveAntigravityNavigationTarget(
    ['antigravity', 'antigravity_ide'], 'antigravity_ide', 'antigravity',
  ), 'antigravity');
  assert.equal(resolveAntigravityNavigationTarget(
    ['antigravity', 'antigravity_ide'], 'antigravity', 'antigravity_ide',
  ), 'antigravity_ide');
});
test('navigation preserves unrelated defaults and explicit standalone entries', () => {
  assert.equal(resolveAntigravityNavigationTarget(['codex'], 'codex', 'antigravity'), 'codex');
  assert.equal(resolveAntigravityNavigationTarget(
    ['antigravity_ide'], 'antigravity_ide', 'antigravity',
  ), 'antigravity_ide');
  assert.equal(resolveAntigravityNavigationTarget([], null, 'antigravity'), undefined);
});
