import { cleanup, render, screen, waitFor } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { createApiClient } from '../../lib/api/client';
import { mockNativeDialog } from '../../test/dialog';
import { decisionFixture, outputFixture, problemResponse } from './fixtures';
import { createFakeServer, jsonResponse, problemResponseBody } from './http';
import OutputTile from './OutputTile.svelte';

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
const decided = vi.fn();
const vary = vi.fn();
const decisionsUrl = '/api/v1/characters/char-1/decisions';

beforeEach(() => {
  sessionStorage.clear();
  server.on('GET', decisionsUrl, { decisions: [], next_cursor: null });
  server.on('POST', decisionsUrl, (init) =>
    jsonResponse(
      decisionFixture({ ...JSON.parse(String(init.body)), id: 'dec-9' }),
      201,
    ),
  );
  server.on('GET', '/api/v1/outputs/run-1%3A0/annotations', {
    annotations: [],
  });
});
afterEach(() => {
  cleanup();
  server.reset();
  vi.clearAllMocks();
});

const show = (extra: Record<string, unknown> = {}) =>
  render(OutputTile, {
    output: outputFixture(),
    label: 'Variation 1',
    characterId: 'char-1',
    specVersion: 2,
    decided,
    vary,
    ...extra,
  });

test('marks an approval made against an older spec version', async () => {
  server.on('GET', decisionsUrl, {
    decisions: [decisionFixture({ spec_version: 1 })],
  });
  show();
  expect(
    await screen.findByText(
      'Approved against spec version 1 (an older version; the current spec is version 2)',
    ),
  ).toBeTruthy();
  const [read] = server.callsTo('GET', decisionsUrl);
  expect(read.url).toContain('output_id=run-1%3A0');
  expect(read.url).toContain('limit=1');
  expect(
    screen
      .getByRole('button', { name: 'Approve Variation 1' })
      .getAttribute('aria-pressed'),
  ).toBe('true');
});

test('a cleared decision reads as undecided and cannot be cleared again', async () => {
  server.on('GET', decisionsUrl, {
    decisions: [decisionFixture({ decision: 'cleared' })],
  });
  show();
  expect(await screen.findByText('Not decided')).toBeTruthy();
  expect(
    (
      screen.getByRole('button', {
        name: 'Clear the decision on Variation 1',
      }) as HTMLButtonElement
    ).disabled,
  ).toBe(true);
});

test('records a decision against the current version with a key and exact body', async () => {
  const user = userEvent.setup();
  show();
  await screen.findByText('Not decided');
  await user.click(screen.getByRole('button', { name: 'Reject Variation 1' }));
  await waitFor(() => expect(decided).toHaveBeenCalledTimes(1));
  const [post] = server.callsTo('POST', decisionsUrl);
  expect(post.body).toBe(
    '{"output_id":"run-1:0","spec_version":2,"decision":"rejected"}',
  );
  expect(post.headers.get('Idempotency-Key')).toMatch(/^[0-9a-f-]{36}$/);
  expect(
    await screen.findByText('Rejected against spec version 2'),
  ).toBeTruthy();
});

test('retries the same click with the same key, and a new click with a new key', async () => {
  const user = userEvent.setup();
  let attempts = 0;
  server.on('POST', decisionsUrl, (init) => {
    if (++attempts === 1) throw new TypeError('down');
    return jsonResponse(decisionFixture(JSON.parse(String(init.body))), 201);
  });
  show();
  await screen.findByText('Not decided');
  await user.click(screen.getByRole('button', { name: 'Approve Variation 1' }));
  await screen.findByText(/The outcome is unknown/);
  await user.click(screen.getByRole('button', { name: 'Approve Variation 1' }));
  await waitFor(() => expect(decided).toHaveBeenCalled());
  await user.click(screen.getByRole('button', { name: 'Reject Variation 1' }));
  await waitFor(() =>
    expect(server.callsTo('POST', decisionsUrl)).toHaveLength(3),
  );
  const keys = server
    .callsTo('POST', decisionsUrl)
    .map((call) => call.headers.get('Idempotency-Key'));
  expect(keys[1]).toBe(keys[0]);
  expect(keys[2]).not.toBe(keys[0]);
});

