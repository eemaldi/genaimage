import {
  cleanup,
  render,
  screen,
  waitFor,
  within,
} from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { createApiClient } from '../../lib/api/client';
import { mockNativeDialog } from '../../test/dialog';
import {
  characterFixture,
  checkpointsFixture,
  outputFixture,
  versionFixture,
  workflowFixture,
} from './fixtures';
import GeneratePanel from './GeneratePanel.svelte';
import { createFakeServer, jsonResponse } from './http';
import { rememberGeneration } from './storage';

mockNativeDialog();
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

const recorded = (revision: string | null) =>
  `{"id":"run-1","status":"completed","workflow_id":"character-portrait","workflow_version":"1.0.0","workflow_sha256":"x","workflow_revision":${JSON.stringify(revision)},"created_at":"2026-11-28T10:00:00Z","updated_at":"2026-11-28T10:00:00Z","prompt_id":"p","character":{"id":"char-1","spec_version":2},"parameters":{"checkpoint":"sd_xl_base_1.0.safetensors","prompt":"A pilot","seed":18446744073709551615,"cfg":7.0,"steps":30}}`;
const workflowText = (revision = 'rev-1') =>
  JSON.stringify(workflowFixture({ revision }));

beforeEach(() => {
  sessionStorage.clear();
  rememberGeneration('char-1', { kind: 'run', id: 'run-1' });
  server.on('GET', '/api/v1/workflows', {
    workflows: [
      {
        id: 'character-portrait',
        name: 'Character portrait',
        available: true,
        source: 'pack:character-art',
        revision: 'rev-1',
        version: '1.0.0',
        unavailable_reason: null,
      },
      {
        id: 'my-own',
        name: 'Mine',
        available: true,
        source: 'user',
        revision: 'r',
        version: '1',
        unavailable_reason: null,
      },
    ],
    diagnostics: [],
  });
  server.on('GET', '/api/v1/workflows/character-portrait', workflowText());
  server.on('GET', '/api/v1/templates', { templates: [], diagnostics: [] });
  server.on('GET', '/api/v1/models/checkpoints', checkpointsFixture());
  server.on('GET', '/api/v1/characters/char-1/references', { references: [] });
  server.on('GET', '/api/v1/runs/run-1', recorded('rev-1'));
  server.on('GET', '/api/v1/outputs', { outputs: [outputFixture('run-1:0')] });
  server.on('GET', '/api/v1/characters/char-1/decisions', { decisions: [] });
});
afterEach(() => {
  cleanup();
  server.reset();
});

const show = (latest = versionFixture(2)) =>
  render(GeneratePanel, {
    character: characterFixture(),
    latest,
    decided: vi.fn(),
    editSpec: vi.fn(),
  });

test('offers only pack workflows and asks for a spec first when there is none', async () => {
  show();
  const workflow = (await screen.findByLabelText(
    'Workflow',
  )) as HTMLSelectElement;
  expect([...workflow.options].map((option) => option.text)).toEqual([
    'Character portrait',
  ]);
  cleanup();
  const editSpec = vi.fn();
  render(GeneratePanel, {
    character: characterFixture(),
    latest: undefined,
    decided: vi.fn(),
    editSpec,
  });
  await userEvent.click(screen.getByRole('button', { name: 'Write the spec' }));
  expect(editSpec).toHaveBeenCalled();
});

test('vary this prefills a batch from the recorded run, pinned to its revision', async () => {
  const user = userEvent.setup();
  show();
  await user.click(
    await screen.findByRole('button', { name: 'Vary Single image' }),
  );
  const section = await screen.findByRole('region', {
    name: 'Make variations',
  });
  expect(section.textContent).toContain('Run run-1, workflow revision rev-1');
  expect(section.textContent).toContain('rev-1');
  server.on('POST', '/api/v1/batches/preview', (init) => {
    const body = String(init.body);
    expect(body).toContain(
      '"parameters":{"checkpoint":"sd_xl_base_1.0.safetensors","prompt":"A pilot","cfg":7.0,"steps":30}',
    );
    expect(body).toContain('"workflow_revision":"rev-1"');
    expect(body).toContain('"character":{"id":"char-1","spec_version":2}');
    expect(body).not.toContain('"seed":18446744073709551615,');
    return jsonResponse({
      workflow_revision: 'rev-1',
      item_count: 2,
      max_items: 2,
      max_items_cap: 64,
      items: [0, 1].map((index) => ({
        index,
        parameters: {},
        sweep_values: {},
        effective_parameters: { seed: index },
      })),
    });
  });
  await user.clear(within(section).getByLabelText('Number of variations'));
  await user.type(within(section).getByLabelText('Number of variations'), '2');
  await user.click(
    within(section).getByRole('button', { name: 'Preview every item' }),
  );
  await within(section).findByRole('button', { name: 'Create 2 variations' });
  expect(server.callsTo('POST', '/api/v1/batches')).toHaveLength(0);
});

test('vary this refuses when the workflow changed since the run and submits nothing', async () => {
  const user = userEvent.setup();
  server.on('GET', '/api/v1/runs/run-1', recorded('rev-0'));
  show();
  await user.click(
    await screen.findByRole('button', { name: 'Vary Single image' }),
  );
  const alert = await screen.findByText(/has changed since run run-1/);
  expect(alert.textContent).toContain('recorded revision rev-0, current rev-1');
  expect(screen.queryByRole('region', { name: 'Make variations' })).toBeNull();
  expect(server.callsTo('POST', '/api/v1/batches/preview')).toHaveLength(0);
});

test('vary this refuses a run that recorded no revision', async () => {
  const user = userEvent.setup();
  server.on('GET', '/api/v1/runs/run-1', recorded(null));
  show();
  await user.click(
    await screen.findByRole('button', { name: 'Vary Single image' }),
  );
  expect(await screen.findByText(/recorded no workflow revision/)).toBeTruthy();
  await waitFor(() =>
    expect(
      screen.queryByRole('region', { name: 'Make variations' }),
    ).toBeNull(),
  );
});
