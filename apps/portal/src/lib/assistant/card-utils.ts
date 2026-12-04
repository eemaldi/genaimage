import { buildProposalGenerateUrl } from '../../routes/generate/share';
import { formatExactJson } from '../api/client';
import type { Tone } from '../ui/StatusBadge.svelte';

const confirmationBadges: Record<string, { label: string; tone: Tone }> = {
  pending: { label: 'Pending', tone: 'warning' },
  invoking: { label: 'Running', tone: 'info' },
  succeeded: { label: 'Succeeded', tone: 'success' },
  failed: { label: 'Failed', tone: 'danger' },
  rejected: { label: 'Rejected', tone: 'neutral' },
  expired: { label: 'Expired', tone: 'neutral' },
  outcome_unknown: { label: 'Outcome unknown', tone: 'warning' },
};

export function confirmationStatusBadge(status: string) {
  return Object.hasOwn(confirmationBadges, status)
    ? confirmationBadges[status]
    : { label: status, tone: 'warning' as Tone };
}

export type RunProposal = {
  workflow_id: string;
  workflow_revision: string;
  preset: string | null | undefined;
  parameters: Record<string, unknown>;
  issues?: unknown[];
};

export function asRecord(value: unknown): Record<string, unknown> | undefined {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return;
  return value as Record<string, unknown>;
}

export function asRunProposal(value: unknown): RunProposal | undefined {
  const proposal = asRecord(value);
  const parameters = asRecord(proposal?.parameters);
  if (
    typeof proposal?.workflow_id !== 'string' ||
    typeof proposal.workflow_revision !== 'string' ||
    !parameters
  )
    return;
  const preset = proposal.preset;
  if (preset !== undefined && preset !== null && typeof preset !== 'string')
    return;
  return {
    workflow_id: proposal.workflow_id,
    workflow_revision: proposal.workflow_revision,
    preset: preset as string | null | undefined,
    parameters,
    issues: Array.isArray(proposal.issues) ? proposal.issues : undefined,
  };
}

export function generateAction(value: unknown) {
  const proposal = asRunProposal(value);
  if (!proposal) return undefined;
  try {
    return { proposal, href: buildProposalGenerateUrl(proposal) };
  } catch (error) {
    return {
      proposal,
      error:
        error instanceof Error
          ? error.message
          : 'The Generate link could not be created.',
    };
  }
}

export type EffectiveValue = {
  parameter: string;
  value: unknown;
  source: string;
  profile?: string;
};

export type InheritedInput = {
  parameter: string;
  node?: string;
  input?: string;
  value: unknown;
  source: string;
};

export type ProfilePin = { id: string; revision: string; ignored: string[] };

export type CharacterPin = {
  id: string;
  name?: string;
  specVersion: string;
  latestSpecVersion?: string;
};

export type ModelCheck = {
  status: 'verified' | 'not_performed' | 'not_applicable' | 'failed';
  reason?: string;
  files: { parameter: string; value: string }[];
};

export type RunPins = {
  modelCheck?: ModelCheck;
  effective?: EffectiveValue[];
  inherited: InheritedInput[];
  profile?: ProfilePin;
  character?: CharacterPin;
};

const text = (value: unknown) =>
  typeof value === 'string' ? value : undefined;

const exact = (value: unknown) =>
  value === undefined || value === null ? undefined : formatExactJson(value, 0);

function asProfilePin(value: unknown): ProfilePin | undefined {
  const record = asRecord(value);
  const id = text(record?.id);
  if (!record || !id) return;
  return {
    id,
    revision: text(record.revision) ?? '',
    ignored: Array.isArray(record.ignored)
      ? record.ignored.filter(
          (name): name is string => typeof name === 'string',
        )
      : [],
  };
}

function asCharacterPin(value: unknown): CharacterPin | undefined {
  const record = asRecord(value);
  const id = text(record?.id);
  const specVersion = exact(record?.spec_version);
  if (!record || !id || !specVersion) return;
  return {
    id,
    name: text(record.name),
    specVersion,
    latestSpecVersion: exact(record.latest_spec_version),
  };
}

const MODEL_CHECK_STATUSES = [
  'verified',
  'not_performed',
  'not_applicable',
  'failed',
] as const;

