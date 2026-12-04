import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { afterEach, expect, it, vi } from 'vitest';
import { mockNativeDialog } from '../../test/dialog';
import { api, ApiProblemError, parseAssistantJson } from '../api/client';
import type { Confirmation } from './model';
import ConfirmationCard from './ConfirmationCard.svelte';

mockNativeDialog();

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const previewText = `{
  "workflow_id":"portrait",
  "workflow_revision":"revision-1",
  "preset":"studio",
  "parameters":{
    "seed":900719925474099312345,
    "strength":2.0,
    "offset":-0.0,
    "prompt":"<img src=x onerror=alert(1)>"
  },
  "issues":[]
}`;

function confirmation(overrides: Partial<Confirmation> = {}): Confirmation {
  return {
    confirmation_id: 'confirmation-1',
    status: 'pending',
    conversation_id: 'conversation-1',
    tool_call_id: 'tool-1',
    tool: 'submit_run',
    arguments: {
      workflow_id: 'portrait',
      workflow_revision: 'revision-1',
      preset: 'studio',
      parameters: { seed: 7n },
    },
    json_schema: {
      type: 'object',
      required: ['workflow_id', 'workflow_revision', 'parameters'],
      properties: {
        workflow_id: { type: 'string' },
        workflow_revision: { type: 'string' },
        preset: { type: 'string' },
        parameters: { type: 'object' },
      },
    },
    preview: parseAssistantJson(previewText),
    preview_token: 'token-1',
    ...overrides,
  };
}

async function* stream() {
  yield* [] as never[];
}

function mockDecided(status: Confirmation['status'] = 'succeeded') {
  vi.spyOn(api, 'decideAssistantConfirmation').mockResolvedValue(stream());
  vi.spyOn(api, 'listAssistantToolCalls').mockResolvedValue({
    tool_calls: [
      {
        id: 1,
        conversation_id: 'conversation-1',
        confirmation_id: 'confirmation-1',
        confirmation_status: status,
        tool_call_id: 'tool-1',
        tool: 'submit_run',
        proposed_arguments: {},
        validation_outcome: 'valid',
        decision: 'confirm',
        invocation_ok: status === 'succeeded',
        invocation_result:
          status === 'succeeded'
            ? { run_id: 'run-1', status: 'queued' }
            : undefined,
        created_at: '2026-01-01T00:00:00Z',
      },
    ],
  });
}

it('shows every effective value with exact number lexemes and pins Generate', () => {
  render(ConfirmationCard, {
    confirmation: confirmation(),
    conversationId: 'conversation-1',
  });
  expect(screen.getByText('900719925474099312345')).toBeTruthy();
  expect(screen.getByText('2.0')).toBeTruthy();
  expect(screen.getByText('-0.0')).toBeTruthy();
  expect(screen.getByText('"<img src=x onerror=alert(1)>"')).toBeTruthy();
  expect(screen.queryByRole('img')).toBeNull();
  const link = screen.getByRole('link', { name: 'Open in Generate' });
  const query = new URLSearchParams(link.getAttribute('href')!.split('?')[1]);
  expect(query.get('workflow')).toBe('portrait');
  expect(query.get('wr')).toBe('revision-1');
  expect(query.get('assistant')).toBe('chat');
  expect(link.textContent).toBe('Open in Generate');
  expect(screen.getByText(/It does not submit a run/)).toBeTruthy();
  expect(screen.getByText(/Not submitted/)).toBeTruthy();
});

it('confirms with the reviewed token only once', async () => {
  mockDecided();
  const decide = vi.mocked(api.decideAssistantConfirmation);
  render(ConfirmationCard, {
    confirmation: confirmation(),
    conversationId: 'conversation-1',
  });
  const button = screen.getByRole('button', { name: 'Confirm run' });
  await fireEvent.click(button);
  await fireEvent.click(button);
  expect(decide).toHaveBeenCalledTimes(1);
  expect(decide).toHaveBeenCalledWith(
    'conversation-1',
    'confirmation-1',
    { decision: 'confirm', preview_token: 'token-1' },
    expect.anything(),
  );
  expect(
    await screen.findByText('The backend confirmed the submitted run.'),
  ).toBeTruthy();
  expect(screen.getByRole('link', { name: 'Open run run-1' })).toBeTruthy();
});

