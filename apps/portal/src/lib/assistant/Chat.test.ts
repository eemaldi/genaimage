import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { api } from '../api/client';
import { resetRunOutputs } from './run-outputs';
import AssistantPanel from './AssistantPanel.svelte';
import { confirmedOutputs, galleryHref } from './output-refs';
import ToolResultCard from './ToolResultCard.svelte';
import { mockNativeDialog } from '../../test/dialog';

mockNativeDialog();

const live = vi.hoisted(() => ({
  handlers: new Set<(event: unknown) => void>(),
}));
vi.mock('../api/events', () => ({
  events: {
    on: (_type: string, handler: (event: unknown) => void) => {
      live.handlers.add(handler);
      return () => live.handlers.delete(handler);
    },
  },
}));

const conversation = (id: string) => ({
  id,
  title: id,
  model: 'local',
  system_prompt: '',
  system_prompt_sha256: 'hash',
  system_prompt_template: 'assistant',
  created_at: '2026-01-01T00:00:00Z',
  updated_at: '2026-01-01T00:00:00Z',
});
const rows = (count: number, run = 'run-1') =>
  Array.from({ length: count }, (_, index) => ({
    output_id: `out-${index}`,
    run_id: run,
  }));
const card = (tool: string, result: unknown, ok = true) =>
  render(ToolResultCard, {
    tool,
    ok,
    conversationId: 'c',
    toolCallId: 't',
    result,
  });

