import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { createApiClient } from '../../lib/api/client';
import { createFakeServer, jsonResponse } from './http';
import ReferencesPanel from './ReferencesPanel.svelte';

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
const upload = `sha256:${'c'.repeat(64)}`;
const reference = (id: string, extra: Record<string, unknown> = {}) => ({
  id,
  character_id: 'char-1',
  upload_id: upload,
  role: 'sketch',
  note: 'Front sketch',
  added_at: '2026-11-28T10:00:00Z',
  removed_at: null,
  ...extra,
});
const base = '/api/v1/characters/char-1/references';

beforeEach(() => {
  server.on('GET', base, { references: [reference('ref-1')] });
  server.on('POST', '/api/v1/uploads', {
    upload_id: upload,
    sha256: 'c'.repeat(64),
    media_type: 'image/png',
    original_filename: 'sketch.png',
    byte_size: 8,
  });
  server.on('GET', '/api/v1/settings', { settings: {} });
});
afterEach(() => {
  cleanup();
  server.reset();
});

const png = () =>
  new File(
    [
      new Uint8Array([
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0,
      ]),
    ],
    'sketch.png',
    {
      type: 'image/png',
    },
  );

test('attaches an uploaded image with a role, a note and one key', async () => {
  const user = userEvent.setup();
  server.on('POST', base, () =>
    jsonResponse(reference('ref-2', { role: 'mask' }), 201),
  );
  render(ReferencesPanel, { characterId: 'char-1' });
  await screen.findByText(/Front sketch/);
  const attach = screen.getByRole('button', {
    name: 'Attach to the character',
  }) as HTMLButtonElement;
  expect(attach.disabled).toBe(true);
  await fireEvent.change(screen.getByLabelText(/^Image/), {
    target: { files: [png()] },
  });
  await screen.findByText(`Upload ID: ${upload}`.replace('Upload ID: ', ''), {
    exact: false,
  });
  await user.selectOptions(screen.getByLabelText('Role'), 'mask');
  await user.type(screen.getByLabelText('Note (optional)'), 'Hood area');
  await user.click(attach);
  await waitFor(() => expect(server.callsTo('POST', base)).toHaveLength(1));
  const [post] = server.callsTo('POST', base);
  expect(post.body).toBe(
    `{"upload_id":"${upload}","role":"mask","note":"Hood area"}`,
  );
  expect(post.headers.get('Idempotency-Key')).toMatch(/^[0-9a-f-]{36}$/);
  expect(
    await screen.findByText(
      /It is not used by any generation unless you choose it/,
    ),
  ).toBeTruthy();
});

test('removes a reference only after confirmation, without a body', async () => {
  const user = userEvent.setup();
  server.on('POST', `${base}/ref-1/remove`, () =>
    jsonResponse(reference('ref-1', { removed_at: '2026-11-28T11:00:00Z' })),
  );
  render(ReferencesPanel, { characterId: 'char-1' });
  await user.click(
    await screen.findByRole('button', { name: /Remove the sketch reference/ }),
  );
  expect(server.callsTo('POST', `${base}/ref-1/remove`)).toHaveLength(0);
  await user.click(
    screen.getByRole('button', {
      name: 'Confirm removing the sketch reference',
    }),
  );
  await waitFor(() =>
    expect(server.callsTo('POST', `${base}/ref-1/remove`)).toHaveLength(1),
  );
  expect(
    server.callsTo('POST', `${base}/ref-1/remove`)[0].body,
  ).toBeUndefined();
  await waitFor(() => expect(screen.queryByText(/Front sketch/)).toBeNull());
});

test('shows removed references on request', async () => {
  const user = userEvent.setup();
  render(ReferencesPanel, { characterId: 'char-1' });
  await screen.findByText(/Front sketch/);
  server.on('GET', base, {
    references: [
      reference('ref-1'),
      reference('ref-0', { note: 'Old', removed_at: '2026-11-27T10:00:00Z' }),
    ],
  });
  await user.click(screen.getByLabelText('Show removed references'));
  expect(await screen.findByText(/Removed/)).toBeTruthy();
  expect(server.callsTo('GET', base).at(-1)!.url).toContain(
    'include_removed=true',
  );
});
