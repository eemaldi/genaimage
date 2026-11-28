import { cleanup, fireEvent, render, screen } from '@testing-library/svelte';
import { afterEach, expect, it, vi } from 'vitest';
import { mockNativeDialog } from '../../test/dialog';
import { api } from '../api/client';
import ConfirmationCard from './ConfirmationCard.svelte';
import type { Confirmation } from './model';

mockNativeDialog();

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const output = 'run-1:0';
const upload = `sha256:${'a'.repeat(64)}`;

const previews: Record<string, unknown> = {
  create_character: {
    headline:
      "Create character 'Mara' with spec version 1 (2 element(s), 2 palette entries, 2 view(s))",
    undoable: false,
    name: 'Mara',
    spec_version: 1,
    spec: { summary: 'A lighthouse keeper' },
    note: 'first pass',
  },
  update_character_spec: {
    headline:
      "Add version 2 of 'Mara', based on version 1 (1 summary; elements ~1; palette ~1)",
    undoable: false,
    character_id: 'char-1',
    character_name: 'Mara',
    based_on: 1,
    latest: 1,
    new_version: 2,
    note: 'storm gear',
    diff: {
      unchanged: false,
      summary: { before: 'A keeper', after: 'A keeper in storm gear' },
      elements: {
        added: [{ id: 'boots' }],
        removed: [],
        changed: [{ id: 'hat' }],
        reordered: true,
        order_after: ['boots', 'hat'],
      },
      palette: { added: [], removed: [], changed: [], reordered: false },
      views: { added: [], removed: [], reordered: false },
    },
  },
  decide_output: {
    headline: `Mark output ${output} of 'Mara' approved against spec version 1`,
    undoable: true,
    character_id: 'char-1',
    character_name: 'Mara',
    output: { output_id: output, run_id: 'run-1', kind: 'image' },
    decision: 'approved',
    spec_version: 1,
    latest_spec_version: 2,
    note: 'lovely',
    current_decision: null,
    resulting_state: { decision: 'approved', spec_version: 1 },
  },
  attach_reference: {
    headline: "Attach the user's image/png image to 'Mara' as a sketch",
    undoable: true,
    character_id: 'char-1',
    character_name: 'Mara',
    upload: { upload_id: upload, media_type: 'image/png', byte_size: 7 },
    role: 'sketch',
    note: 'pose',
    active_references: 0,
    max_active_references: 8,
    also_attached_as: [],
  },
  remove_reference: {
    headline: "Remove the sketch reference from 'Mara'",
    undoable: false,
    character_id: 'char-1',
    character_name: 'Mara',
    reference: {
      reference_id: 'charref-1',
      upload_id: upload,
      role: 'sketch',
      note: 'pose',
      added_at: '2026-01-01T00:00:00Z',
    },
    effect: 'The reference is marked removed; its history is kept.',
  },
};

const results: Record<string, unknown> = {
  create_character: {
    character_id: 'char-1',
    name: 'Mara',
    spec_version: 1,
    replayed: false,
  },
  update_character_spec: {
    character_id: 'char-1',
    version: 3,
    based_on: 2,
    replayed: false,
  },
  decide_output: {
    decision_id: 'dec-1',
    character_id: 'char-1',
    output_id: output,
    spec_version: 2,
    decision: 'approved',
    replayed: false,
  },
  attach_reference: {
    reference_id: 'charref-1',
    character_id: 'char-1',
    upload_id: upload,
    role: 'sketch',
    replayed: false,
  },
  remove_reference: {
    reference_id: 'charref-1',
    character_id: 'char-1',
    removed_at: '2026-01-02T00:00:00Z',
    replayed: false,
  },
};

const buttons: Record<string, string> = {
  create_character: 'Create',
  update_character_spec: 'Save version',
  decide_output: 'Approve',
  attach_reference: 'Attach reference',
  remove_reference: 'Remove reference',
};