test('shows a refusal without claiming a decision was recorded', async () => {
  const user = userEvent.setup();
  server.on('POST', decisionsUrl, () =>
    problemResponseBody(problemResponse(422, 'invalid-character-request')),
  );
  show();
  await screen.findByText('Not decided');
  await user.click(screen.getByRole('button', { name: 'Approve Variation 1' }));
  expect(await screen.findByText('invalid-character-request')).toBeTruthy();
  expect(decided).not.toHaveBeenCalled();
  expect(screen.getByText('Not decided')).toBeTruthy();
});

test('links to the run, offers the spec review and varies on request', async () => {
  const user = userEvent.setup();
  show({ decision: decisionFixture() });
  expect(
    screen
      .getByRole('link', { name: /Open the run of Variation 1/ })
      .getAttribute('href'),
  ).toBe('#/runs/run-1');
  expect(server.callsTo('GET', decisionsUrl)).toHaveLength(0);
  await user.click(screen.getByRole('button', { name: 'Vary Variation 1' }));
  expect(vary).toHaveBeenCalledWith(expect.objectContaining({ id: 'run-1:0' }));
  await user.click(
    screen.getByRole('button', { name: 'Review Variation 1 against the spec' }),
  );
  expect(
    await screen.findByRole('dialog', { name: 'Review against the spec' }),
  ).toBeTruthy();
});

test('a click retried after a reload reuses the key for the same decision', async () => {
  const user = userEvent.setup();
  let attempts = 0;
  server.on('POST', decisionsUrl, (init) => {
    if (++attempts === 1) throw new TypeError('down');
    return jsonResponse(decisionFixture(JSON.parse(String(init.body))), 201);
  });
  const first = show();
  await screen.findByText('Not decided');
  await user.click(screen.getByRole('button', { name: 'Approve Variation 1' }));
  await screen.findByText(/The outcome is unknown/);
  first.unmount();
  show();
  await screen.findByText('Not decided');
  await user.click(screen.getByRole('button', { name: 'Approve Variation 1' }));
  await waitFor(() => expect(decided).toHaveBeenCalled());
  const [one, two] = server.callsTo('POST', decisionsUrl);
  expect(two.headers.get('Idempotency-Key')).toBe(
    one.headers.get('Idempotency-Key'),
  );
  expect(two.body).toBe(one.body);
});

test('a batch output states that it is not linked to the character', async () => {
  show({ unlinked: true });
  expect(await screen.findByText(/not linked to the character/)).toBeTruthy();
});

test('approve, reject, approve reuses the unsettled key of the first approval', async () => {
  const user = userEvent.setup();
  let attempts = 0;
  server.on('POST', decisionsUrl, (init) => {
    if (++attempts === 1) throw new TypeError('down');
    return jsonResponse(decisionFixture(JSON.parse(String(init.body))), 201);
  });
  show();
  await screen.findByText('Not decided');
  await user.click(screen.getByRole('button', { name: 'Approve Variation 1' }));
  await screen.findByText(/The outcome is unknown/);
  await user.click(screen.getByRole('button', { name: 'Reject Variation 1' }));
  await waitFor(() => expect(decided).toHaveBeenCalledTimes(1));
  await user.click(screen.getByRole('button', { name: 'Approve Variation 1' }));
  await waitFor(() => expect(decided).toHaveBeenCalledTimes(2));
  const [first, reject, again] = server.callsTo('POST', decisionsUrl);
  expect(again.headers.get('Idempotency-Key')).toBe(
    first.headers.get('Idempotency-Key'),
  );
  expect(reject.headers.get('Idempotency-Key')).not.toBe(
    first.headers.get('Idempotency-Key'),
  );
});
