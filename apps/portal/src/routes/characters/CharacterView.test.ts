import {
  cleanup,
  render,
  screen,
  waitFor,
  within,
} from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import axe from 'axe-core';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { createApiClient } from '../../lib/api/client';
import CharacterView from './CharacterView.svelte';
import { characterFixture, problemResponse, versionFixture } from './fixtures';
import { createFakeServer, problemResponseBody } from './http';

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

beforeEach(() => {
  sessionStorage.clear();
  server.on(
    'GET',
    '/api/v1/characters/char-1',
    characterFixture({ latest_spec_version: 2 }),
  );
  server.on('GET', '/api/v1/characters/char-1/specs/2', versionFixture(2));
  server.on('GET', '/api/v1/characters/char-1/specs', {
    versions: [versionFixture(2), versionFixture(1)],
  });
  server.on('GET', '/api/v1/characters/char-1/references', { references: [] });
  server.on('GET', '/api/v1/characters/char-1/runs', {
    runs: [
      {
        id: 'run-1',
        status: 'completed',
        workflow_id: 'character-portrait',
        workflow_version: '1',
        workflow_sha256: 'x',
        created_at: '2026-11-28T10:00:00Z',
        updated_at: '2026-11-28T10:00:00Z',
        prompt_id: 'p',
        parameters: {},
        character: { id: 'char-1', spec_version: 2 },
      },
    ],
    next_cursor: null,
  });
  server.on('GET', '/api/v1/characters/char-1/outputs', { outputs: [] });
});
afterEach(() => {
  cleanup();
  server.reset();
});

test('shows the character, its latest spec version and loads each tab only when opened', async () => {
  const user = userEvent.setup();
  render(CharacterView, { id: 'char-1' });
  expect(
    await screen.findByRole('heading', { name: 'Mira', level: 1 }),
  ).toBeTruthy();
  expect(screen.getByText(/Spec version 2/)).toBeTruthy();
  expect(
    server.callsTo('GET', '/api/v1/characters/char-1/references'),
  ).toHaveLength(0);
  expect(server.callsTo('GET', '/api/v1/characters/char-1/runs')).toHaveLength(
    0,
  );
  await user.click(screen.getByRole('tab', { name: 'References' }));
  await waitFor(() =>
    expect(
      server.callsTo('GET', '/api/v1/characters/char-1/references'),
    ).toHaveLength(1),
  );
  await user.click(screen.getByRole('tab', { name: 'Runs' }));
  const link = await screen.findByRole('link', { name: 'run-1' });
  expect(link.getAttribute('href')).toBe('#/runs/run-1');
  await user.click(screen.getByRole('tab', { name: 'Approved' }));
  expect(
    await screen.findByText(
      /No outputs are approved against the current spec version/,
    ),
  ).toBeTruthy();
  expect(
    server.callsTo('GET', '/api/v1/characters/char-1/outputs')[0].url,
  ).toBe(
    '/api/v1/characters/char-1/outputs?state=approved&spec_version=2&limit=24',
  );
});

test('reports a missing character instead of an empty page', async () => {
  server.on('GET', '/api/v1/characters/char-1', () =>
    problemResponseBody(problemResponse(404, 'character-not-found')),
  );
  render(CharacterView, { id: 'char-1' });
  expect(await screen.findByText('character-not-found')).toBeTruthy();
  expect(screen.queryByRole('tab')).toBeNull();
});

test('a character without a spec starts with the first version', async () => {
  server.on(
    'GET',
    '/api/v1/characters/char-1',
    characterFixture({ latest_spec_version: null }),
  );
  server.on('GET', '/api/v1/characters/char-1/specs', { versions: [] });
  render(CharacterView, { id: 'char-1' });
  expect(
    await screen.findByRole('heading', {
      name: 'Write the first spec version',
    }),
  ).toBeTruthy();
  expect(
    screen.getByRole('button', { name: 'Save as version 1' }),
  ).toBeTruthy();
  expect(
    server.callsTo('GET', '/api/v1/characters/char-1/specs/1'),
  ).toHaveLength(0);
});

test('has no axe violations on the spec tab (contrast checked separately)', async () => {
  document.documentElement.lang = 'en-GB';
  document.title = 'Character';
  const { container } = render(CharacterView, { id: 'char-1' });
  await screen.findByRole('heading', { name: 'Mira', level: 1 });
  await within(container).findByText('Version history');
  const result = await axe.run(document, {
    rules: { 'color-contrast': { enabled: false }, region: { enabled: false } },
  });
  expect(result.violations.map(({ id, nodes }) => [id, nodes.length])).toEqual(
    [],
  );
});