it('requires a fresh preview after changing edited arguments and sends its token', async () => {
  const first = parseAssistantJson(previewText);
  const second = parseAssistantJson(
    previewText.replace('900719925474099312345', '900719925474099312346'),
  );
  const preview = vi
    .spyOn(api, 'previewAssistantConfirmation')
    .mockResolvedValueOnce({ preview: first, preview_token: 'edit-token-1' })
    .mockResolvedValueOnce({ preview: second, preview_token: 'edit-token-2' });
  mockDecided();
  const user = userEvent.setup();
  render(ConfirmationCard, {
    confirmation: confirmation(),
    conversationId: 'conversation-1',
  });
  await user.click(screen.getByRole('button', { name: 'Edit' }));
  const dialog = screen.getByRole('dialog', {
    name: 'Edit proposed run arguments',
  });
  await user.click(
    within(dialog).getByRole('button', { name: 'Use exact JSON editor' }),
  );
  const editor = within(dialog).getByLabelText('Arguments (exact JSON)');
  expect(document.activeElement).toBe(editor);
  await fireEvent.input(editor, {
    target: {
      value:
        '{"workflow_id":"portrait","workflow_revision":"revision-1","parameters":{"seed":900719925474099312345}}',
    },
  });
  const confirmEdit = within(dialog).getByRole('button', {
    name: 'Confirm edit',
  });
  expect((confirmEdit as HTMLButtonElement).disabled).toBe(true);
  await user.click(
    within(dialog).getByRole('button', { name: 'Preview edit' }),
  );
  expect((confirmEdit as HTMLButtonElement).disabled).toBe(false);
  await fireEvent.input(editor, {
    target: { value: `${(editor as HTMLTextAreaElement).value} ` },
  });
  expect((confirmEdit as HTMLButtonElement).disabled).toBe(true);
  expect(within(dialog).getByText(/Preview the edit again/)).toBeTruthy();
  await user.click(
    within(dialog).getByRole('button', { name: 'Preview edit' }),
  );
  expect((confirmEdit as HTMLButtonElement).disabled).toBe(false);
  await user.click(confirmEdit);
  expect(preview).toHaveBeenCalledTimes(2);
  expect(api.decideAssistantConfirmation).toHaveBeenCalledWith(
    'conversation-1',
    'confirmation-1',
    expect.objectContaining({
      decision: 'edit',
      preview_token: 'edit-token-2',
    }),
    expect.anything(),
  );
  const sent = vi
    .mocked(api.decideAssistantConfirmation)
    .mock.calls.at(-1)?.[2];
  expect(
    (sent?.arguments as { parameters: { seed: bigint } }).parameters.seed,
  ).toBe(900719925474099312345n);
});

it('rejects with an optional reason', async () => {
  mockDecided('rejected');
  const user = userEvent.setup();
  render(ConfirmationCard, {
    confirmation: confirmation(),
    conversationId: 'conversation-1',
  });
  await user.click(screen.getByRole('button', { name: 'Reject' }));
  const dialog = screen.getByRole('dialog', { name: 'Reject proposed run' });
  await user.type(
    within(dialog).getByLabelText('Reason (optional)'),
    'Not this run.',
  );
  await user.click(
    within(dialog).getByRole('button', { name: 'Reject proposal' }),
  );
  expect(api.decideAssistantConfirmation).toHaveBeenCalledWith(
    'conversation-1',
    'confirmation-1',
    { decision: 'reject', reason: 'Not this run.' },
    expect.anything(),
  );
  expect(
    await screen.findByText(/Rejected\. The run was not submitted/),
  ).toBeTruthy();
});

it('words the reject dialog of a cancellation as a cancellation, not a run', async () => {
  mockDecided('rejected');
  const user = userEvent.setup();
  render(ConfirmationCard, {
    confirmation: cancelConfirmation(),
    conversationId: 'conversation-1',
  });
  await user.click(screen.getByRole('button', { name: 'Reject' }));
  const dialog = screen.getByRole('dialog', {
    name: 'Reject proposed cancellation',
  });
  expect(within(dialog).getByText(/does not cancel the run/)).toBeTruthy();
  await user.click(
    within(dialog).getByRole('button', { name: 'Reject cancellation' }),
  );
  expect(
    await screen.findByText('Rejected. No cancellation was requested.'),
  ).toBeTruthy();
});