function asModelCheck(value: unknown): ModelCheck | undefined {
  const record = asRecord(value);
  const status = MODEL_CHECK_STATUSES.find((known) => known === record?.status);
  if (!record || !status) return;
  return {
    status,
    reason: text(record.reason),
    files: Array.isArray(record.files)
      ? record.files.flatMap((row) => {
          const item = asRecord(row);
          const parameter = text(item?.parameter);
          const file = text(item?.value);
          return parameter && file ? [{ parameter, value: file }] : [];
        })
      : [],
  };
}

/** Everything a run preview or result pins besides the workflow revision. */
export function runPins(value: unknown): RunPins {
  const record = asRecord(value);
  const effective = Array.isArray(record?.effective_values)
    ? record.effective_values.flatMap((row): EffectiveValue[] => {
        const item = asRecord(row);
        const parameter = text(item?.parameter);
        if (!item || !parameter) return [];
        return [
          {
            parameter,
            value: item.value,
            source: text(item.source) ?? 'unknown',
            profile: text(item.checkpoint_profile),
          },
        ];
      })
    : undefined;
  const inherited = Array.isArray(record?.inherited_inputs)
    ? record.inherited_inputs.flatMap((row): InheritedInput[] => {
        const item = asRecord(row);
        const parameter = text(item?.parameter);
        if (!item || !parameter) return [];
        return [
          {
            parameter,
            node: text(item.node),
            input: text(item.input),
            value: item.value,
            source: text(item.source) ?? 'workflow',
          },
        ];
      })
    : [];
  return {
    modelCheck: asModelCheck(record?.model_check),
    effective,
    inherited,
    profile: asProfilePin(record?.checkpoint_profile),
    character: asCharacterPin(record?.character),
  };
}

export function sourceLabel(source: string, profile?: string) {
  if (source === 'checkpoint_profile')
    return profile ? `checkpoint profile ${profile}` : 'checkpoint profile';
  return source;
}

export function characterIsOutdated(character: CharacterPin) {
  return (
    character.latestSpecVersion !== undefined &&
    character.latestSpecVersion !== character.specVersion
  );
}

export type CancelPreview = {
  runId: string;
  workflowId?: string;
  workflowRevision?: string;
  status: string;
  createdAt?: string;
  batchId?: string;
  character?: CharacterPin;
};

export function asCancelPreview(value: unknown): CancelPreview | undefined {
  const record = asRecord(value);
  const runId = text(record?.run_id);
  const status = text(record?.status);
  if (!record || !runId || !status) return;
  return {
    runId,
    status,
    workflowId: text(record.workflow_id),
    workflowRevision: text(record.workflow_revision),
    createdAt: text(record.created_at),
    batchId: text(record.batch_id),
    character: asCharacterPin(record.character),
  };
}

export type CardCopy = {
  eyebrow: string;
  title: string;
  notDone: string;
  pending: string;
  confirm: string;
  busy: string;
  replacement: string;
  changed: string;
  rejected: string;
  expired: string;
  unknown: string;
  failed: string;
  dismiss: string;
  editTitle: string;
  rejectTitle: string;
  rejectConfirm: string;
  rejectNote: string;
};

type CompactWording = {
  title: string;
  confirm: string;
  busy: string;
  noun: string;
  nothing: string;
  failed: string;
  unknown: string;
};

const COMPACT_WORDING: Record<string, CompactWording> = {
  create_character: {
    title: 'Create character',
    confirm: 'Create',
    busy: 'Creating character…',
    noun: 'character was created',
    nothing: 'Not created.',
    failed: 'Creating the character failed.',
    unknown:
      'The character may or may not have been created. Check the character list before proposing it again.',
  },
  update_character_spec: {
    title: 'Save spec version',
    confirm: 'Save version',
    busy: 'Saving spec version…',
    noun: 'spec version was saved',
    nothing: 'Not saved.',
    failed: 'Saving the spec version failed.',
    unknown:
      'The spec version may or may not have been saved. Check the character’s versions before proposing it again.',
  },
  decide_output: {
    title: 'Record decision',
    confirm: 'Record decision',
    busy: 'Recording decision…',
    noun: 'decision was recorded',
    nothing: 'Not recorded.',
    failed: 'Recording the decision failed.',
    unknown:
      'The decision may or may not have been recorded. Check the output’s current decision before proposing it again.',
  },
  attach_reference: {
    title: 'Attach reference',
    confirm: 'Attach reference',
    busy: 'Attaching reference…',
    noun: 'reference was attached',
    nothing: 'Not attached.',
    failed: 'Attaching the reference failed.',
    unknown:
      'The reference may or may not have been attached. Check the character’s references before proposing it again.',
  },
  remove_reference: {
    title: 'Remove reference',
    confirm: 'Remove reference',
    busy: 'Removing reference…',
    noun: 'reference was removed',
    nothing: 'Not removed.',
    failed: 'Removing the reference failed.',
    unknown:
      'The reference may or may not have been removed. Check the character’s references before proposing it again.',
  },
};

