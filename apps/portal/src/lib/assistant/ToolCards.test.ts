import { cleanup, render, screen } from '@testing-library/svelte';
import { afterEach, beforeEach, expect, it } from 'vitest';
import { parseAssistantJson } from '../api/client';
import { setShowAdvanced } from '../ui/advanced';
import ToolCallCard from './ToolCallCard.svelte';
import { messageItems } from './model';
import ToolResultCard from './ToolResultCard.svelte';

beforeEach(() => setShowAdvanced(true));
afterEach(() => {
  cleanup();
  setShowAdvanced(false);
});

it('renders tool argument markup as exact text', () => {
  const args = parseAssistantJson(
    '{"prompt":"<img src=x onerror=alert(1)>","seed":900719925474099312345,"strength":2.0,"offset":-0.0}',
  );
  const { container } = render(ToolCallCard, {
    toolCall: { id: 'tool-1', name: 'submit_run', arguments: args },
    conversationId: 'conversation-1',
  });
  expect(container.querySelector('img')).toBeNull();
  expect(container.textContent).toContain('<img src=x onerror=alert(1)>');
  expect(container.textContent).toContain('900719925474099312345');
  expect(container.textContent).toContain('2.0');
  expect(container.textContent).toContain('-0.0');
});

it('shows truncation, run links and proposal Generate links without submitting', () => {
  render(ToolResultCard, {
    tool: 'propose_run',
    ok: true,
    conversationId: 'conversation-1',
    toolCallId: 'tool-1',
    result: parseAssistantJson(
      '{"workflow_id":"portrait","workflow_revision":"r1","preset":null,"parameters":{"seed":900719925474099312345},"issues":[],"truncated":true,"truncation_notes":["Large fields were shortened."]}',
    ),
  });
  expect(
    screen.getAllByText(/Large fields were shortened/).length,
  ).toBeGreaterThan(0);
  expect(
    screen.getByRole('link', { name: 'Open in Generate' }).getAttribute('href'),
  ).toContain('wr=r1');

  const second = render(ToolResultCard, {
    tool: 'submit_run',
    ok: true,
    conversationId: 'conversation-1',
    toolCallId: 'tool-2',
    result: { run_id: 'run/a', status: 'queued' },
  });
  expect(
    second.getByRole('link', { name: 'Open run run/a' }).getAttribute('href'),
  ).toBe('#/runs/run%2Fa');
});

it.each([
  ['failed', false, { ok: false, error: 'Tool failed.' }],
  ['rejected', false, { ok: false, error: 'The user rejected the tool.' }],
  ['unknown', undefined, { result: {} }],
] as const)(
  'persisted %s outcomes never render as succeeded',
  (_label, _ok, wrapper) => {
    const item = messageItems(
      {
        id: 'conversation-1',
        title: 'Conversation',
        model: 'local',
        system_prompt: '',
        system_prompt_sha256: 'hash',
        system_prompt_template: 'assistant',
        created_at: '2026-01-01T00:00:00Z',
        updated_at: '2026-01-01T00:00:00Z',
        messages: [
          {
            id: 'tool-message',
            conversation_id: 'conversation-1',
            seq: 2,
            role: 'tool',
            status: 'complete',
            created_at: '2026-01-01T00:00:00Z',
            content: { tool: { call_id: 'tool-1', result: wrapper } },
          },
        ],
      },
      [
        {
          id: 1,
          conversation_id: 'conversation-1',
          tool_call_id: 'tool-1',
          tool: 'submit_run',
          proposed_arguments: {},
          validation_outcome: 'valid',
          decision: 'not_invoked',
          created_at: '2026-01-01T00:00:00Z',
        },
      ],
    ).at(-1);
    expect(item?.kind).toBe('tool_result');
    if (item?.kind !== 'tool_result')
      throw new Error('Expected a tool result.');
    const rendered = render(ToolResultCard, {
      tool: item.tool,
      ok: item.ok,
      conversationId: item.conversationId,
      toolCallId: item.toolCallId,
      result: item.result,
      error: item.error,
    });
    expect(rendered.queryByText('Succeeded')).toBeNull();
    expect(
      rendered.getByText(_ok === undefined ? 'Unknown outcome' : 'Failed'),
    ).toBeTruthy();
  },
);

it('links a persisted submit_run success to its unwrapped run result', () => {
  const item = messageItems(
    {
      id: 'conversation-1',
      title: 'Conversation',
      model: 'local',
      system_prompt: '',
      system_prompt_sha256: 'hash',
      system_prompt_template: 'assistant',
      created_at: '2026-01-01T00:00:00Z',
      updated_at: '2026-01-01T00:00:00Z',
      messages: [
        {
          id: 'tool-message',
          conversation_id: 'conversation-1',
          seq: 2,
          role: 'tool',
          status: 'complete',
          created_at: '2026-01-01T00:00:00Z',
          content: {
            tool: {
              call_id: 'tool-1',
              result: {
                ok: true,
                result: { run_id: 'persisted-run', status: 'queued' },
              },
            },
          },
        },
      ],
    },
    [
      {
        id: 1,
        conversation_id: 'conversation-1',
        tool_call_id: 'tool-1',
        tool: 'submit_run',
        proposed_arguments: {},
        validation_outcome: 'valid',
        decision: 'invocation_succeeded',
        invocation_ok: true,
        invocation_result: { run_id: 'persisted-run', status: 'queued' },
        created_at: '2026-01-01T00:00:00Z',
      },
    ],
  ).at(-1);
  if (item?.kind !== 'tool_result') throw new Error('Expected a tool result.');
  render(ToolResultCard, {
    tool: item.tool,
    ok: item.ok,
    conversationId: item.conversationId,
    toolCallId: item.toolCallId,
    result: item.result,
    error: item.error,
  });
  expect(
    screen
      .getByRole('link', { name: 'Open run persisted-run' })
      .getAttribute('href'),
  ).toBe('#/runs/persisted-run');
});

