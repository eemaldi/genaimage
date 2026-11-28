import type { components } from '../../lib/api/schema';
import type { Workflow } from '../generate/model';

type Schemas = components['schemas'];

export function workflowFixture(extra: Partial<Workflow> = {}): Workflow {
  return {
    id: 'character-portrait',
    title: 'Character portrait',
    version: '1.0.0',
    workflow: 'api-workflow.json',
    schema_version: 2,
    revision: 'rev-1',
    checkpoint_parameter: 'checkpoint',
    checkpoint_profiles: [
      {
        id: 'sdxl-base',
        label: 'SDXL base 1.0',
        checkpoints: ['sd_xl_base_1.0.safetensors'],
        revision: 'sha256:p1',
        note: 'Settings for SDXL base.',
        values: { steps: 30, cfg: 7 },
      },
    ],
    outputs: [{ node: '9', kind: 'image' }] as Workflow['outputs'],
    parameters: {
      checkpoint: {
        kind: 'string',
        required: true,
        input: 'ckpt_name',
        node: '4',
      },
      prompt: { kind: 'string', required: true, input: 'text', node: '6' },
      negative_prompt: {
        kind: 'string',
        required: false,
        default: 'photograph',
        input: 'text',
        node: '7',
      },
      width: {
        kind: 'integer',
        required: false,
        default: 832,
        advanced: true,
        input: 'width',
        node: '5',
      },
      height: {
        kind: 'integer',
        required: false,
        default: 1248,
        advanced: true,
        input: 'height',
        node: '5',
      },
      seed: {
        kind: 'seed',
        required: false,
        default: 42,
        advanced: true,
        input: 'seed',
        node: '3',
      },
      steps: {
        kind: 'integer',
        required: false,
        default: 28,
        advanced: true,
        input: 'steps',
        node: '3',
      },
      cfg: {
        kind: 'number',
        required: false,
        default: 7,
        advanced: true,
        input: 'cfg',
        node: '3',
      },
    } as unknown as Workflow['parameters'],
    presets: {
      'portrait-2x3': { width: 832, height: 1248 },
      square: { width: 1024, height: 1024 },
      draft: { steps: 10 },
    },
    preset_info: {
      'portrait-2x3': {
        label: 'Portrait 2:3',
        description: 'Tall canvas.',
        kind: 'layout',
      },
      square: {
        label: 'Square 1:1',
        description: 'Square canvas.',
        kind: 'layout',
      },
      draft: { label: 'Draft', kind: 'quality' },
    },
    ...extra,
  };
}

export const checkpointsFixture = (): Schemas['CheckpointsResponse'] => ({
  checkpoints: ['sd_xl_base_1.0.safetensors', 'my-merge.safetensors'],
  locations: [],
  refresh_note: 'Refresh ComfyUI after adding files.',
  profiles: {
    'sd_xl_base_1.0.safetensors': [
      {
        id: 'sdxl-base',
        label: 'SDXL base 1.0',
        pack: 'character-art',
        revision: 'sha256:p1',
      },
    ],
    'my-merge.safetensors': [],
  },
});

export const specFixture = (): Schemas['CharacterSpec'] => ({
  summary: 'A river pilot',
  elements: [
    {
      id: 'cloak',
      category: 'clothing',
      description: 'Crimson hooded cloak',
      requirement: 'mandatory',
    },
    {
      id: 'lantern',
      category: 'equipment',
      description: 'Brass lantern',
      requirement: 'flexible',
    },
  ],
  palette: [{ name: 'crimson', hex: '#aa0000', role: 'primary' }],
  views: ['front', 'three_quarter'],
});

export const versionFixture = (
  version: number,
  extra: Partial<Schemas['SpecVersionResponse']> = {},
): Schemas['SpecVersionResponse'] => ({
  character_id: 'char-1',
  version,
  created_at: '2026-11-28T10:00:00Z',
  based_on: version > 1 ? version - 1 : null,
  note: null,
  spec: specFixture(),
  ...extra,
});

export const characterFixture = (
  extra: Partial<Schemas['CharacterResponse']> = {},
): Schemas['CharacterResponse'] => ({
  id: 'char-1',
  name: 'Mira',
  created_at: '2026-11-28T09:00:00Z',
  latest_spec_version: 1,
  ...extra,
});

export const outputFixture = (
  id = 'run-1:0',
  extra: Partial<Schemas['OutputResponse']> = {},
): Schemas['OutputResponse'] => ({
  id,
  run_id: id.split(':')[0],
  node_id: '9',
  kind: 'image',
  content_type: 'image/png',
  byte_size: 1024,
  sha256: 'b'.repeat(64),
  source_filename: 'out.png',
  created_at: '2026-11-28T10:05:00Z',
  tags: [],
  workflow_id: 'character-portrait',
  ...extra,
});

export const decisionFixture = (
  extra: Partial<Schemas['DecisionResponse']> = {},
): Schemas['DecisionResponse'] => ({
  id: 'dec-1',
  character_id: 'char-1',
  output_id: 'run-1:0',
  spec_version: 1,
  decision: 'approved',
  note: null,
  decided_at: '2026-11-28T10:06:00Z',
  ...extra,
});

export const problemResponse = (
  status: number,
  type: string,
  extra: Record<string, unknown> = {},
) => ({
  status,
  type: `urn:genaimage:problem:${type}`,
  title: type,
  detail: `${type} detail.`,
  recovery: 'Recover.',
  ...extra,
});
