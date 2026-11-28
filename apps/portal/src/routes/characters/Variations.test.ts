import {
  cleanup,
  render,
  screen,
  waitFor,
  within,
} from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { BindingFloat, createApiClient } from '../../lib/api/client';
import { workflowFixture } from './fixtures';
import type { VariationSource } from './guided';
import { createFakeServer } from './http';
import Variations from './Variations.svelte';
import { savePending } from './storage';

const hoisted = vi.hoisted(() => ({ client: undefined as unknown, next: 0n }));
vi.mock('../../lib/api/client', async (original) => {
  const module = await original<typeof import('../../lib/api/client')>();
  return {
    ...module,
    get api() {
      return hoisted.client;
    },
  };
});
vi.mock('../generate/model', async (original) => ({
  ...(await original<typeof import('../generate/model')>()),
  randomSeed: () => 18446744073709551615n - hoisted.next++,
}));

const server = createFakeServer();
hoisted.client = createApiClient(server.fetcher);
const source = (): VariationSource => ({
  workflow: 'character-portrait',
  workflowRevision: 'rev-1',
  preset: 'portrait-2x3',
  parameters: { prompt: 'A pilot', cfg: new BindingFloat(7) },
  seedParameter: { ...workflowFixture().parameters.seed, name: 'seed' },
  origin: 'Reviewed request',
});
const onBatch = vi.fn();

function previewFor(body: string) {
  const seeds = /"values":\[([^\]]*)\]/.exec(body)![1].split(',');
  const items = seeds.map(
    (seed, index) =>
      `{"index":${index},"parameters":{"prompt":"A pilot","cfg":7.0,"seed":${seed}},"sweep_values":{"seed":${seed}},"effective_parameters":{"prompt":"A pilot","cfg":7.0,"width":832,"seed":${seed}}}`,
  );
  return `{"workflow_revision":"rev-1","item_count":${seeds.length},"max_items":${seeds.length},"max_items_cap":64,"items":[${items.join(',')}],"inherited_inputs":[]}`;
}
const batchResponse = `{"id":"batch-7","created_at":"2026-11-28T10:00:00Z","workflow":"character-portrait","workflow_revision":"rev-1","state":"submitting","item_count":3,"max_items":3,"counts":{"pending":3,"submitted":0,"failed":0,"not_submitted":0,"outcome_unknown":0},"parameters":{},"sweep":{"seeds":{"parameter":"seed","values":[]}},"items":[]}`;

beforeEach(() => {
  hoisted.next = 0n;
  sessionStorage.clear();
  server.on(
    'POST',
    '/api/v1/batches/preview',
    (init) =>
      new Response(previewFor(String(init.body)), {
        headers: { 'Content-Type': 'application/json' },
      }),
  );
  server.on(
    'POST',
    '/api/v1/batches',
    () =>
      new Response(batchResponse, {
        status: 201,
        headers: { 'Content-Type': 'application/json' },
      }),
  );
});
afterEach(() => {
  cleanup();
  server.reset();
  vi.clearAllMocks();
});

const show = (props = { source: source() }) =>
  render(Variations, { characterId: 'char-1', onBatch, ...props });

async function preview(user: ReturnType<typeof userEvent.setup>, count = '3') {
  const input = screen.getByLabelText('Number of variations');
  await user.clear(input);
  await user.type(input, count);
  await user.click(screen.getByRole('button', { name: 'Preview every item' }));
}

test('previews every item with exact seeds before anything is created', async () => {
  const user = userEvent.setup();
  show();
  await preview(user);
  const table = await screen.findByRole('table', {
    name: 'Values that differ between items',
  });
  const rows = within(table)
    .getAllByRole('row')
    .slice(1)
    .map((row) => row.textContent);
  expect(rows).toEqual([
    '118446744073709551615',
    '218446744073709551614',
    '318446744073709551613',
  ]);
  expect(screen.getByText(/Shared by every item/)).toBeTruthy();
  expect(screen.getAllByText('7.0').length).toBeGreaterThan(0);
  const [request] = server.callsTo('POST', '/api/v1/batches/preview');
  expect(request.body).toBe(
    '{"workflow":"character-portrait","workflow_revision":"rev-1","preset":"portrait-2x3","parameters":{"prompt":"A pilot","cfg":7.0},"sweep":{"seeds":{"parameter":"seed","values":[18446744073709551615,18446744073709551614,18446744073709551613]}},"max_items":3}',
  );
  expect(server.callsTo('POST', '/api/v1/batches')).toHaveLength(0);
});

