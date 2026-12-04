import { cleanup, render, screen, waitFor } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { api } from '../api/client';
import AssistantPanel from './AssistantPanel.svelte';
import { mockNativeDialog } from '../../test/dialog';
import { starters, withStarter } from './starters';

mockNativeDialog();
vi.mock('../api/events', () => ({
  events: { on: () => () => undefined },
}));

const conversation = {
  id: 'one',
  title: 'one',
  model: 'local',
  system_prompt: '',
  system_prompt_sha256: 'hash',
  system_prompt_template: 'assistant',
  created_at: '2026-01-01T00:00:00Z',
  updated_at: '2026-01-01T00:00:00Z',
};

function stub(health: 'ok' | 'not_configured' = 'ok') {
  vi.spyOn(api, 'health').mockResolvedValue({
    self: 'ok',
    image_backend: 'ok',
    llm: health,
    llm_text: { status: health, model: 'local' },
  });
  vi.spyOn(api, 'listAssistantToolCalls').mockResolvedValue({ tool_calls: [] });
  vi.spyOn(api, 'getAssistantConversation').mockResolvedValue({
    ...conversation,
    messages: [],
  });
}

beforeEach(() => {
  localStorage.clear();
  vi.spyOn(api, 'listAssistantConversations').mockResolvedValue({
    conversations: [],
    next_cursor: null,
  });
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

it('fills the composer with an editable starter, focuses it and sends nothing', async () => {
  stub();
  const send = vi.spyOn(api, 'sendAssistantMessage');
  const create = vi.spyOn(api, 'createAssistantConversation');
  const user = userEvent.setup();
  render(AssistantPanel, { presentation: 'full' });
  const composer = screen.getByLabelText('Message') as HTMLTextAreaElement;
  await waitFor(() => expect(composer.disabled).toBe(false));
  await user.click(
    screen.getByRole('button', { name: 'Create character art' }),
  );
  expect(composer.value).toBe(starters[0].text);
  expect(document.activeElement).toBe(composer);
  await user.keyboard('a knight');
  expect(composer.value).toBe(`${starters[0].text}a knight`);
  expect(send).not.toHaveBeenCalled();
  expect(create).not.toHaveBeenCalled();
});

it('offers both goals and keeps what the user already typed', async () => {
  stub();
  const user = userEvent.setup();
  render(AssistantPanel, { presentation: 'full' });
  const composer = screen.getByLabelText('Message') as HTMLTextAreaElement;
  await waitFor(() => expect(composer.disabled).toBe(false));
  expect(
    screen.getByRole('group', { name: 'Conversation starters' }),
  ).toBeTruthy();
  await user.type(composer, 'my notes');
  await user.click(
    screen.getByRole('button', { name: 'Generate from a prompt' }),
  );
  expect(composer.value).toBe(`my notes\n${starters[1].text}`);
  expect(withStarter('  ', 'x')).toBe('x');
});

it('disables the starters while the assistant is unavailable', async () => {
  stub('not_configured');
  render(AssistantPanel, { presentation: 'full' });
  await screen.findByText(/Assistant is disabled/);
  for (const starter of starters)
    expect(
      (
        screen.getByRole('button', {
          name: starter.label,
        }) as HTMLButtonElement
      ).disabled,
    ).toBe(true);
});

it('hides the starters once the conversation has messages and in the dock', async () => {
  stub();
  vi.spyOn(api, 'listAssistantConversations').mockResolvedValue({
    conversations: [conversation],
    next_cursor: null,
  });
  vi.spyOn(api, 'getAssistantConversation').mockResolvedValue({
    ...conversation,
    messages: [
      {
        id: 'm1',
        conversation_id: 'one',
        created_at: '2026-01-01T00:00:00Z',
        seq: 1,
        role: 'user',
        status: 'complete',
        content: { user: [{ text: 'hello' }] },
      },
    ] as never,
  });
  render(AssistantPanel, { presentation: 'full' });
  await screen.findByText('hello');
  expect(
    screen.queryByRole('group', { name: 'Conversation starters' }),
  ).toBeNull();
  cleanup();
  render(AssistantPanel, { presentation: 'dock' });
  await screen.findByLabelText('Message');
  expect(
    screen.queryByRole('group', { name: 'Conversation starters' }),
  ).toBeNull();
});
