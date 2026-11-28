import { cleanup, render, screen, waitFor } from '@testing-library/svelte';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { createApiClient } from '../../lib/api/client';
import { batch, item } from '../batches/fixtures';
import { outputFixture } from './fixtures';
import Generations from './Generations.svelte';
import { createFakeServer, jsonResponse } from './http';

const hoisted = vi.hoisted(() => ({ client: undefined as unknown }));
vi.mock('../../lib/api/client', async (original) => {
  const module = await original<typeof import('../../lib/api/client')>();
  return {
    ...module,
    get api() {
      return hoisted.client;
    },
  };
});
const server = createFakeServer();
hoisted.client = createApiClient(server.fetcher);
const run = (status: string, extra: Record<string, unknown> = {}) => ({
  id: 'run-1',
  status,
  workflow_id: 'character-portrait',
  workflow_version: '1',
  workflow_sha256: 'x',
  created_at: '2026-11-28T10:00:00Z',
  updated_at: '2026-11-28T10:00:00Z',
  prompt_id: 'p',
  parameters: {},
  ...extra,
});

beforeEach(() => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
  server.on('GET', '/api/v1/characters/char-1/decisions', { decisions: [] });
});
afterEach(() => {
  cleanup();
  server.reset();
  vi.useRealTimers();
});

const show = (generation: { kind: 'run' | 'batch'; id: string }) =>
  render(Generations, { generation, characterId: 'char-1', specVersion: 2 });
const advance = (ms = 1100) => vi.advanceTimersByTimeAsync(ms);

test('shows no image until the run is confirmed as completed', async () => {
  const states = [run('queued'), run('running'), run('completed')];
  server.on('GET', '/api/v1/runs/run-1', () =>
    jsonResponse(states.shift() ?? run('completed')),
  );
  server.on('GET', '/api/v1/outputs', { outputs: [outputFixture('run-1:0')] });
  show({ kind: 'run', id: 'run-1' });
  await advance(10);
  expect(await screen.findByText(/Queued/)).toBeTruthy();
  expect(screen.queryAllByRole('article')).toHaveLength(0);
  expect(server.callsTo('GET', '/api/v1/outputs')).toHaveLength(0);
  await advance();
  expect(await screen.findByText(/Running/)).toBeTruthy();
  expect(server.callsTo('GET', '/api/v1/outputs')).toHaveLength(0);
  await advance(2000);
  await waitFor(() => expect(screen.getAllByRole('article')).toHaveLength(1));
  expect(server.callsTo('GET', '/api/v1/outputs')[0].url).toBe(
    '/api/v1/outputs?run=run-1&limit=50',
  );
});

test('a completed run without outputs is not shown as a success', async () => {
  server.on('GET', '/api/v1/runs/run-1', () => jsonResponse(run('completed')));
  server.on('GET', '/api/v1/outputs', { outputs: [] });
  show({ kind: 'run', id: 'run-1' });
  expect(await screen.findByText(/lists no outputs/)).toBeTruthy();
  expect(screen.queryAllByRole('article')).toHaveLength(0);
});

test('a failed run shows its error and loads no outputs', async () => {
  server.on('GET', '/api/v1/runs/run-1', () =>
    jsonResponse(run('failed', { error: 'Out of memory' })),
  );
  show({ kind: 'run', id: 'run-1' });
  expect(await screen.findByText(/Out of memory/)).toBeTruthy();
  expect(server.callsTo('GET', '/api/v1/outputs')).toHaveLength(0);
});

test('a batch loads outputs only for runs that completed', async () => {
  const items = [
    item(0, {
      submission: 'submitted',
      run_id: 'run-a',
      run_status: 'completed',
    }),
    item(1, {
      submission: 'submitted',
      run_id: 'run-b',
      run_status: 'running',
    }),
    item(2, { submission: 'outcome_unknown' }),
  ];
  server.on('GET', '/api/v1/batches/batch-1', () =>
    jsonResponse(batch({ id: 'batch-1', state: 'submitted', items })),
  );
  server.on('GET', '/api/v1/outputs', () =>
    jsonResponse({ outputs: [outputFixture('run-a:0')] }),
  );
  show({ kind: 'batch', id: 'batch-1' });
  await waitFor(() => expect(screen.getAllByRole('article')).toHaveLength(1));
  expect(screen.getByRole('article', { name: 'Variation 1' })).toBeTruthy();
  expect(screen.getByText(/Variation 2/).closest('li')!.textContent).toContain(
    'Running',
  );
  expect(screen.getByText(/The submission outcome is unknown/)).toBeTruthy();
  expect(
    server.callsTo('GET', '/api/v1/outputs').map((call) => call.url),
  ).toEqual(['/api/v1/outputs?run=run-a&limit=50']);
});