it('shows a 409 replacement preview and requires a fresh explicit confirmation', async () => {
  const replacement = parseAssistantJson(
    previewText.replace('revision-1', 'revision-2').replace('2.0', '3.0'),
  );
  vi.spyOn(api, 'decideAssistantConfirmation').mockRejectedValue(
    new ApiProblemError({
      type: 'urn:genaimage:problem:confirmation-preview-changed',
      title: 'Conflict',
      status: 409,
      detail: 'The workflow changed.',
      recovery: 'Review the replacement preview.',
      preview: replacement,
      preview_token: 'replacement-token',
    }),
  );
  const user = userEvent.setup();
  render(ConfirmationCard, {
    confirmation: confirmation(),
    conversationId: 'conversation-1',
  });
  await user.click(screen.getByRole('button', { name: 'Confirm run' }));
  expect(
    (await screen.findAllByText('The workflow changed.')).length,
  ).toBeGreaterThan(0);
  expect(screen.getByText('revision-2')).toBeTruthy();
  expect(screen.getByText('3.0')).toBeTruthy();
  expect(api.decideAssistantConfirmation).toHaveBeenCalledTimes(1);
  const fresh = screen.getByRole('button', {
    name: 'Confirm replacement preview',
  });
  expect((fresh as HTMLButtonElement).disabled).toBe(false);
  await user.click(fresh);
  expect(api.decideAssistantConfirmation).toHaveBeenLastCalledWith(
    'conversation-1',
    'confirmation-1',
    { decision: 'confirm', preview_token: 'replacement-token' },
    expect.anything(),
  );
});

it('shows 422 issues and stays pending', async () => {
  vi.spyOn(api, 'decideAssistantConfirmation').mockRejectedValue(
    new ApiProblemError({
      type: 'about:blank',
      title: 'Arguments invalid',
      status: 422,
      detail: 'seed: must be positive.',
      recovery: 'Edit the arguments.',
      errors: [{ key: 'seed', reason: 'must be positive' }],
    }),
  );
  const user = userEvent.setup();
  render(ConfirmationCard, {
    confirmation: confirmation(),
    conversationId: 'conversation-1',
  });
  await user.click(screen.getByRole('button', { name: 'Confirm run' }));
  expect(
    (await screen.findAllByText('seed: must be positive.')).length,
  ).toBeGreaterThan(0);
  expect(screen.getByText('seed:')).toBeTruthy();
  expect(screen.getByText(/Not submitted/)).toBeTruthy();
  expect(
    (screen.getByRole('button', { name: 'Confirm run' }) as HTMLButtonElement)
      .disabled,
  ).toBe(false);
});

it.each([
  'invoking',
  'failed',
  'outcome_unknown',
  'rejected',
  'expired',
] as const)('renders persisted %s without false success', (status) => {
  render(ConfirmationCard, {
    confirmation: confirmation({ status, invocation_error: 'Backend reason.' }),
    conversationId: 'conversation-1',
  });
  expect(
    screen.queryByText('The backend confirmed the submitted run.'),
  ).toBeNull();
  expect(
    screen.getByText(
      {
        invoking: 'Running',
        failed: 'Failed',
        outcome_unknown: 'Outcome unknown',
        rejected: 'Rejected',
        expired: 'Expired',
      }[status],
      { selector: '.ui-badge' },
    ),
  ).toBeTruthy();
});

it('disables Open in Generate and explains an oversized URL', () => {
  const oversized = confirmation({
    preview: parseAssistantJson(
      `{"workflow_id":"portrait","workflow_revision":"r1","parameters":{"text":"${'x'.repeat(33_000)}"},"issues":[]}`,
    ),
  });
  render(ConfirmationCard, {
    confirmation: oversized,
    conversationId: 'conversation-1',
  });
  expect(
    (
      screen.getByRole('button', {
        name: 'Open in Generate',
      }) as HTMLButtonElement
    ).disabled,
  ).toBe(true);
  expect(screen.getByText(/The share link is too long/)).toBeTruthy();
});

it('supports keyboard entry to the edit dialog and returns focus on close', async () => {
  const user = userEvent.setup();
  render(ConfirmationCard, {
    confirmation: confirmation(),
    conversationId: 'conversation-1',
  });
  const edit = screen.getByRole('button', { name: 'Edit' });
  edit.focus();
  await user.keyboard('{Enter}');
  const dialog = screen.getByRole('dialog', {
    name: 'Edit proposed run arguments',
  });
  expect(dialog).toBeTruthy();
  await waitFor(() =>
    expect(document.activeElement?.tagName.toLowerCase()).toBe('input'),
  );
  const close = within(dialog).getByRole('button', { name: 'Close' });
  close.focus();
  await user.keyboard('{Enter}');
  await waitFor(() => expect(dialog.hasAttribute('open')).toBe(false));
  expect(document.activeElement).toBe(edit);
});

