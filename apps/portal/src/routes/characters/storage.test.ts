import { beforeEach, expect, test } from 'vitest';
import { BindingFloat } from '../../lib/api/client';
import {
  clearPending,
  loadPending,
  loadRecent,
  rememberGeneration,
  savePending,
} from './storage';

beforeEach(() => sessionStorage.clear());

test('restores a pending submission with its exact numbers and key', () => {
  const body = {
    workflow: 'w',
    parameters: { seed: 18446744073709551615n, cfg: new BindingFloat(7) },
  };
  savePending('char-1', 'run', { key: 'key-1', body });
  const restored = loadPending<typeof body>('char-1', 'run')!;
  expect(restored.key).toBe('key-1');
  expect(restored.body.parameters.seed).toBe(18446744073709551615n);
  expect(String(restored.body.parameters.cfg)).toBe('7.0');
  expect(loadPending('char-2', 'run')).toBeUndefined();
  expect(loadPending('char-1', 'batch')).toBeUndefined();
  clearPending('char-1', 'run');
  expect(loadPending('char-1', 'run')).toBeUndefined();
});

test('refuses a pending body it cannot restore exactly', () => {
  sessionStorage.setItem(
    'genaimage.character.pending.v1:char-1:run',
    JSON.stringify({ key: 'k', body: '{"a": 1.50}' }),
  );
  expect(loadPending('char-1', 'run')).toBeUndefined();
  sessionStorage.setItem(
    'genaimage.character.pending.v1:char-1:run',
    'not json',
  );
  expect(loadPending('char-1', 'run')).toBeUndefined();
});

test('remembers a bounded, de-duplicated list of generations', () => {
  for (let n = 0; n < 8; n++)
    rememberGeneration('char-1', { kind: 'run', id: `run-${n}` });
  rememberGeneration('char-1', { kind: 'run', id: 'run-5' });
  const recent = loadRecent('char-1');
  expect(recent).toHaveLength(6);
  expect(recent[0]).toEqual({ kind: 'run', id: 'run-5' });
  expect(recent.filter(({ id }) => id === 'run-5')).toHaveLength(1);
  sessionStorage.setItem('genaimage.character.recent.v1:char-1', '{"x":1}');
  expect(loadRecent('char-1')).toEqual([]);
});