it.each([
  ['missing result', { ok: true }],
  ['empty result', { ok: true, result: {} }],
] as const)(
  'does not show a persisted submit_run as succeeded with %s',
  (_label, wrapper) => {
    const item = messageItems(
      {
        id: 'conversation-1',
        title: 'Conversation',
        model: 'local',
        system_prompt: '',
        system_prompt_sha256: 'hash',
        system_prompt_template: 'assistant',
        created_at: '2026-01-01T00:00:00Z',
        updated_at: '2026-01-01T00:00:00Z',
        messages: [
          {
            id: 'tool-message',
            conversation_id: 'conversation-1',
            seq: 2,
            role: 'tool',
            status: 'complete',
            created_at: '2026-01-01T00:00:00Z',
            content: { tool: { call_id: 'tool-1', result: wrapper } },
          },
        ],
      },
      [
        {
          id: 1,
          conversation_id: 'conversation-1',
          tool_call_id: 'tool-1',
          tool: 'submit_run',
          proposed_arguments: {},
          validation_outcome: 'valid',
          decision: 'invocation_succeeded',
          created_at: '2026-01-01T00:00:00Z',
        },
      ],
    ).at(-1);
    if (item?.kind !== 'tool_result')
      throw new Error('Expected a tool result.');
    expect(item.ok).toBeUndefined();
    render(ToolResultCard, {
      tool: item.tool,
      ok: item.ok,
      conversationId: item.conversationId,
      toolCallId: item.toolCallId,
      result: item.result,
      error: item.error,
    });
    expect(screen.queryByText('Succeeded')).toBeNull();
    expect(screen.getByText('Unknown outcome')).toBeTruthy();
    expect(screen.getByText(/Check Jobs/)).toBeTruthy();
  },
);

it('also guards live submit_run success values without a run ID', () => {
  const rendered = render(ToolResultCard, {
    tool: 'submit_run',
    ok: true,
    conversationId: 'conversation-1',
    toolCallId: 'tool-1',
    result: {},
  });
  expect(rendered.queryByText('Succeeded')).toBeNull();
  expect(rendered.getByText('Unknown outcome')).toBeTruthy();
  expect(rendered.getByText(/Check Jobs/)).toBeTruthy();
});

it('collapses a tool call and its result into one human line in Simple mode', () => {
  setShowAdvanced(false);
  const { container } = render(ToolResultCard, {
    tool: 'list_checkpoints',
    ok: true,
    conversationId: 'conversation-1',
    toolCallId: 'tool-1',
    result: { checkpoints: [{}, {}, {}] },
    callArguments: { limit: 10 },
  });
  expect(screen.getByText('Found 3 checkpoints.')).toBeTruthy();
  expect(screen.queryByText('Tool result')).toBeNull();
  expect(container.textContent).toContain('"limit": 10');
});

it('keeps a failure visible and plain in Simple mode', () => {
  setShowAdvanced(false);
  render(ToolResultCard, {
    tool: 'get_character',
    ok: false,
    conversationId: 'conversation-1',
    toolCallId: 'tool-1',
    error: 'Character not found.',
  });
  expect(
    screen.getAllByText(/Read a character: it failed\. Character not found\./)
      .length,
  ).toBeGreaterThan(0);
});

it('never shows a lost run as a success', () => {
  const render_ = (advanced: boolean) => {
    setShowAdvanced(advanced);
    return render(ToolResultCard, {
      tool: 'run_status',
      ok: true,
      conversationId: 'conversation-1',
      toolCallId: 'tool-1',
      result: { run_id: 'abcdef123456', status: 'lost', lost_reason: null },
    });
  };
  render_(true);
  expect(screen.getByText('Run lost')).toBeTruthy();
  expect(screen.queryByText('Succeeded')).toBeNull();
  expect(screen.getByText(/ComfyUI no longer holds this prompt/)).toBeTruthy();
  cleanup();
  render_(false);
  expect(screen.getByText(/The run was lost\./)).toBeTruthy();
});

it('shows a compact call line in Simple mode and the raw row in Advanced mode', () => {
  const props = {
    toolCall: { id: 'tool-1', name: 'list_workflows', arguments: {} },
    conversationId: 'conversation-1',
  };
  setShowAdvanced(false);
  const simple = render(ToolCallCard, props);
  expect(screen.getByText('Looking up the workflows…')).toBeTruthy();
  expect(screen.queryByText('Tool call')).toBeNull();
  simple.unmount();
  setShowAdvanced(true);
  render(ToolCallCard, props);
  expect(screen.getByText('Tool call')).toBeTruthy();
  expect(screen.getByText('list_workflows')).toBeTruthy();
});