const submitPreviewText = `{
  "workflow_id":"gen-flow",
  "workflow_revision":"revision-1",
  "preset":"portrait",
  "checkpoint_profile":{"id":"base","revision":"profile-rev-3","ignored":["unrelated"]},
  "character":{"id":"char-1","name":"Mara","spec_version":1,"latest_spec_version":2},
  "parameters":{"seed":9007199254740993,"steps":30,"cfg":2.0,"shift":-0.0},
  "effective_values":[
    {"parameter":"seed","value":9007199254740993,"source":"user"},
    {"parameter":"steps","value":30,"source":"preset"},
    {"parameter":"cfg","value":2.0,"source":"checkpoint_profile","checkpoint_profile":"base"}
  ],
  "inherited_inputs":[
    {"parameter":"shift","node":"3","input":"shift","value":-0.0,"source":"workflow"}
  ],
  "issues":[]
}`;

const cancelPreviewText = (status: string) => `{
  "run_id":"run-9","workflow_id":"gen-flow","workflow_revision":"revision-1",
  "status":"${status}","created_at":"2026-01-01T00:00:00Z","batch_id":null,
  "character":{"id":"char-1","name":"Mara","spec_version":1,"latest_spec_version":1},
  "action":"Ask ComfyUI to stop this run. It is cancelled only when its status says so."
}`;

function cancelConfirmation(overrides: Partial<Confirmation> = {}) {
  return confirmation({
    tool: 'cancel_run',
    arguments: { run_id: 'run-9' },
    json_schema: {
      type: 'object',
      required: ['run_id'],
      properties: { run_id: { type: 'string' } },
    },
    preview: parseAssistantJson(cancelPreviewText('queued')),
    ...overrides,
  });
}

const cancelResult = {
  run_id: 'run-9',
  workflow_id: 'gen-flow',
  status: 'cancelling',
  cancellation_requested: true,
  cancelled: false,
  note: 'ComfyUI was asked to stop this run.',
};

function mockSettled(
  tool: string,
  status: Confirmation['status'],
  result: unknown,
  error?: string,
) {
  vi.spyOn(api, 'decideAssistantConfirmation').mockResolvedValue(stream());
  vi.spyOn(api, 'listAssistantToolCalls').mockResolvedValue({
    tool_calls: [
      {
        id: 1,
        conversation_id: 'conversation-1',
        confirmation_id: 'confirmation-1',
        confirmation_status: status,
        tool_call_id: 'tool-1',
        tool,
        proposed_arguments: {},
        validation_outcome: 'valid',
        decision: 'confirm',
        invocation_ok: status === 'succeeded',
        invocation_result: result,
        invocation_error: error,
        created_at: '2026-01-01T00:00:00Z',
      },
    ],
  });
}

it('shows the profile pin, the character link and the source of every submitted value', () => {
  render(ConfirmationCard, {
    confirmation: confirmation({
      preview: parseAssistantJson(submitPreviewText),
    }),
    conversationId: 'conversation-1',
  });
  expect(screen.getByText('profile-rev-3')).toBeTruthy();
  expect(
    screen.getByText(/not applied, the workflow lacks: unrelated/),
  ).toBeTruthy();
  expect(screen.getByText('Mara')).toBeTruthy();
  expect(
    screen.getByText(/not the latest spec version \(latest is 2\)/),
  ).toBeTruthy();
  expect(screen.getByText('9007199254740993')).toBeTruthy();
  expect(screen.getByText('user')).toBeTruthy();
  expect(screen.getByText('preset')).toBeTruthy();
  expect(screen.getByText('checkpoint profile base')).toBeTruthy();
  expect(screen.getByText('2.0')).toBeTruthy();
  expect(screen.getByText(/Inherited workflow inputs/)).toBeTruthy();
  expect(screen.getByText('-0.0')).toBeTruthy();
  expect(screen.getByText(/node 3 input shift/)).toBeTruthy();
  expect(
    screen.getByText(
      /does not carry the checkpoint profile pin or the character link/,
    ),
  ).toBeTruthy();
});

it('says so when a submission names no profile and no character', () => {
  const plain = submitPreviewText
    .replace(/"checkpoint_profile":\{[^}]*\},/, '"checkpoint_profile":null,')
    .replace(/"character":\{[^}]*\},/, '"character":null,');
  render(ConfirmationCard, {
    confirmation: confirmation({ preview: parseAssistantJson(plain) }),
    conversationId: 'conversation-1',
  });
  expect(screen.getAllByText('(none)').length).toBeGreaterThanOrEqual(2);
});

