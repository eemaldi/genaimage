import { buildProposalGenerateUrl } from '../../routes/generate/share';
import { formatExactJson } from '../api/client';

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

export type RunPins = {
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

/** The wording of a confirmation card, by the tool it confirms. */
export function toolCopy(tool: string) {
  if (tool === 'cancel_run')
    return {
      eyebrow: 'Cancellation confirmation',
      title: 'Cancel run',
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
    };
  return {
    eyebrow: 'Run confirmation',
    title: tool,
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
  };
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
