import {
  BindingFloat,
  type SubmitBatchRequest,
  type SubmitRunRequest,
} from '../../lib/api/client';
import type { components } from '../../lib/api/schema';
import {
  randomSeed,
  type Parameter,
  type Scalar,
  type Workflow,
} from '../generate/model';
import { viewLabel, type Spec, type View } from './spec';

export const packSource = 'pack:character-art';
export const packId = 'character-art';

type Schemas = components['schemas'];
export type Profile = Schemas['CheckpointProfileSummary'];
export type EffectiveValue = Schemas['WorkflowEffectiveValue'];
export type WorkflowSummary = Schemas['WorkflowSummary'];
export type Template = Schemas['Template'];

export const isPackWorkflow = (workflow: WorkflowSummary) =>
  workflow.source === packSource && workflow.available;

export type Layout = { value: string; label: string; description?: string };

/** Layouts are the presets the pack labels as such, shown by name and never as raw sizes. */
export function layoutOptions(workflow: Workflow): Layout[] {
  return Object.entries(workflow.preset_info ?? {})
    .filter(
      ([name, info]) =>
        info.kind === 'layout' && Object.hasOwn(workflow.presets, name),
    )
    .map(([value, info]) => ({
      value,
      label: info.label?.trim() || value,
      description: info.description ?? undefined,
    }));
}

/** A profile applies only when it lists the exact checkpoint name. Nothing is guessed. */
export function matchingProfiles(
  workflow: Workflow,
  checkpoint: string,
): Profile[] {
  if (!checkpoint) return [];
  return (workflow.checkpoint_profiles ?? []).filter((profile) =>
    profile.checkpoints.includes(checkpoint),
  );
}

export const templateIdFor = (workflowId: string) =>
  workflowId === 'character-turnaround' ? 'turnaround' : 'concept-art';

export function findTemplate(
  templates: readonly Template[],
  workflowId: string,
): Template | undefined {
  const id = templateIdFor(workflowId);
  return templates.find(
    (template) => template.pack_id === packId && template.id === id,
  );
}

const phrase = (text: string) => text.trim().replace(/[.\s]+$/, '');
const sentence = (prefix: string, items: string[]) =>
  items.length ? `${prefix}${items.join(', ')}.` : '';

/** Template variables from one spec version. Only variables the template declares are sent. */
export function promptVariables(
  spec: Spec,
  view: View | '',
  template: Template,
): Record<string, string> {
  const elements = spec.elements ?? [];
  const described = (requirement: string) =>
    elements
      .filter((element) => element.requirement === requirement)
      .map((element) => phrase(element.description));
  const mandatory = described('mandatory');
  const flexible = described('flexible');
  const palette = (spec.palette ?? []).map((entry) =>
    [entry.name, entry.hex].filter(Boolean).join(' '),
  );
  const all: Record<string, string> = {
    subject: phrase(spec.summary),
    mandatory: sentence('', mandatory),
    flexible: sentence('Optional details: ', flexible),
    palette: sentence('Palette: ', palette),
    detail: [...mandatory, ...flexible].join(', '),
  };
  if (view) all.view = `${viewLabel(view).toLowerCase()} view`;
  const declared = new Set(template.variables.map(({ name }) => name));
  return Object.fromEntries(
    Object.entries(all).filter(([name]) => declared.has(name)),
  );
}

export const tidyPrompt = (text: string) => text.replace(/ {2,}/g, ' ').trim();

/** A long digest is shortened in a table cell; the full revision is shown beside the review. */
const shortRevision = (revision: string) =>
  revision.length > 24 ? `${revision.slice(0, 19)}…` : revision;

export type SourceContext = {
  /** The real origin of a value the user did not type, such as a seed the browser drew. */
  origin?: string;
  profileRevision?: string | null;
};

export function sourceLabel(
  value: EffectiveValue,
  workflow: Workflow,
  preset: string,
  { origin, profileRevision }: SourceContext = {},
) {
  switch (value.source) {
    case 'default':
      return 'Workflow default';
    case 'checkpoint_profile': {
      const profile = workflow.checkpoint_profiles?.find(
        ({ id }) => id === value.checkpoint_profile,
      );
      return `Checkpoint profile “${profile?.label ?? value.checkpoint_profile ?? 'unknown'}” (${value.checkpoint_profile ?? 'unknown'}${profileRevision ? `, revision ${shortRevision(profileRevision)}` : ''})`;
    }
    case 'preset': {
      const label = workflow.preset_info?.[preset]?.label ?? preset;
      return `Layout “${label}”`;
    }
    case 'user':
      return origin ?? 'Your choice';
  }
}