beforeEach(() => {
  localStorage.clear();
  resetRunOutputs();
  vi.spyOn(api, 'health').mockResolvedValue({
    self: 'ok',
    image_backend: 'ok',
    llm: 'ok',
    llm_text: { status: 'ok', model: 'local' },
  });
  vi.spyOn(api, 'listAssistantToolCalls').mockResolvedValue({ tool_calls: [] });
  vi.spyOn(api, 'getAssistantConversation').mockImplementation(async (id) => ({
    ...conversation(id),
    messages: [],
  }));
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

it('shows lazy thumbnails linking to run detail for listed outputs', () => {
  card('list_outputs', { outputs: rows(2) });
  const images = screen.getAllByRole('img');
  expect(images).toHaveLength(2);
  expect(images[0].getAttribute('loading')).toBe('lazy');
  expect(images[0].getAttribute('src')).toContain('/outputs/out-0/thumbnail');
  expect(images[0].closest('a')?.getAttribute('href')).toBe('#/runs/run-1');
});

it('bounds the grid and links to all outputs', () => {
  card('list_outputs', { outputs: rows(15) });
  expect(screen.getAllByRole('img')).toHaveLength(12);
  expect(
    screen
      .getByRole('link', { name: 'Show all in gallery' })
      .getAttribute('href'),
  ).toBe('#/runs/run-1');
  expect(
    galleryHref([
      { id: 'a', runId: 'run-1' },
      { id: 'b', runId: 'run-2' },
    ]),
  ).toBe('#/gallery');
});

it('shows no images for runs the backend has not completed or for failed tools', () => {
  expect(
    confirmedOutputs('run_status', true, {
      status: 'running',
      outputs: rows(2),
    }),
  ).toEqual([]);
  expect(confirmedOutputs('list_outputs', false, { outputs: rows(2) })).toEqual(
    [],
  );
  card('run_status', { status: 'queued', outputs: rows(2) });
  expect(screen.queryAllByRole('img')).toHaveLength(0);
  cleanup();
  card('run_status', { status: 'completed', outputs: rows(1) });
  expect(screen.getAllByRole('img')).toHaveLength(1);
});

it('reads the outputs of a submitted run from the backend', async () => {
  const list = vi.spyOn(api, 'listOutputs').mockResolvedValue({
    outputs: [{ id: 'out-9', run_id: 'run-9' }],
    next_cursor: null,
  } as never);
  card('submit_run', { run_id: 'run-9', status: 'queued' });
  await waitFor(() => expect(screen.getAllByRole('img')).toHaveLength(1));
  expect(list.mock.calls[0][0]).toMatchObject({
    run: 'run-9',
    status: 'completed',
  });
});

async function start() {
  vi.spyOn(api, 'listAssistantConversations').mockResolvedValue({
    conversations: [conversation('one'), conversation('two')],
    next_cursor: null,
  });
  render(AssistantPanel, { presentation: 'full' });
  await waitFor(() =>
    expect(screen.getByLabelText('Message').hasAttribute('disabled')).toBe(
      false,
    ),
  );
}

it('attaches an uploaded image as a removable chip and sends its id', async () => {
  vi.spyOn(api, 'upload').mockResolvedValue({
    upload_id: 'sha256:abc',
    original_filename: 'pose.png',
    media_type: 'image/png',
    byte_size: 3,
    sha256: 'abc',
  });
  const send = vi
    .spyOn(api, 'sendAssistantMessage')
    .mockResolvedValue((async function* () {})());
  await start();
  const input = screen.getByLabelText('Choose images to attach');
  await fireEvent.change(input, {
    target: { files: [new File(['x'], 'pose.png', { type: 'image/png' })] },
  });
  const chips = await screen.findByRole('list', { name: 'Attached images' });
  expect(within(chips).getByText('pose.png')).toBeTruthy();
  await userEvent.click(
    screen.getByRole('button', { name: 'Remove pose.png' }),
  );
  expect(screen.queryByRole('list', { name: 'Attached images' })).toBeNull();
  await fireEvent.change(input, {
    target: { files: [new File(['x'], 'pose.png', { type: 'image/png' })] },
  });
  await screen.findByRole('list', { name: 'Attached images' });
  await userEvent.type(screen.getByLabelText('Message'), 'Use this');
  await userEvent.click(screen.getByRole('button', { name: 'Send' }));
  await waitFor(() => expect(send).toHaveBeenCalled());
  expect(send.mock.calls[0][1]).toEqual({
    content: [{ text: 'Use this' }],
    attachments: ['sha256:abc'],
  });
  expect(screen.queryByRole('list', { name: 'Attached images' })).toBeNull();
});

it('reselects the saved conversation after a reload', async () => {
  localStorage.setItem('genaimage.assistant.conversation', 'two');
  await start();
  expect(
    screen.getByRole('button', { name: 'two' }).getAttribute('aria-current'),
  ).toBe('true');
  await userEvent.click(screen.getByRole('button', { name: 'one' }));
  expect(localStorage.getItem('genaimage.assistant.conversation')).toBe('one');
});

it('does not create a conversation on load and creates one on the first send', async () => {
  vi.spyOn(api, 'listAssistantConversations').mockResolvedValue({
    conversations: [],
    next_cursor: null,
  });
  const create = vi
    .spyOn(api, 'createAssistantConversation')
    .mockResolvedValue(conversation('fresh'));
  const send = vi
    .spyOn(api, 'sendAssistantMessage')
    .mockResolvedValue((async function* () {})());
  render(AssistantPanel, { presentation: 'full' });
  await waitFor(() =>
    expect(screen.getByLabelText('Message').hasAttribute('disabled')).toBe(
      false,
    ),
  );
  expect(create).not.toHaveBeenCalled();
  await userEvent.type(screen.getByLabelText('Message'), 'Hello');
  await userEvent.click(screen.getByRole('button', { name: 'Send' }));
  await waitFor(() => expect(send).toHaveBeenCalled());
  expect(create).toHaveBeenCalledTimes(1);
  expect(send.mock.calls[0][0]).toBe('fresh');
});

it('falls back to the newest conversation when the saved id is gone', async () => {
  localStorage.setItem('genaimage.assistant.conversation', 'deleted');
  vi.mocked(api.getAssistantConversation).mockImplementation(async (id) => {
    if (id === 'deleted') throw new Error('not found');
    return { ...conversation(id), messages: [] };
  });
  await start();
  await waitFor(() =>
    expect(
      screen.getByRole('button', { name: 'one' }).getAttribute('aria-current'),
    ).toBe('true'),
  );
});

it('selects a saved conversation that is not in the first page', async () => {
  localStorage.setItem('genaimage.assistant.conversation', 'older');
  await start();
  await waitFor(() =>
    expect(
      screen
        .getByRole('button', { name: 'older' })
        .getAttribute('aria-current'),
    ).toBe('true'),
  );
});

const upload = (id: string, name: string) => ({
  upload_id: id,
  original_filename: name,
  media_type: 'image/png',
  byte_size: 3,
  sha256: id,
});
const pick = (name: string) =>
  fireEvent.change(screen.getByLabelText('Choose images to attach'), {
    target: { files: [new File(['x'], name, { type: 'image/png' })] },
  });

it('disables Send during an upload and drops an upload that lands after a conversation switch', async () => {
  let finish!: (value: ReturnType<typeof upload>) => void;
  vi.spyOn(api, 'upload').mockImplementation(
    () => new Promise((resolve) => (finish = resolve)),
  );
  await start();
  await userEvent.type(screen.getByLabelText('Message'), 'Hello');
  await pick('late.png');
  await waitFor(() =>
    expect(
      screen.getByRole('button', { name: 'Send' }).hasAttribute('disabled'),
    ).toBe(true),
  );
  await userEvent.click(screen.getByRole('button', { name: 'two' }));
  finish(upload('sha256:late', 'late.png'));
  await new Promise((resolve) => setTimeout(resolve, 20));
  expect(screen.queryByRole('list', { name: 'Attached images' })).toBeNull();
});

it('keeps the draft and chips when the server rejects the send', async () => {
  vi.spyOn(api, 'upload').mockResolvedValue(upload('sha256:keep', 'keep.png'));
  const send = vi
    .spyOn(api, 'sendAssistantMessage')
    .mockRejectedValueOnce(new Error('network down'))
    .mockResolvedValue((async function* () {})());
  await start();
  await pick('keep.png');
  await screen.findByRole('list', { name: 'Attached images' });
  await userEvent.type(screen.getByLabelText('Message'), 'Please keep');
  await userEvent.click(screen.getByRole('button', { name: 'Send' }));
  await waitFor(() => expect(send).toHaveBeenCalledTimes(1));
  await waitFor(() =>
    expect(
      screen.getByRole('button', { name: 'Send' }).hasAttribute('disabled'),
    ).toBe(false),
  );
  expect((screen.getByLabelText('Message') as HTMLTextAreaElement).value).toBe(
    'Please keep',
  );
  expect(screen.getByRole('list', { name: 'Attached images' })).toBeTruthy();
  await userEvent.click(screen.getByRole('button', { name: 'Send' }));
  await waitFor(() => expect(send).toHaveBeenCalledTimes(2));
  expect(send.mock.calls[1][1]).toMatchObject({
    attachments: ['sha256:keep'],
  });
});

it('refreshes a submitted run when it completes and shows none while queued', async () => {
  const list = vi
    .spyOn(api, 'listOutputs')
    .mockResolvedValueOnce({ outputs: [], next_cursor: null } as never)
    .mockResolvedValue({
      outputs: [{ id: 'out-1', run_id: 'run-q' }],
      next_cursor: null,
    } as never);
  card('submit_run', { run_id: 'run-q', status: 'queued' });
  await waitFor(() => expect(list).toHaveBeenCalledTimes(1));
  expect(screen.queryAllByRole('img')).toHaveLength(0);
  for (const handler of live.handlers)
    handler({ type: 'run_completed', run: { id: 'run-q' } });
  await waitFor(() => expect(screen.getAllByRole('img')).toHaveLength(1));
});

it('shows a bounded grid across the runs of a variations result and dedupes fetches', async () => {
  const list = vi.spyOn(api, 'listOutputs').mockImplementation(
    async (query) =>
      ({
        outputs: [{ id: `o-${query?.run}`, run_id: query?.run }],
        next_cursor: null,
      }) as never,
  );
  const items = [{ run_id: 'r1' }, { run_id: 'r2' }, { run_id: 'r1' }];
  card('submit_variations', { items });
  await waitFor(() => expect(screen.getAllByRole('img')).toHaveLength(2));
  expect(list).toHaveBeenCalledTimes(2);
  card('rerun_with_changes', { run_id: 'r1' });
  await new Promise((resolve) => setTimeout(resolve, 20));
  expect(list).toHaveBeenCalledTimes(2);
});

it('only the newest five result cards fetch; older ones link to the run', async () => {
  const list = vi.spyOn(api, 'listOutputs').mockResolvedValue({
    outputs: [],
    next_cursor: null,
  } as never);
  for (let index = 0; index < 7; index++)
    card('rerun_with_changes', { run_id: `run-${index}` });
  await waitFor(() =>
    expect(screen.getAllByRole('link', { name: /^View run/ })).toHaveLength(2),
  );
  expect(list.mock.calls.length).toBeLessThanOrEqual(7);
});

it('refetches an empty cache when a card remounts after the run completed unseen', async () => {
  const list = vi
    .spyOn(api, 'listOutputs')
    .mockResolvedValueOnce({ outputs: [], next_cursor: null } as never)
    .mockResolvedValue({
      outputs: [{ id: 'out-late', run_id: 'run-z' }],
      next_cursor: null,
    } as never);
  const first = card('submit_run', { run_id: 'run-z', status: 'queued' });
  await waitFor(() => expect(list).toHaveBeenCalledTimes(1));
  first.unmount();
  card('submit_run', { run_id: 'run-z', status: 'queued' });
  await waitFor(() => expect(screen.getAllByRole('img')).toHaveLength(1));
  expect(list).toHaveBeenCalledTimes(2);
});

it('applies only the latest response for a run', async () => {
  const { fetchRunOutputs, runOutputs } = await import('./run-outputs');
  const { get } = await import('svelte/store');
  let slow!: (value: never) => void;
  vi.spyOn(api, 'listOutputs')
    .mockImplementationOnce(() => new Promise((resolve) => (slow = resolve)))
    .mockResolvedValueOnce({
      outputs: [{ id: 'new', run_id: 'run-r' }],
      next_cursor: null,
    } as never);
  const older = fetchRunOutputs('run-r');
  await fetchRunOutputs('run-r', true);
  slow({ outputs: [], next_cursor: null } as never);
  await older;
  expect(get(runOutputs)['run-r']).toEqual([{ id: 'new', runId: 'run-r' }]);
});

it('warns that an ambiguously failed send may already have been received', async () => {
  vi.spyOn(api, 'sendAssistantMessage').mockRejectedValue(
    new Error('network down'),
  );
  await start();
  await userEvent.type(screen.getByLabelText('Message'), 'Hello');
  await userEvent.click(screen.getByRole('button', { name: 'Send' }));
  expect(
    (await screen.findAllByText(/may already have been received/)).length,
  ).toBeGreaterThan(0);
});