it('words a cancellation as a request and never as a submission', async () => {
  mockSettled('cancel_run', 'succeeded', cancelResult);
  const user = userEvent.setup();
  render(ConfirmationCard, {
    confirmation: cancelConfirmation(),
    conversationId: 'conversation-1',
  });
  expect(screen.getByRole('heading', { name: 'Cancel run' })).toBeTruthy();
  expect(screen.getByText('Not cancelled.')).toBeTruthy();
  expect(screen.queryByText(/Not submitted/)).toBeNull();
  expect(screen.queryByRole('button', { name: 'Confirm run' })).toBeNull();
  expect(screen.getByText('queued')).toBeTruthy();
  expect(screen.queryByRole('link', { name: 'Open in Generate' })).toBeNull();
  await user.click(
    screen.getByRole('button', { name: 'Request cancellation' }),
  );
  expect(
    await screen.findByText(
      'Cancellation requested; the run is cancelled only when its status says so.',
    ),
  ).toBeTruthy();
  expect(
    screen.queryByText('The backend confirmed the submitted run.'),
  ).toBeNull();
  expect(screen.getByText('cancelling')).toBeTruthy();
  expect(screen.getByRole('link', { name: 'Open run run-9' })).toBeTruthy();
});

it('shows the replacement preview when the run changed status before a cancellation', async () => {
  vi.spyOn(api, 'decideAssistantConfirmation').mockRejectedValue(
    new ApiProblemError({
      type: 'urn:genaimage:problem:confirmation-preview-changed',
      title: 'Conflict',
      status: 409,
      detail: 'The run changed since you reviewed it.',
      recovery: 'Review the replacement preview.',
      preview: parseAssistantJson(cancelPreviewText('running')),
      preview_token: 'replacement-token',
    }),
  );
  const user = userEvent.setup();
  render(ConfirmationCard, {
    confirmation: cancelConfirmation(),
    conversationId: 'conversation-1',
  });
  await user.click(
    screen.getByRole('button', { name: 'Request cancellation' }),
  );
  expect(await screen.findByText('running')).toBeTruthy();
  expect(screen.queryByText('queued')).toBeNull();
  expect(screen.getByText(/The run changed since the proposal/)).toBeTruthy();
  await user.click(
    screen.getByRole('button', { name: 'Confirm replacement preview' }),
  );
  expect(api.decideAssistantConfirmation).toHaveBeenLastCalledWith(
    'conversation-1',
    'confirmation-1',
    { decision: 'confirm', preview_token: 'replacement-token' },
    expect.anything(),
  );
});

it('restores a pending cancellation preview after a reload', async () => {
  vi.spyOn(api, 'previewAssistantConfirmation').mockResolvedValue({
    preview: parseAssistantJson(cancelPreviewText('running')),
    preview_token: 'restored-token',
  });
  render(ConfirmationCard, {
    confirmation: cancelConfirmation({
      preview: undefined,
      preview_token: '',
      json_schema: {},
    }),
    conversationId: 'conversation-1',
  });
  expect(await screen.findByText('running')).toBeTruthy();
  expect(
    (
      screen.getByRole('button', {
        name: 'Request cancellation',
      }) as HTMLButtonElement
    ).disabled,
  ).toBe(false);
});

it('renders a persisted cancellation without calling the run submitted', () => {
  render(ConfirmationCard, {
    confirmation: cancelConfirmation({
      status: 'succeeded',
      preview: undefined,
      preview_token: '',
      json_schema: {},
      invocation_result: parseAssistantJson(JSON.stringify(cancelResult)),
    }),
    conversationId: 'conversation-1',
  });
  expect(
    screen.getByText(
      'Cancellation requested; the run is cancelled only when its status says so.',
    ),
  ).toBeTruthy();
  expect(screen.queryByText(/confirmed the submitted run/)).toBeNull();
  expect(screen.getByText('cancelling')).toBeTruthy();
});

it('renders a persisted cancellation that is unknown without success', () => {
  render(ConfirmationCard, {
    confirmation: cancelConfirmation({
      status: 'outcome_unknown',
      preview: undefined,
      invocation_error: 'Outcome unknown. Check run_status for run-9.',
    }),
    conversationId: 'conversation-1',
  });
  expect(
    screen.getByText(/cancellation may or may not have been sent/),
  ).toBeTruthy();
  expect(screen.getByText(/Check run_status for run-9/)).toBeTruthy();
  expect(screen.queryByText(/Cancellation requested/)).toBeNull();
});