test('creates exactly the previewed batch with one key and reports it', async () => {
  const user = userEvent.setup();
  show();
  await preview(user);
  await user.click(
    await screen.findByRole('button', { name: 'Create 3 variations' }),
  );
  await waitFor(() => expect(onBatch).toHaveBeenCalledTimes(1));
  const [preflight] = server.callsTo('POST', '/api/v1/batches/preview');
  const [created] = server.callsTo('POST', '/api/v1/batches');
  expect(created.body).toBe(preflight.body);
  expect(created.headers.get('Idempotency-Key')).toMatch(/^[0-9a-f-]{36}$/);
  expect(onBatch.mock.calls[0][0].id).toBe('batch-7');
  expect(
    (screen.getByRole('button', { name: 'Created' }) as HTMLButtonElement)
      .disabled,
  ).toBe(true);
  expect(sessionStorage.length).toBe(0);
});

test('changing the number drops the preview so it cannot be created unseen', async () => {
  const user = userEvent.setup();
  show();
  await preview(user);
  await screen.findByRole('button', { name: 'Create 3 variations' });
  await user.clear(screen.getByLabelText('Number of variations'));
  await user.type(screen.getByLabelText('Number of variations'), '5');
  expect(
    screen.queryByRole('button', { name: /^Create \d+ variations/ }),
  ).toBeNull();
});

test('an unknown outcome retries the identical batch with the same key', async () => {
  const user = userEvent.setup();
  let attempts = 0;
  server.on('POST', '/api/v1/batches', () => {
    if (++attempts === 1) throw new TypeError('down');
    return new Response(batchResponse, {
      status: 200,
      headers: { 'Content-Type': 'application/json' },
    });
  });
  show();
  await preview(user);
  await user.click(
    await screen.findByRole('button', { name: 'Create 3 variations' }),
  );
  await user.click(
    await screen.findByRole('button', { name: 'Retry with the same key' }),
  );
  await waitFor(() => expect(onBatch).toHaveBeenCalled());
  const [first, second] = server.callsTo('POST', '/api/v1/batches');
  expect(second.headers.get('Idempotency-Key')).toBe(
    first.headers.get('Idempotency-Key'),
  );
  expect(second.body).toBe(first.body);
});

test('offers a batch that was sent before a reload', async () => {
  const user = userEvent.setup();
  const body = {
    workflow: 'character-portrait',
    workflow_revision: 'rev-1',
    parameters: { cfg: new BindingFloat(7) },
    sweep: { seeds: { parameter: 'seed', values: [18446744073709551615n, 2] } },
    max_items: 2,
  };
  savePending('char-1', 'batch', { key: 'saved-key', body });
  show();
  await user.click(
    await screen.findByRole('button', { name: 'Retry the same batch' }),
  );
  await waitFor(() => expect(onBatch).toHaveBeenCalled());
  const [sent] = server.callsTo('POST', '/api/v1/batches');
  expect(sent.headers.get('Idempotency-Key')).toBe('saved-key');
  expect(sent.body).toBe(
    '{"workflow":"character-portrait","workflow_revision":"rev-1","parameters":{"cfg":7.0},"sweep":{"seeds":{"parameter":"seed","values":[18446744073709551615,2]}},"max_items":2}',
  );
});

test('refuses a number outside the allowed range without calling the server', async () => {
  const user = userEvent.setup();
  show();
  await preview(user, '1');
  expect(
    await screen.findByText('Enter a whole number from 2 to 24.'),
  ).toBeTruthy();
  expect(server.callsTo('POST', '/api/v1/batches/preview')).toHaveLength(0);
});