export const isCompactTool = (tool: string) => tool in COMPACT_WORDING;

const DECISION_WORDING: Record<string, { title: string; confirm: string }> = {
  approved: { title: 'Record decision', confirm: 'Approve' },
  rejected: { title: 'Record decision', confirm: 'Reject' },
  cleared: { title: 'Undo decision', confirm: 'Undo decision' },
};

function compactCopy(tool: string, decision: string | undefined): CardCopy {
  const wording = { ...COMPACT_WORDING[tool] };
  const decided = decision ? DECISION_WORDING[decision] : undefined;
  if (tool === 'decide_output' && decided) Object.assign(wording, decided);
  return {
    eyebrow: 'Character confirmation',
    title: wording.title,
    notDone: wording.nothing,
    pending: `Nothing has been written. Review the proposal before confirming.`,
    confirm: wording.confirm,
    busy: wording.busy,
    replacement: 'Confirm replacement preview',
    changed:
      'The proposal changed since it was shown. The replacement preview below has a fresh token and must be explicitly confirmed. Nothing has been written by this change.',
    rejected: `Dismissed. Nothing was written.`,
    expired: `Expired. Nothing was written.`,
    unknown: `Outcome unknown. ${wording.unknown} This is not shown as success.`,
    failed: wording.failed,
    dismiss: 'Dismiss',
    editTitle: 'Edit proposed arguments',
    rejectTitle: 'Dismiss proposal',
    rejectConfirm: 'Dismiss proposal',
    rejectNote:
      'Dismissing leaves the confirmation decided and writes nothing.',
  };
}

/** The wording of a confirmation card, by the tool it confirms. */
export function toolCopy(tool: string, args?: unknown): CardCopy {
  if (isCompactTool(tool))
    return compactCopy(tool, text(asRecord(args)?.decision));
  const shared = {
    busy: 'Submitting…',
    failed: 'The invocation failed.',
    dismiss: 'Reject',
    editTitle: 'Edit proposed run arguments',
    rejectTitle: 'Reject proposed run',
    rejectConfirm: 'Reject proposal',
  };
  if (tool === 'cancel_run')
    return {
      ...shared,
      busy: 'Requesting cancellation…',
      eyebrow: 'Cancellation confirmation',
      title: 'Cancel run',
      editTitle: 'Edit proposed cancellation',
      rejectTitle: 'Reject proposed cancellation',
      rejectConfirm: 'Reject cancellation',
      notDone: 'Not cancelled.',
      pending:
        'Nothing has been cancelled. Review the run and its current status before confirming.',
      confirm: 'Request cancellation',
      replacement: 'Confirm replacement preview',
      changed:
        'The run changed since the proposal. The replacement preview below shows its current status and has a fresh token; confirm it explicitly. Nothing has been cancelled by this change.',
      rejected: 'Rejected. No cancellation was requested.',
      expired: 'Expired. No cancellation was requested.',
      unknown:
        'Outcome unknown — check the run status in Jobs. The cancellation may or may not have been sent, and this is not shown as success.',
      rejectNote:
        'Rejecting leaves the confirmation decided and does not cancel the run.',
    };
  if (tool === 'submit_variations')
    return {
      ...shared,
      busy: 'Submitting variations…',
      eyebrow: 'Variations confirmation',
      title: 'Create variations',
      notDone: 'Not submitted.',
      pending:
        'Nothing has been submitted. Review every item and the shared values before confirming.',
      confirm: 'Create variations',
      replacement: 'Confirm replacement preview',
      changed:
        'The workflow or checkpoint profile changed. The replacement preview below has a fresh token and must be explicitly confirmed again. No variation has been submitted by this change.',
      rejected: 'Rejected. No variation was submitted.',
      expired: 'Expired. No variation was submitted.',
      unknown:
        'Outcome unknown — some of the variations may or may not have been submitted. Check Jobs before proposing them again; this is not shown as success.',
      editTitle: 'Edit proposed variations',
      rejectTitle: 'Reject proposed variations',
      rejectConfirm: 'Reject variations',
      rejectNote:
        'Rejecting leaves the confirmation decided and does not submit any run.',
    };
  if (tool === 'rerun_with_changes')
    return {
      ...shared,
      busy: 'Submitting the changed run…',
      eyebrow: 'Run confirmation',
      title: 'Run with changes',
      notDone: 'Not submitted.',
      pending:
        'Nothing has been submitted. Review the changes against the source run and every effective value before confirming.',
      confirm: 'Run with changes',
      replacement: 'Confirm replacement preview',
      changed:
        'The workflow or checkpoint profile changed since the source run. The replacement preview below has a fresh token and must be explicitly confirmed again. No run has been submitted by this change.',
      rejected: 'Rejected. The changed run was not submitted.',
      expired: 'Expired. The changed run was not submitted.',
      editTitle: 'Edit proposed changes',
      rejectTitle: 'Reject proposed changes',
      rejectConfirm: 'Reject changes',
      rejectNote:
        'Rejecting leaves the confirmation decided and does not submit a run.',
      unknown:
        'Outcome unknown — check Jobs / reconcile before asking for the change again. This is not shown as success.',
    };
  return {
    ...shared,
    eyebrow: 'Run confirmation',
    title: tool === 'submit_run' ? 'Submit run' : tool.replaceAll('_', ' '),
    notDone: 'Not submitted.',
    pending: 'Review every effective value before confirming.',
    confirm: 'Confirm run',
    replacement: 'Confirm replacement preview',
    changed:
      'The workflow changed. The replacement preview below has a fresh token and must be explicitly confirmed again. No run has been submitted by this change.',
    rejected: 'Rejected. The run was not submitted.',
    expired: 'Expired. The run was not submitted.',
    unknown:
      'Outcome unknown — check Jobs / reconcile. This is not shown as success.',
    rejectNote:
      'Rejecting leaves the confirmation decided and does not submit a run.',
  };
}