export type GuidedChoices = {
  workflow: Workflow;
  preset: string;
  parameters: Record<string, Scalar>;
  profile?: Profile;
  characterId: string;
  specVersion: number;
};

export function buildRunBody({
  workflow,
  preset,
  parameters,
  profile,
  characterId,
  specVersion,
}: GuidedChoices): Readonly<SubmitRunRequest> {
  return Object.freeze({
    workflow: workflow.id,
    workflow_revision: workflow.revision,
    ...(preset ? { preset } : {}),
    parameters: Object.freeze({ ...parameters }),
    ...(profile
      ? {
          checkpoint_profile: profile.id,
          checkpoint_profile_revision: profile.revision,
        }
      : {}),
    character: { id: characterId, spec_version: specVersion },
  });
}

export type VariationSource = {
  workflow: string;
  workflowRevision: string;
  preset?: string;
  /** Explicit values shared by every item; the seed is swept instead. */
  parameters: Record<string, Scalar>;
  seedParameter: Parameter & { name: string };
  /** One line saying where the values came from. */
  origin: string;
  /** Where each shared value came from, by parameter name. */
  sources: Record<string, string>;
  /** Said for a parameter that has no entry in `sources`. */
  unrecordedSource: string;
  /** What the seed column is: the browser draws every seed. */
  seedSource: string;
  layout?: string;
  /** The character spec version the variations are linked to. */
  character?: { id: string; specVersion: number };
  profile?: { id: string; label: string; revision: string; unused?: boolean };
  /** A run records its effective values, not the layout or profile that set them. */
  recordedOnly?: boolean;
};

export const seedSource = 'Drawn in your browser';

export const seedParameterOf = (workflow: Workflow) => {
  const entry = Object.entries(workflow.parameters).find(
    ([, parameter]) => parameter.kind === 'seed',
  );
  return entry && { ...entry[1], name: entry[0] };
};

/**
 * The reviewed profile values also become explicit values, which the preview
 * then shows item by item, and the batch carries the profile link as well.
 */
export function variationSourceFromReview(
  workflow: Workflow,
  preset: string,
  effective: readonly EffectiveValue[],
  origin: string,
  context: {
    profileRevision?: string | null;
    /** The profile the review selected, even when none of its values end up used. */
    profileId?: string | null;
    origins?: Readonly<Record<string, string>>;
    character?: VariationSource['character'];
  } = {},
): VariationSource | undefined {
  const seedParameter = seedParameterOf(workflow);
  if (!seedParameter) return undefined;
  const parameters: Record<string, Scalar> = {};
  const sources: Record<string, string> = {};
  let profile: VariationSource['profile'];
  for (const entry of effective) {
    const { parameter, source, value } = entry;
    if (parameter === seedParameter.name) continue;
    sources[parameter] = sourceLabel(entry, workflow, preset, {
      origin: context.origins?.[parameter],
      profileRevision: context.profileRevision,
    });
    if (source === 'user' || source === 'checkpoint_profile')
      parameters[parameter] = value as Scalar;
    if (source === 'checkpoint_profile' && entry.checkpoint_profile) {
      const found = workflow.checkpoint_profiles?.find(
        ({ id }) => id === entry.checkpoint_profile,
      );
      profile = {
        id: entry.checkpoint_profile,
        label: found?.label ?? entry.checkpoint_profile,
        revision: context.profileRevision ?? 'unknown',
      };
    }
  }
  if (!profile && context.profileId)
    profile = {
      id: context.profileId,
      label:
        workflow.checkpoint_profiles?.find(({ id }) => id === context.profileId)
          ?.label ?? context.profileId,
      revision: context.profileRevision ?? 'unknown',
      unused: true,
    };
  return {
    workflow: workflow.id,
    workflowRevision: workflow.revision,
    ...(preset ? { preset } : {}),
    parameters,
    seedParameter,
    origin,
    sources,
    unrecordedSource: 'Workflow default',
    seedSource,
    ...(preset
      ? { layout: workflow.preset_info?.[preset]?.label?.trim() || preset }
      : {}),
    ...(context.character ? { character: context.character } : {}),
    ...(profile ? { profile } : {}),
  };
}

