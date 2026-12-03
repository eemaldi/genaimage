import { expect, test } from 'vitest';
import { BindingFloat, stringifyBindingJson } from '../../lib/api/client';
import type { Workflow } from '../generate/model';
import {
  buildBatchBody,
  buildRunBody,
  drawSeeds,
  findTemplate,
  layoutOptions,
  matchingProfiles,
  promptVariables,
  sourceLabel,
  variationSourceFromReview,
  variationSourceFromRun,
  type Template,
} from './guided';
import { workflowFixture } from './fixtures';

const workflow: Workflow = workflowFixture();

test('lists layouts by label and never offers a preset that is not a layout', () => {
  expect(
    layoutOptions(workflow).map(({ value, label }) => [value, label]),
  ).toEqual([
    ['portrait-2x3', 'Portrait 2:3'],
    ['square', 'Square 1:1'],
  ]);
});

test('matches a profile only on the exact checkpoint name', () => {
  expect(matchingProfiles(workflow, 'sd_xl_base_1.0.safetensors')).toHaveLength(
    1,
  );
  expect(matchingProfiles(workflow, 'sd_xl_base_1.0.SAFETENSORS')).toEqual([]);
  expect(matchingProfiles(workflow, 'my-sdxl-merge.safetensors')).toEqual([]);
  expect(matchingProfiles(workflow, '')).toEqual([]);
});

const template: Template = {
  ref: 'pack:character-art:templates/concept-art.toml',
  id: 'concept-art',
  pack_id: 'character-art',
  scope: 'pack',
  sha256: 'a'.repeat(64),
  title: 'Concept art',
  text: '',
  variables: ['subject', 'mandatory', 'flexible', 'palette', 'view'].map(
    (name) => ({ name, required: false }),
  ),
};

test('builds prompt variables from the spec and sends only declared ones', () => {
  const variables = promptVariables(
    {
      summary: 'A river pilot.',
      elements: [
        {
          id: 'a',
          category: 'clothing',
          description: 'Crimson hood.',
          requirement: 'mandatory',
        },
        {
          id: 'b',
          category: 'equipment',
          description: 'Brass lantern',
          requirement: 'flexible',
        },
        {
          id: 'c',
          category: 'other',
          description: 'Ignored',
          requirement: 'unspecified',
        },
      ],
      palette: [{ name: 'crimson', hex: '#aa0000' }, { name: 'bone' }],
      views: ['three_quarter'],
    },
    'three_quarter',
    template,
  );
  expect(variables).toEqual({
    subject: 'A river pilot',
    mandatory: 'Crimson hood.',
    flexible: 'Optional details: Brass lantern.',
    palette: 'Palette: crimson #aa0000, bone.',
    view: 'three-quarter view',
  });
  expect(findTemplate([template], 'character-portrait')).toBe(template);
  expect(findTemplate([template], 'character-turnaround')).toBeUndefined();
});

test('the run body pins the revision, profile revision and character version', () => {
  const profile = workflow.checkpoint_profiles![0];
  const body = buildRunBody({
    workflow,
    preset: 'portrait-2x3',
    parameters: {
      checkpoint: 'sd_xl_base_1.0.safetensors',
      seed: 18446744073709551615n,
      cfg: new BindingFloat(7),
    },
    profile,
    characterId: 'char-1',
    specVersion: 3,
  });
  expect(stringifyBindingJson(body)).toBe(
    '{"workflow":"character-portrait","workflow_revision":"rev-1","preset":"portrait-2x3","parameters":{"checkpoint":"sd_xl_base_1.0.safetensors","seed":18446744073709551615,"cfg":7.0},"checkpoint_profile":"sdxl-base","checkpoint_profile_revision":"sha256:p1","character":{"id":"char-1","spec_version":3}}',
  );
});

test('labels where each effective value came from', () => {
  expect(
    sourceLabel(
      {
        parameter: 'steps',
        value: 30,
        source: 'checkpoint_profile',
        checkpoint_profile: 'sdxl-base',
      },
      workflow,
      '',
    ),
  ).toBe('Checkpoint profile “SDXL base 1.0” (sdxl-base)');
  expect(
    sourceLabel(
      { parameter: 'width', value: 832, source: 'preset' },
      workflow,
      'portrait-2x3',
    ),
  ).toBe('Layout “Portrait 2:3”');
  expect(
    sourceLabel({ parameter: 'x', value: 1, source: 'default' }, workflow, ''),
  ).toBe('Workflow default');
});