export type CompactRow = { label: string; value: string };

export type CompactPreview = {
  headline?: string;
  undoable: boolean;
  rows: CompactRow[];
};

const display = (value: unknown) =>
  value === undefined || value === null
    ? undefined
    : typeof value === 'string'
      ? value
      : formatExactJson(value, 0);

function rowsOf(...pairs: [string, unknown][]): CompactRow[] {
  return pairs.flatMap(([label, value]): CompactRow[] => {
    const shown = display(value);
    return shown === undefined ? [] : [{ label, value: shown }];
  });
}

function sectionRows(label: string, section: unknown): CompactRow[] {
  const record = asRecord(section);
  if (!record) return [];
  const count = (key: string) =>
    Array.isArray(record[key]) ? record[key].length : 0;
  const parts = [
    count('added') && `+${count('added')} added`,
    count('removed') && `-${count('removed')} removed`,
    count('changed') && `~${count('changed')} changed`,
    record.reordered === true && 'reordered',
  ].filter(Boolean);
  const rows = parts.length ? [{ label, value: parts.join(', ') }] : [];
  if (record.reordered === true && Array.isArray(record.order_after))
    rows.push({
      label: `${label} order after`,
      value: record.order_after.map(String).join(', '),
    });
  return rows;
}

function beforeAfter(label: string, change: unknown): CompactRow[] {
  const record = asRecord(change);
  if (!record) return [];
  return [
    {
      label,
      value: `${display(record.before) ?? '(none)'} → ${display(record.after) ?? '(none)'}`,
    },
  ];
}

function decisionState(value: unknown) {
  const record = asRecord(value);
  const decision = text(record?.decision);
  if (!record || !decision) return '(none)';
  const version = exact(record.spec_version);
  return `${decision}${version ? ` against spec version ${version}` : ''}`;
}

