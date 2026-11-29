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
import AssistantPanel from './AssistantPanel.svelte';
import { confirmedOutputs, galleryHref } from './output-refs';
import ToolResultCard from './ToolResultCard.svelte';
import { mockNativeDialog } from '../../test/dialog';

mockNativeDialog();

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
  expect(galleryHref([...rows(1), ...rows(1, 'run-2')])).toBe('#/gallery');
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
  URL.createObjectURL = vi.fn(() => 'blob:preview');
  URL.revokeObjectURL = vi.fn();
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

it('starts a conversation on the home chat when none exists', async () => {
  vi.spyOn(api, 'listAssistantConversations').mockResolvedValue({
    conversations: [],
    next_cursor: null,
  });
  const create = vi
    .spyOn(api, 'createAssistantConversation')
    .mockResolvedValue(conversation('fresh'));
  render(AssistantPanel, { presentation: 'full' });
  await waitFor(() => expect(create).toHaveBeenCalledTimes(1));
});