it('renders a persisted submission with its pins and the reported status after a reload', () => {
  render(ConfirmationCard, {
    confirmation: confirmation({
      status: 'succeeded',
      preview: undefined,
      preview_token: '',
      json_schema: {},
      invocation_result: parseAssistantJson(
        `{"run_id":"run-1","status":"queued","in_progress":false,"workflow_id":"gen-flow",
          "workflow_revision":"revision-1",
          "checkpoint_profile":{"id":"base","revision":"profile-rev-3"},
          "character":{"id":"char-1","spec_version":1},"replayed":false}`,
      ),
    }),
    conversationId: 'conversation-1',
  });
  expect(
    screen.getByText('The backend confirmed the submitted run.'),
  ).toBeTruthy();
  expect(screen.getByRole('link', { name: 'Open run run-1' })).toBeTruthy();
  expect(screen.getByText('profile-rev-3')).toBeTruthy();
  expect(screen.getByText('char-1')).toBeTruthy();
  expect(screen.getByText('queued')).toBeTruthy();
});

it('does not call a submission that is still in progress confirmed', () => {
  render(ConfirmationCard, {
    confirmation: confirmation({
      status: 'succeeded',
      preview: undefined,
      invocation_result: parseAssistantJson(
        `{"run_id":"run-1","status":"submitting","in_progress":true,"replayed":true,
          "note":"The submission under this confirmation is still in progress."}`,
      ),
    }),
    conversationId: 'conversation-1',
  });
  expect(
    screen.queryByText('The backend confirmed the submitted run.'),
  ).toBeNull();
  expect(screen.getByText(/not yet confirmed as queued/)).toBeTruthy();
  expect(screen.getByText('submitting')).toBeTruthy();
});

it('names the run written under an unknown submission outcome', () => {
  render(ConfirmationCard, {
    confirmation: confirmation({
      status: 'outcome_unknown',
      preview: undefined,
      invocation_error:
        "Outcome unknown. Run 'run-1' was written under this confirmation. Do not submit it again.",
    }),
    conversationId: 'conversation-1',
  });
  expect(screen.getByText(/Run 'run-1' was written/)).toBeTruthy();
  expect(
    screen.queryByText('The backend confirmed the submitted run.'),
  ).toBeNull();
});

const variationsPreviewText = `{
  "workflow_id":"gen-flow","workflow_revision":"revision-1","preset":"portrait",
  "checkpoint_profile":{"id":"base","revision":"sha256:abc","ignored":[]},
  "character":{"id":"char-1","name":"Mara","spec_version":1,"latest_spec_version":1},
  "sweep":{"kind":"count","parameter":"seed","values":[18446744073709551615,7],
    "generated":true,"derivation":"2 seeds generated from this confirmation's ID"},
  "item_count":2,"max_items":16,
  "items":[
    {"index":0,"differs":{"seed":18446744073709551615}},
    {"index":1,"differs":{"seed":7}}
  ],
  "shared_values":[
    {"parameter":"cfg","value":2.0,"source":"checkpoint_profile","checkpoint_profile":"base"},
    {"parameter":"steps","value":30,"source":"preset"}
  ],
  "inherited_inputs":[{"parameter":"shift","node":"3","input":"shift","value":-0.0,"source":"workflow"}],
  "issues":[]
}`;

function variationsConfirmation(overrides: Partial<Confirmation> = {}) {
  return confirmation({
    tool: 'submit_variations',
    arguments: { sweep: { count: 2 } },
    preview: parseAssistantJson(variationsPreviewText),
    ...overrides,
  });
}

it('lists every variation with its exact differing value and the shared values with their sources', () => {
  render(ConfirmationCard, {
    confirmation: variationsConfirmation(),
    conversationId: 'conversation-1',
  });
  expect(
    screen.getByRole('heading', { name: 'Create variations' }),
  ).toBeTruthy();
  expect(screen.getByText('Not submitted.')).toBeTruthy();
  expect(screen.getByText('seed = 18446744073709551615')).toBeTruthy();
  expect(screen.getByText('seed = 7')).toBeTruthy();
  expect(screen.getByText('2.0')).toBeTruthy();
  expect(screen.getByText('checkpoint profile base')).toBeTruthy();
  expect(screen.getByText('-0.0')).toBeTruthy();
  expect(screen.getByText('sha256:abc')).toBeTruthy();
  expect(
    screen.getByText(/2 seeds generated from this confirmation/),
  ).toBeTruthy();
  expect(
    screen.getByRole('button', { name: 'Create variations' }),
  ).toBeTruthy();
  expect(screen.queryByRole('button', { name: 'Confirm run' })).toBeNull();
});