/** The key fields of a compact tool's preview, in review order. */
export function compactPreview(tool: string, value: unknown): CompactPreview {
  const record = asRecord(value);
  const headline = text(record?.headline);
  const undoable = record?.undoable === true;
  if (!record) return { headline, undoable, rows: [] };
  const upload = asRecord(record.upload);
  const reference = asRecord(record.reference);
  const output = asRecord(record.output);
  const diff = asRecord(record.diff);
  const rows: Record<string, () => CompactRow[]> = {
    create_character: () =>
      rowsOf(
        ['Name', record.name],
        [
          'Spec version',
          record.spec_version === null ? 'no spec' : record.spec_version,
        ],
        ['Note', record.note],
      ),
    update_character_spec: () => [
      ...rowsOf(
        ['Character', record.character_name],
        ['Based on version', record.based_on],
        ['Latest version', record.latest],
        ['New version', record.new_version],
        ['Note', record.note],
      ),
      ...(diff?.unchanged === true
        ? [{ label: 'Changes', value: 'none' }]
        : [
            ...beforeAfter('Summary', diff?.summary),
            ...beforeAfter('Style notes', diff?.style_notes),
            ...sectionRows('Elements', diff?.elements),
            ...sectionRows('Palette', diff?.palette),
            ...sectionRows('Views', diff?.views),
          ]),
    ],
    decide_output: () =>
      rowsOf(
        ['Character', record.character_name],
        ['Output', output?.output_id],
        ['Current decision', decisionState(record.current_decision)],
        ['Resulting state', decisionState(record.resulting_state)],
        ['Latest spec version', record.latest_spec_version],
        ['Note', record.note],
      ),
    attach_reference: () =>
      rowsOf(
        ['Character', record.character_name],
        ['Upload', upload?.upload_id],
        ['Media type', upload?.media_type],
        ['Role', record.role],
        ['Note', record.note],
        [
          'Already attached as',
          Array.isArray(record.also_attached_as) &&
          record.also_attached_as.length
            ? record.also_attached_as.join(', ')
            : undefined,
        ],
        [
          'Active references',
          record.active_references === undefined
            ? undefined
            : `${display(record.active_references)} of ${display(record.max_active_references) ?? '?'}`,
        ],
      ),
    remove_reference: () =>
      rowsOf(
        ['Character', record.character_name],
        ['Reference', reference?.reference_id],
        ['Upload', reference?.upload_id],
        ['Role', reference?.role],
        ['Effect', record.effect],
      ),
  };
  return { headline, undoable, rows: rows[tool]?.() ?? [] };
}

/** What a compact tool's result says was written; undefined when it says nothing. */
export function compactSuccess(
  tool: string,
  result: unknown,
  preview: unknown,
): string | undefined {
  const record = asRecord(result);
  if (!record) return;
  const name = text(asRecord(preview)?.character_name);
  const character = name ?? text(record.character_id) ?? 'the character';
  const version = exact(record.version ?? record.spec_version);
  const replayed =
    record.replayed === true
      ? ' This confirmation had already been applied; nothing new was written.'
      : '';
  const output = text(record.output_id);
  const decision = text(record.decision);
  const reference = text(record.reference_id);
  const message: Record<string, string | undefined> = {
    create_character: `Created character ${text(record.name) ?? ''} (${text(record.character_id) ?? 'unknown id'})${version ? ` with spec version ${version}` : ' without a spec'}.`,
    update_character_spec: version
      ? `Saved spec version ${version} of ${character}${exact(record.based_on) ? `, based on version ${exact(record.based_on)}` : ''}.`
      : undefined,
    decide_output:
      output && decision
        ? decision === 'cleared'
          ? `Undid the decision on output ${output} (spec version ${version ?? 'unknown'}).`
          : `${decision === 'approved' ? 'Approved' : 'Rejected'} output ${output} against spec version ${version ?? 'unknown'}.`
        : undefined,
    attach_reference: reference
      ? `Attached ${text(record.role) ?? ''} reference ${reference} (upload ${text(record.upload_id) ?? 'unknown'}) to ${character}.`
      : undefined,
    remove_reference: reference
      ? `Removed reference ${reference} from ${character}. Its history is kept.`
      : undefined,
  };
  const said = message[tool];
  return said ? `${said.replace(/\s+/g, ' ')}${replayed}` : undefined;
}

export const CANCELLATION_REQUESTED =
  'Cancellation requested; the run is cancelled only when its status says so';

export type InvocationResult = {
  runId?: string;
  status?: string;
  inProgress: boolean;
  note?: string;
  pins: RunPins;
};

/** What a tool result says about a run, without calling anything a success. */
export function invocationOutcome(value: unknown): InvocationResult {
  const record = asRecord(value);
  return {
    runId: text(record?.run_id),
    status: text(record?.status),
    inProgress: record?.in_progress === true,
    note: text(record?.note),
    pins: runPins(record),
  };
}