test('profile values become explicit shared values for a batch, without the seed', () => {
  const source = variationSourceFromReview(
    workflow,
    'portrait-2x3',
    [
      { parameter: 'seed', value: 1, source: 'user' },
      {
        parameter: 'steps',
        value: 30,
        source: 'checkpoint_profile',
        checkpoint_profile: 'sdxl-base',
      },
      {
        parameter: 'cfg',
        value: new BindingFloat(7),
        source: 'checkpoint_profile',
        checkpoint_profile: 'sdxl-base',
      },
      { parameter: 'width', value: 832, source: 'preset' },
      { parameter: 'prompt', value: 'x', source: 'user' },
    ],
    'This review',
  )!;
  expect(Object.keys(source.parameters)).toEqual(['steps', 'cfg', 'prompt']);
  const body = buildBatchBody(source, [1n << 63n, 2]);
  expect(stringifyBindingJson(body)).toBe(
    '{"workflow":"character-portrait","workflow_revision":"rev-1","preset":"portrait-2x3","parameters":{"steps":30,"cfg":7.0,"prompt":"x"},"sweep":{"seeds":{"parameter":"seed","values":[9223372036854775808,2]}},"max_items":2}',
  );
});

test('a reviewed batch carries the character and checkpoint profile links', () => {
  const source = variationSourceFromReview(
    workflow,
    'portrait-2x3',
    [
      { parameter: 'seed', value: 1, source: 'user' },
      {
        parameter: 'steps',
        value: 30,
        source: 'checkpoint_profile',
        checkpoint_profile: 'sdxl-base',
      },
    ],
    'This review',
    {
      profileRevision: 'sha256:abc',
      character: { id: 'char-1', specVersion: 3 },
    },
  )!;
  expect(stringifyBindingJson(buildBatchBody(source, [7]))).toBe(
    '{"workflow":"character-portrait","workflow_revision":"rev-1","preset":"portrait-2x3","parameters":{"steps":30},"sweep":{"seeds":{"parameter":"seed","values":[7]}},"max_items":1,"character":{"id":"char-1","spec_version":3},"checkpoint_profile":"sdxl-base","checkpoint_profile_revision":"sha256:abc"}',
  );
});

test('a variation is pinned to the run revision or refused', () => {
  const run = {
    id: 'run-1',
    workflow_id: 'character-portrait',
    workflow_revision: 'rev-1',
    parameters: { seed: 5, cfg: new BindingFloat(7), prompt: 'p' },
  };
  const ok = variationSourceFromRun(run, workflow);
  expect(ok.ok && Object.keys(ok.source.parameters)).toEqual(['cfg', 'prompt']);
  const changed = variationSourceFromRun(
    { ...run, workflow_revision: 'rev-0' },
    workflow,
  );
  expect(changed).toMatchObject({ ok: false });
  expect(!changed.ok && changed.reason).toContain('has changed');
  expect(
    variationSourceFromRun({ ...run, workflow_revision: null }, workflow).ok,
  ).toBe(false);
  expect(
    variationSourceFromRun({ ...run, parameters: { a: { b: 1 } } }, workflow)
      .ok,
  ).toBe(false);
});

test('draws distinct seeds and gives up on a range that is too small', () => {
  const values = [1, 1, 2, 3];
  expect(drawSeeds(workflow.parameters.seed, 3, () => values.shift())).toEqual([
    1, 2, 3,
  ]);
  expect(() => drawSeeds(workflow.parameters.seed, 2, () => 1)).toThrow(
    RangeError,
  );
});

test('a selected profile is still shown when every value was overridden', () => {
  const source = variationSourceFromReview(
    workflow,
    '',
    [{ parameter: 'steps', value: 12, source: 'user' }],
    'Reviewed',
    { profileId: 'sdxl-base', profileRevision: 'sha256:p1' },
  );
  expect(source?.profile).toEqual({
    id: 'sdxl-base',
    label: 'SDXL base 1.0',
    revision: 'sha256:p1',
    unused: true,
  });
});