const titles: Record<string, string> = {
  create_character: 'Create character',
  update_character_spec: 'Save spec version',
  decide_output: 'Record decision',
  attach_reference: 'Attach reference',
  remove_reference: 'Remove reference',
};

const tools = Object.keys(previews);

function compact(
  tool: string,
  overrides: Partial<Confirmation> = {},
): Confirmation {
  return {
    confirmation_id: 'confirmation-1',
    status: 'pending',
    conversation_id: 'conversation-1',
    tool_call_id: 'tool-1',
    tool,
    tier: 'compact',
    json_schema: { type: 'object', properties: {} },
    arguments: tool === 'decide_output' ? { decision: 'approved' } : {},
    preview: previews[tool],
    preview_token: 'token-1',
    ...overrides,
  };
}

function mount(confirmation: Confirmation) {
  return render(ConfirmationCard, {
    confirmation,
    conversationId: 'conversation-1',
  });
}

function mockDecided(tool: string, status: string, result?: unknown) {
  async function* stream() {
    yield* [] as never[];
  }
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
        created_at: '2026-01-01T00:00:00Z',
      },
    ],
  } as never);
}

it.each(tools)(
  'shows %s with its own wording, its headline and the raw preview',
  (tool) => {
    const { container } = mount(compact(tool));
    expect(screen.getByRole('heading', { name: titles[tool] })).toBeTruthy();
    expect(screen.getByRole('button', { name: buttons[tool] })).toBeTruthy();
    expect(screen.getByText(/Nothing has been written/)).toBeTruthy();
    expect(
      screen.getByText((previews[tool] as { headline: string }).headline),
    ).toBeTruthy();
    expect(container.querySelector('details.raw pre')?.textContent).toContain(
      '"headline"',
    );
    expect(container.querySelector('.confirmation-card.compact')).toBeTruthy();
    const text = container.textContent ?? '';
    expect(text).not.toMatch(/\brun\b(?!-)/i);
    expect(text).not.toMatch(/Submitting|Open in Generate|Check Jobs/);
  },
);

it('shows the decision state fields and the spec diff with its new order', () => {
  mount(compact('decide_output'));
  expect(
    screen.getByText('Current decision').nextElementSibling?.textContent,
  ).toBe('(none)');
  expect(
    screen.getByText('Resulting state').nextElementSibling?.textContent,
  ).toBe('approved against spec version 1');
  cleanup();
  mount(compact('update_character_spec'));
  expect(screen.getByText('A keeper → A keeper in storm gear')).toBeTruthy();
  expect(screen.getByText('+1 added, ~1 changed, reordered')).toBeTruthy();
  expect(screen.getByText('boots, hat')).toBeTruthy();
  cleanup();
  mount(compact('attach_reference'));
  expect(screen.getByText(upload)).toBeTruthy();
  expect(screen.getByText('image/png')).toBeTruthy();
  expect(screen.getByText('sketch')).toBeTruthy();
});

it('labels the decision button by the proposed decision', () => {
  mount(compact('decide_output', { arguments: { decision: 'rejected' } }));
  expect(screen.getByRole('button', { name: 'Reject' })).toBeTruthy();
  cleanup();
  mount(compact('decide_output', { arguments: { decision: 'cleared' } }));
  expect(screen.getByRole('heading', { name: 'Undo decision' })).toBeTruthy();
  expect(screen.getByRole('button', { name: 'Undo decision' })).toBeTruthy();
});

it('confirms with the reviewed token and says what was written', async () => {
  mockDecided(
    'update_character_spec',
    'succeeded',
    results.update_character_spec,
  );
  mount(compact('update_character_spec'));
  await fireEvent.click(screen.getByRole('button', { name: 'Save version' }));
  expect(api.decideAssistantConfirmation).toHaveBeenCalledWith(
    'conversation-1',
    'confirmation-1',
    { decision: 'confirm', preview_token: 'token-1' },
    expect.anything(),
  );
  expect(
    await screen.findByText(
      'Saved spec version 3 of Mara, based on version 2.',
    ),
  ).toBeTruthy();
});