it('words the reject dialog of variations as variations', async () => {
  mockDecided('rejected');
  const user = userEvent.setup();
  render(ConfirmationCard, {
    confirmation: variationsConfirmation(),
    conversationId: 'conversation-1',
  });
  await user.click(screen.getByRole('button', { name: 'Reject' }));
  const dialog = screen.getByRole('dialog', {
    name: 'Reject proposed variations',
  });
  await user.click(
    within(dialog).getByRole('button', { name: 'Reject variations' }),
  );
  expect(
    await screen.findByText('Rejected. No variation was submitted.'),
  ).toBeTruthy();
});

it.each([
  [
    false,
    /The backend accepted every variation\. They are queued, not finished\./,
  ],
  [true, /still being submitted and are not yet confirmed as queued/],
])(
  'reports variations in progress=%s without calling any run finished',
  async (inProgress, wording) => {
    mockSettled('submit_variations', 'succeeded', {
      batch_id: 'batch-1',
      state: inProgress ? 'submitting' : 'submitted',
      in_progress: inProgress,
      note: 'Check run_status for each run_id.',
      items: [
        { index: 0, run_id: 'run-1', status: 'queued' },
        { index: 1, run_id: 'run-2', status: 'queued' },
      ],
    });
    const user = userEvent.setup();
    render(ConfirmationCard, {
      confirmation: variationsConfirmation(),
      conversationId: 'conversation-1',
    });
    await user.click(screen.getByRole('button', { name: 'Create variations' }));
    expect(await screen.findByText(wording)).toBeTruthy();
    expect(screen.getByRole('link', { name: 'run-1' })).toBeTruthy();
    expect(screen.getByRole('link', { name: 'run-2' })).toBeTruthy();
    expect(screen.getAllByText('queued')).toHaveLength(2);
    expect(
      screen.queryByText('The backend confirmed the submitted run.'),
    ).toBeNull();
  },
);

const uploadId = `sha256:${'ab'.repeat(32)}`;
const uploadRecord = {
  upload_id: uploadId,
  sha256: 'ab'.repeat(32),
  byte_size: 12,
  media_type: 'image/png',
  original_filename: 'knight-pose.png',
};

it('shows the diff against the source run, and the carried image inputs', async () => {
  vi.spyOn(api, 'getUpload').mockResolvedValue(uploadRecord);
  const text = submitPreviewText.replace(
    '"issues":[]',
    `"source_run":{"run_id":"run-source"},
     "diff":[{"parameter":"strength","before":2.0,"after":3.5,"source":"user"},
             {"parameter":"seed","before":9007199254740993,"after":18446744073709551615,"source":"user"}],
     "character_source":"source_run","character_change":null,
     "carried_image_inputs":[{"parameter":"reference","value":"${uploadId}"}],
     "issues":[]`,
  );
  render(ConfirmationCard, {
    confirmation: confirmation({
      tool: 'rerun_with_changes',
      arguments: { run_id: 'run-source', changes: {} },
      preview: parseAssistantJson(text),
    }),
    conversationId: 'conversation-1',
  });
  expect(
    screen.getByRole('heading', { name: 'Run with changes' }),
  ).toBeTruthy();
  expect(screen.getByRole('link', { name: 'run-source' })).toBeTruthy();
  expect(screen.getByText('3.5')).toBeTruthy();
  expect(screen.getByText('18446744073709551615')).toBeTruthy();
  expect(
    screen.getByText(/carried unchanged from the source run/),
  ).toBeTruthy();
  expect(await screen.findByText('knight-pose.png')).toBeTruthy();
  const image = screen.getByRole('img', {
    name: 'Attached image knight-pose.png',
  });
  expect(image.getAttribute('src')).toBe(
    `/api/v1/uploads/${encodeURIComponent(uploadId)}/content`,
  );
  expect(screen.getByText(uploadId)).toBeTruthy();
  expect(screen.getByRole('button', { name: 'Run with changes' })).toBeTruthy();
});

