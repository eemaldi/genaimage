import { cleanup, render, screen, waitFor } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { createApiClient } from '../../lib/api/client';
import ApprovedPanel from './ApprovedPanel.svelte';
import { decisionFixture, outputFixture } from './fixtures';
import { createFakeServer } from './http';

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
const url = '/api/v1/characters/char-1/outputs';

beforeEach(() => {
  server.on('GET', url, {
    outputs: [
      {
        output: outputFixture('run-1:0'),
        decision: decisionFixture({ spec_version: 3 }),
      },
      {
        output: outputFixture('run-2:0'),
        decision: decisionFixture({ spec_version: 1, output_id: 'run-2:0' }),
      },
    ],
    next_cursor: 'next',
  });
});
afterEach(() => {
  cleanup();
  server.reset();
});

test('shows approvals for the current version and marks older ones when asked for all', async () => {
  const user = userEvent.setup();
  render(ApprovedPanel, {
    characterId: 'char-1',
    latestVersion: 3,
    refreshKey: 0,
  });
  await screen.findAllByRole('article');
  expect(server.callsTo('GET', url)[0].url).toBe(
    `${url}?state=approved&spec_version=3&limit=24`,
  );
  await user.selectOptions(screen.getByLabelText('Show approvals'), 'all');
  await waitFor(() => expect(server.callsTo('GET', url)).toHaveLength(2));
  expect(server.callsTo('GET', url)[1].url).toBe(
    `${url}?state=approved&limit=24`,
  );
  expect(
    await screen.findByText(
      'Approved against spec version 1 (an older version; the current spec is version 3)',
    ),
  ).toBeTruthy();
  expect(screen.getByText('Approved against spec version 3')).toBeTruthy();
  server.on('GET', url, {
    outputs: [
      {
        output: outputFixture('run-3:0'),
        decision: decisionFixture({ output_id: 'run-3:0' }),
      },
    ],
  });
  await user.click(screen.getByRole('button', { name: 'Show more' }));
  await waitFor(() => expect(server.callsTo('GET', url)).toHaveLength(3));
  expect(server.callsTo('GET', url)[2].url).toContain('cursor=next');
});

test('reloads when a decision is recorded elsewhere', async () => {
  const { rerender } = render(ApprovedPanel, {
    characterId: 'char-1',
    latestVersion: 1,
    refreshKey: 0,
  });
  await screen.findAllByRole('article');
  await rerender({ characterId: 'char-1', latestVersion: 1, refreshKey: 1 });
  await waitFor(() => expect(server.callsTo('GET', url)).toHaveLength(2));
});

test('says so when nothing is approved against the current version', async () => {
  server.on('GET', url, { outputs: [] });
  render(ApprovedPanel, {
    characterId: 'char-1',
    latestVersion: 2,
    refreshKey: 0,
  });
  expect(
    await screen.findByText(
      'No outputs are approved against the current spec version.',
    ),
  ).toBeTruthy();
});
