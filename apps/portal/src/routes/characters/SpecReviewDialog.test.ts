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
import { problemResponse } from './fixtures';
import { createFakeServer, jsonResponse, problemResponseBody } from './http';
import SpecReviewDialog from './SpecReviewDialog.svelte';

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

const annotation = (id: number, version: number, character = 'char-1') => ({
  id,
  output_id: 'run-1:0',
  run_id: 'run-1',
  kind: 'spec_review',
  model: 'vision-7b',
  created_at: '2026-11-28T10:00:00Z',
  caption: 'Close match',
  adherence_critique: '',
  tags: [],
  prompt: 'p',
  raw_response: 'r',
  spec_review: {
    character_id: character,
    spec_version: version,
    summary: 'Close match',
    label:
      'Model opinion, not approval. Record an approval or rejection separately.',
    dropped: ['unknown element ids dropped: boots'],
    checklist: [
      {
        id: 'cloak',
        category: 'clothing',
        requirement: 'mandatory',
        verdict: 'met',
        note: 'Crimson hood',
      },
      {
        id: 'lantern',
        category: 'equipment',
        requirement: 'flexible',
        verdict: 'deviation',
        note: 'Missing',
      },
    ],
  },
});
const annotationsUrl = '/api/v1/outputs/run-1%3A0/annotations';

beforeEach(() => {
  server.on('GET', annotationsUrl, {
    annotations: [
      annotation(1, 1),
      annotation(2, 2, 'char-other'),
      { ...annotation(3, 2), kind: 'vision_review', spec_review: null },
    ],
  });
});
afterEach(() => {
  cleanup();
  server.reset();
});

const show = () =>
  render(SpecReviewDialog, {
    open: true,
    outputId: 'run-1:0',
    characterId: 'char-1',
    specVersion: 2,
  });

test('lists only this character’s spec reviews, labelled as opinion, with an older-version note', async () => {
  show();
  const card = await screen.findByRole('article', {
    name: 'Review against spec version 1',
  });
  expect(within(card).getByText('Model opinion, not approval.')).toBeTruthy();
  expect(within(card).getByText(/used an older spec version/)).toBeTruthy();
  expect(within(card).getByText('Deviation')).toBeTruthy();
  expect(
    within(card).getByText('unknown element ids dropped: boots'),
  ).toBeTruthy();
  expect(
    screen.queryByRole('article', { name: 'Review against spec version 2' }),
  ).toBeNull();
});

test('runs a review against the current version only when asked', async () => {
  const user = userEvent.setup();
  server.on('POST', '/api/v1/outputs/run-1%3A0/spec-review', () =>
    jsonResponse(annotation(9, 2)),
  );
  show();
  await screen.findByRole('article', { name: 'Review against spec version 1' });
  expect(
    server.callsTo('POST', '/api/v1/outputs/run-1%3A0/spec-review'),
  ).toHaveLength(0);
  await user.click(
    screen.getByRole('button', { name: 'Review against version 2' }),
  );
  await waitFor(() =>
    expect(
      screen.getByRole('article', { name: 'Review against spec version 2' }),
    ).toBeTruthy(),
  );
  const [post] = server.callsTo(
    'POST',
    '/api/v1/outputs/run-1%3A0/spec-review',
  );
  expect(post.body).toBe('{"character_id":"char-1","spec_version":2}');
});

test('reports an unavailable vision model without falling back to another model', async () => {
  const user = userEvent.setup();
  server.on('POST', '/api/v1/outputs/run-1%3A0/spec-review', () =>
    problemResponseBody(
      problemResponse(503, 'assistant-unavailable', {
        detail: 'No vision model is configured.',
      }),
    ),
  );
  show();
  await user.click(
    await screen.findByRole('button', { name: 'Review against version 2' }),
  );
  expect(
    await screen.findByText('No vision model is configured.'),
  ).toBeTruthy();
  expect(server.callsTo('POST', '/api/v1/assistant/prompt')).toHaveLength(0);
});