export type VaryResult =
  { ok: true; source: VariationSource } | { ok: false; reason: string };

/** Pin a variation to the run's recorded revision, or refuse it. Never rebuilt from current data. */
export function variationSourceFromRun(
  run: {
    id: string;
    workflow_id: string;
    workflow_revision?: string | null;
    parameters: unknown;
    character?: { id: string; spec_version: number } | null;
  },
  workflow: Workflow,
): VaryResult {
  if (!run.workflow_revision)
    return {
      ok: false,
      reason: `Run ${run.id} recorded no workflow revision, so a variation cannot be pinned to it.`,
    };
  if (run.workflow_revision !== workflow.revision)
    return {
      ok: false,
      reason: `The workflow “${workflow.id}” has changed since run ${run.id} (recorded revision ${run.workflow_revision}, current ${workflow.revision}). Nothing was prefilled; open the run to review what it used.`,
    };
  const seedParameter = seedParameterOf(workflow);
  if (!seedParameter)
    return { ok: false, reason: 'This workflow has no seed to vary.' };
  const recorded = run.parameters;
  if (!recorded || typeof recorded !== 'object' || Array.isArray(recorded))
    return {
      ok: false,
      reason: `Run ${run.id} has no recorded parameters to vary.`,
    };
  const parameters: Record<string, Scalar> = {};
  for (const [name, value] of Object.entries(recorded)) {
    if (name === seedParameter.name) continue;
    if (
      typeof value === 'string' ||
      typeof value === 'boolean' ||
      typeof value === 'number' ||
      typeof value === 'bigint' ||
      value instanceof BindingFloat
    )
      parameters[name] = value;
    else
      return {
        ok: false,
        reason: `Run ${run.id} recorded a value for “${name}” that cannot be sent again exactly.`,
      };
  }
  return {
    ok: true,
    source: {
      workflow: workflow.id,
      workflowRevision: workflow.revision,
      parameters,
      seedParameter,
      origin: `Run ${run.id}, workflow revision ${run.workflow_revision}`,
      sources: Object.fromEntries(
        Object.keys(parameters).map((name) => [
          name,
          `Recorded by run ${run.id}`,
        ]),
      ),
      unrecordedSource: 'Workflow default (not recorded by the run)',
      seedSource,
      ...(run.character
        ? {
            character: {
              id: run.character.id,
              specVersion: run.character.spec_version,
            },
          }
        : {}),
      recordedOnly: true,
    },
  };
}

/** Distinct seeds drawn in the browser, because the server never generates seeds. */
export function drawSeeds(
  parameter: Parameter,
  count: number,
  draw: (parameter: Parameter) => ReturnType<typeof randomSeed> = randomSeed,
): (number | bigint)[] {
  const seeds = new Map<string, number | bigint>();
  for (let attempts = 0; seeds.size < count; attempts++) {
    if (attempts > count * 20)
      throw new RangeError('This seed range has too few distinct seeds.');
    const seed = draw(parameter);
    if (seed === undefined) throw new RangeError('No valid seed is available.');
    seeds.set(String(seed), seed);
  }
  return [...seeds.values()];
}

export function buildBatchBody(
  source: VariationSource,
  seeds: readonly (number | bigint)[],
): Readonly<SubmitBatchRequest> {
  return Object.freeze({
    workflow: source.workflow,
    workflow_revision: source.workflowRevision,
    ...(source.preset ? { preset: source.preset } : {}),
    parameters: Object.freeze({ ...source.parameters }),
    sweep: {
      seeds: { parameter: source.seedParameter.name, values: [...seeds] },
    },
    max_items: seeds.length,
    ...(source.character
      ? {
          character: {
            id: source.character.id,
            spec_version: source.character.specVersion,
          },
        }
      : {}),
    ...(source.profile && source.profile.revision !== 'unknown'
      ? {
          checkpoint_profile: source.profile.id,
          checkpoint_profile_revision: source.profile.revision,
        }
      : {}),
  });
}