it.each([
  ['create_character', 'Created character Mara (char-1) with spec version 1.'],
  [
    'update_character_spec',
    'Saved spec version 3 of Mara, based on version 2.',
  ],
  ['decide_output', `Approved output ${output} against spec version 2.`],
  [
    'attach_reference',
    `Attached sketch reference charref-1 (upload ${upload}) to Mara.`,
  ],
  [
    'remove_reference',
    'Removed reference charref-1 from Mara. Its history is kept.',
  ],
])('renders a persisted %s success after a reload', (tool, message) => {
  const { container } = mount(
    compact(tool, {
      status: 'succeeded',
      invocation_result: results[tool],
    }),
  );
  expect(screen.getByText(message)).toBeTruthy();
  expect(container.textContent).not.toMatch(/no run ID|Check Jobs/);
  expect(screen.queryByRole('button', { name: buttons[tool] })).toBeNull();
});

it('shows an undo hint only when the preview is undoable, and invokes nothing', () => {
  const calls = vi.spyOn(api, 'decideAssistantConfirmation');
  mount(
    compact('attach_reference', {
      status: 'succeeded',
      invocation_result: results.attach_reference,
    }),
  );
  expect(screen.getByText(/This can be undone/)).toBeTruthy();
  expect(screen.queryByRole('button', { name: /undo/i })).toBeNull();
  cleanup();
  mount(
    compact('remove_reference', {
      status: 'succeeded',
      invocation_result: results.remove_reference,
    }),
  );
  expect(screen.queryByText(/This can be undone/)).toBeNull();
  expect(calls).not.toHaveBeenCalled();
});

it('says a replayed result wrote nothing new', () => {
  mount(
    compact('create_character', {
      status: 'succeeded',
      invocation_result: {
        ...(results.create_character as object),
        replayed: true,
      },
    }),
  );
  expect(screen.getByText(/nothing new was written/)).toBeTruthy();
});

it('does not invent what was written when the result is empty', () => {
  mount(
    compact('decide_output', { status: 'succeeded', invocation_result: {} }),
  );
  expect(screen.getByText(/does not say what was written/)).toBeTruthy();
  expect(screen.queryByText(/Approved output/)).toBeNull();
});

it.each(tools)(
  'renders a persisted failed %s without implying success',
  (tool) => {
    const { container } = mount(
      compact(tool, { status: 'failed', invocation_error: 'conflict' }),
    );
    const alert = screen.getByRole('alert');
    expect(alert.textContent).toContain('failed');
    expect(alert.textContent).toContain('conflict');
    expect(container.querySelector('.success')).toBeNull();
  },
);

it.each(tools)(
  'renders a persisted outcome_unknown %s without implying success',
  (tool) => {
    const { container } = mount(compact(tool, { status: 'outcome_unknown' }));
    const alert = screen.getByRole('alert');
    expect(alert.textContent).toMatch(/may or may not have been/);
    expect(alert.textContent).toContain('not shown as success');
    expect(container.querySelector('.success')).toBeNull();
    expect(container.textContent).not.toMatch(/Check Jobs|reconcile/);
  },
);

it.each(['rejected', 'expired'] as const)(
  'renders a persisted %s compact confirmation',
  (status) => {
    mount(compact('attach_reference', { status }));
    expect(screen.getByText(/Nothing was written/)).toBeTruthy();
  },
);

it('restores a pending compact preview after a reload', async () => {
  vi.spyOn(api, 'previewAssistantConfirmation').mockResolvedValue({
    preview: previews.remove_reference,
    preview_token: 'token-2',
  } as never);
  mount(compact('remove_reference', { preview: undefined, preview_token: '' }));
  expect(
    await screen.findByText("Remove the sketch reference from 'Mara'"),
  ).toBeTruthy();
  expect(
    (
      screen.getByRole('button', {
        name: 'Remove reference',
      }) as HTMLButtonElement
    ).disabled,
  ).toBe(false);
});