/** A value as the user reads it: text as it is, numbers with their exact spelling. */
const shown = (value: unknown) =>
  typeof value === 'string' ? value : exact(value);

export type VariationsPreview = {
  parameter: string;
  kind: string;
  generated: boolean;
  derivation?: string;
  itemCount: string;
  items: { index: string; differs: { parameter: string; value: string }[] }[];
  shared: EffectiveValue[];
};

/** The per-item list of a `submit_variations` preview. */
export function asVariationsPreview(
  value: unknown,
): VariationsPreview | undefined {
  const record = asRecord(value);
  const sweep = asRecord(record?.sweep);
  const parameter = text(sweep?.parameter);
  if (!record || !sweep || !parameter || !Array.isArray(record.items)) return;
  return {
    parameter,
    kind: text(sweep.kind) ?? 'unknown',
    generated: sweep.generated === true,
    derivation: text(sweep.derivation),
    itemCount: exact(record.item_count) ?? String(record.items.length),
    items: record.items.flatMap((row) => {
      const item = asRecord(row);
      const differs = asRecord(item?.differs);
      if (!item || !differs) return [];
      return [
        {
          index: exact(item.index) ?? '?',
          differs: Object.entries(differs).map(([name, value]) => ({
            parameter: name,
            value: shown(value) ?? '(none)',
          })),
        },
      ];
    }),
    shared: Array.isArray(record.shared_values)
      ? record.shared_values.flatMap((row): EffectiveValue[] => {
          const item = asRecord(row);
          const name = text(item?.parameter);
          if (!item || !name) return [];
          return [
            {
              parameter: name,
              value: item.value,
              source: text(item.source) ?? 'unknown',
              profile: text(item.checkpoint_profile),
            },
          ];
        })
      : [],
  };
}

export type VariationsResult = {
  batchId?: string;
  state?: string;
  inProgress: boolean;
  note?: string;
  items: { index: string; runId?: string; status: string; error?: string }[];
};

/** What a `submit_variations` result says, without calling any run finished. */
export function asVariationsResult(value: unknown): VariationsResult {
  const record = asRecord(value);
  return {
    batchId: text(record?.batch_id),
    state: text(record?.state),
    inProgress: record?.in_progress === true,
    note: text(record?.note),
    items: Array.isArray(record?.items)
      ? record.items.flatMap((row) => {
          const item = asRecord(row);
          if (!item) return [];
          return [
            {
              index: exact(item.index) ?? '?',
              runId: text(item.run_id),
              status: text(item.status) ?? 'unknown',
              error: text(item.error),
            },
          ];
        })
      : [],
  };
}

export type RerunPreview = {
  sourceRunId: string;
  diff: {
    parameter: string;
    before: string;
    after: string;
    source?: string;
  }[];
  characterChange?: { before: string; after: string };
  carriedImages: { parameter: string; value: string }[];
};

/** The diff of a `rerun_with_changes` preview against its source run. */
export function asRerunPreview(value: unknown): RerunPreview | undefined {
  const record = asRecord(value);
  const source = asRecord(record?.source_run);
  const sourceRunId = text(source?.run_id);
  if (!record || !sourceRunId || !Array.isArray(record.diff)) return;
  const link = (shown: unknown) => {
    const pin = asCharacterPin(shown);
    return pin ? `${pin.id}, spec version ${pin.specVersion}` : '(none)';
  };
  const change = asRecord(record.character_change);
  return {
    sourceRunId,
    diff: record.diff.flatMap((row) => {
      const item = asRecord(row);
      const parameter = text(item?.parameter);
      if (!item || !parameter) return [];
      return [
        {
          parameter,
          before: shown(item.before) ?? '(not set)',
          after: shown(item.after) ?? '(not set)',
          source: text(item.source),
        },
      ];
    }),
    characterChange: change
      ? { before: link(change.before), after: link(change.after) }
      : undefined,
    carriedImages: Array.isArray(record.carried_image_inputs)
      ? record.carried_image_inputs.flatMap((row) => {
          const item = asRecord(row);
          const parameter = text(item?.parameter);
          return item && parameter
            ? [{ parameter, value: shown(item.value) ?? '' }]
            : [];
        })
      : [],
  };
}