it('names an attached reference by its stored file name and keeps the id visible', async () => {
  vi.spyOn(api, 'getUpload').mockResolvedValue(uploadRecord);
  render(ConfirmationCard, {
    confirmation: confirmation({
      tool: 'attach_reference',
      arguments: { upload_id: uploadId, role: 'face' },
      preview: {
        headline: 'Attach a face reference',
        character_name: 'Mira',
        upload: { upload_id: uploadId, media_type: 'image/png' },
        role: 'face',
      },
    }),
    conversationId: 'conversation-1',
  });
  expect(await screen.findByText('knight-pose.png')).toBeTruthy();
  expect(screen.getByRole('img', { name: /knight-pose\.png/ })).toBeTruthy();
  expect(screen.getAllByText(uploadId).length).toBeGreaterThan(0);
});

it('falls back to the bare id, without a thumbnail, when the server cannot name the upload', async () => {
  const lookup = vi
    .spyOn(api, 'getUpload')
    .mockRejectedValue(new Error('not found'));
  render(ConfirmationCard, {
    confirmation: confirmation({
      tool: 'attach_reference',
      arguments: { upload_id: `sha256:${'cd'.repeat(32)}`, role: 'face' },
      preview: {
        character_name: 'Mira',
        upload: {
          upload_id: `sha256:${'cd'.repeat(32)}`,
          media_type: 'image/png',
        },
        role: 'face',
      },
    }),
    conversationId: 'conversation-1',
  });
  await waitFor(() => expect(lookup).toHaveBeenCalled());
  expect(
    screen.getAllByText(`sha256:${'cd'.repeat(32)}`).length,
  ).toBeGreaterThan(0);
  expect(screen.queryByRole('img')).toBeNull();
});

it('shows the attached image again after a reload, from the persisted result', async () => {
  vi.spyOn(api, 'getUpload').mockResolvedValue(uploadRecord);
  render(ConfirmationCard, {
    confirmation: confirmation({
      tool: 'attach_reference',
      status: 'succeeded',
      preview: undefined,
      invocation_result: {
        reference_id: 'ref-1',
        upload_id: uploadId,
        role: 'face',
        character_id: 'c1',
      },
    }),
    conversationId: 'conversation-1',
  });
  expect(await screen.findByText('knight-pose.png')).toBeTruthy();
  expect(screen.getByRole('img', { name: /knight-pose\.png/ })).toBeTruthy();
});

const verified = `"model_check":{"status":"verified","reason":null,"files":[{"parameter":"checkpoint","value":"b.safetensors"}]}`;
const notChecked = `"model_check":{"status":"not_performed","reason":"ComfyUI could not be asked for its model lists.","files":[{"parameter":"checkpoint","value":"b.safetensors"}]}`;
const noneSelected = `"model_check":{"status":"not_applicable","reason":"No model file is selected through a parameter.","files":[]}`;

function modelCheckRow(container: HTMLElement) {
  const row = container.querySelector('.model-check');
  expect(row, 'a model-check row outside the raw preview').toBeTruthy();
  return row as HTMLElement;
}

const withModelCheck = (text: string, check: string) =>
  text.replace('"issues":[]', `${check},"issues":[]`);

it.each([
  ['submit_run', previewText],
  ['submit_variations', variationsPreviewText],
  [
    'rerun_with_changes',
    previewText.replace(
      '"issues":[]',
      '"source_run":{"run_id":"run-source"},"diff":[],"character_source":"source_run","character_change":null,"carried_image_inputs":[],"issues":[]',
    ),
  ],
])(
  'shows the model check of a %s card outside the raw preview',
  (tool, base) => {
    const shown = (check: string) =>
      render(ConfirmationCard, {
        confirmation: confirmation({
          tool,
          arguments: { run_id: 'run-source', changes: {}, sweep: { count: 2 } },
          preview: parseAssistantJson(withModelCheck(base, check)),
        }),
        conversationId: 'conversation-1',
      });
    let view = shown(verified);
    let row = modelCheckRow(view.container);
    expect(row.textContent).toMatch(/Model files: verified/);
    expect(row.textContent).toContain('checkpoint = b.safetensors');
    expect(row.classList.contains('model-warning')).toBe(false);
    cleanup();

    view = shown(notChecked);
    row = modelCheckRow(view.container);
    expect(row.textContent).toMatch(
      /Model files not checked: ComfyUI could not be asked for its model lists\./,
    );
    expect(row.classList.contains('model-warning')).toBe(true);
    cleanup();

    view = shown(noneSelected);
    row = modelCheckRow(view.container);
    expect(row.textContent).toMatch(
      /No model file selected through a parameter/,
    );
    expect(row.textContent).toMatch(/not checked/);
  },
);
