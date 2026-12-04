import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { createApiClient } from '../../lib/api/client';
import {
  checkpointsFixture,
  versionFixture,
  workflowFixture,
} from './fixtures';
import GuidedForm from './GuidedForm.svelte';
import type { Template } from './guided';
import { createFakeServer, problemResponseBody } from './http';

const hoisted = vi.hoisted(() => ({ client: undefined as unknown }));
vi.mock('../../lib/api/client', async (original) => {
  const module = await original<typeof import('../../lib/api/client')>();
  return {
    ...module,
    get api() {
      return hoisted.client;
    },
  };
});
vi.mock('../generate/model', async (original) => ({
  ...(await original<typeof import('../generate/model')>()),
  randomSeed: () => 18446744073709551615n,
}));

const server = createFakeServer();
hoisted.client = createApiClient(server.fetcher);
const template: Template = {
  ref: 'pack:character-art:templates/concept-art.toml',
  id: 'concept-art',
  pack_id: 'character-art',
  scope: 'pack',
  sha256: 'a'.repeat(64),
  title: 'Painterly concept art',
  text: '',
  variables: ['subject', 'mandatory', 'flexible', 'palette', 'view'].map(
    (name) => ({
      name,
      required: false,
    }),
  ),
};
const summaries = [
  {
    id: 'character-portrait',
    name: 'Character portrait',
    available: true,
    source: 'pack:character-art',
    revision: 'rev-1',
    version: '1.0.0',
    unavailable_reason: null,
  },
];
const workflowText = () =>
  JSON.stringify(workflowFixture()).replace(
    '"default":7,"input":"cfg"',
    '"default":7.0,"input":"cfg"',
  );
const validation = `{"revision":"rev-1","valid":true,"parameter_errors":[],"node_check":{"status":"available","missing_classes":[]},"checkpoint_profile_revision":"sha256:p1","effective_values":[
  {"parameter":"checkpoint","value":"sd_xl_base_1.0.safetensors","source":"user"},
  {"parameter":"prompt","value":"Painterly study","source":"user"},
  {"parameter":"seed","value":18446744073709551615,"source":"user"},
  {"parameter":"steps","value":30,"source":"checkpoint_profile","checkpoint_profile":"sdxl-base"},
  {"parameter":"cfg","value":7.0,"source":"checkpoint_profile","checkpoint_profile":"sdxl-base"},
  {"parameter":"width","value":832,"source":"preset"},
  {"parameter":"height","value":1248,"source":"preset"},
  {"parameter":"negative_prompt","value":"photograph","source":"default"}],
  "inherited_inputs":[{"parameter":"filename_prefix","node":"9","input":"filename_prefix","source":{"kind":"literal","json":"\\"art\\""}}]}`;
const run = {
  id: 'run-9',
  status: 'queued',
  workflow_id: 'character-portrait',
  workflow_version: '1.0.0',
  workflow_sha256: 'x',
  created_at: '2026-11-28T10:00:00Z',
  updated_at: '2026-11-28T10:00:00Z',
  prompt_id: 'p',
  parameters: {},
};
const onRun = vi.fn();
const onVariations = vi.fn();

beforeEach(() => {
  sessionStorage.clear();
  server.on('GET', '/api/v1/workflows/character-portrait', workflowText());
  server.on('POST', '/api/v1/templates/render', {
    ref: template.ref,
    sha256: template.sha256,
    text: 'Painterly study of a river pilot.  Crimson hooded cloak.',
  });
  server.on(
    'POST',
    '/api/v1/workflows/character-portrait/validate',
    validation,
  );
  server.on(
    'POST',
    '/api/v1/runs',
    () =>
      new Response(JSON.stringify(run), {
        status: 201,
        headers: { 'Content-Type': 'application/json' },
      }),
  );
});
afterEach(() => {
  cleanup();
  server.reset();
  vi.clearAllMocks();
});

const show = (references: never[] = []) =>
  render(GuidedForm, {
    characterId: 'char-1',
    specVersion: versionFixture(3),
    workflows: summaries as never,
    templates: [template],
    checkpoints: checkpointsFixture(),
    references,
    onRun,
    onVariations,
  });
const loaded = async () => screen.findByLabelText('Layout');

test('builds the prompt from the spec through the template render API', async () => {
  show();
  await loaded();
  const prompt = (await screen.findByLabelText(
    'Prompt',
  )) as HTMLTextAreaElement;
  await waitFor(() =>
    expect(prompt.value).toBe(
      'Painterly study of a river pilot. Crimson hooded cloak.',
    ),
  );
  const [render] = server.callsTo('POST', '/api/v1/templates/render');
  expect(JSON.parse(render.body!)).toEqual({
    ref: template.ref,
    sha256: template.sha256,
    variables: {
      subject: 'A river pilot',
      mandatory: 'Crimson hooded cloak.',
      flexible: 'Optional details: Brass lantern.',
      palette: 'Palette: crimson #aa0000.',
      view: 'front view',
    },
  });
});

test('offers layouts by label and keeps advanced settings collapsed', async () => {
  show();
  const layout = (await loaded()) as HTMLSelectElement;
  expect([...layout.options].map((option) => option.text)).toEqual([
    'Portrait 2:3',
    'Square 1:1',
  ]);
  expect(screen.queryByLabelText(/width/i)).toBeNull();
  const details = screen.getByText(/^Advanced settings/).closest('details')!;
  expect(details.open).toBe(false);
});

test('keeps layout, view and the profile details behind disclosures', async () => {
  const user = userEvent.setup();
  show();
  const layout = await loaded();
  const more = layout.closest('details')!;
  expect(more.open).toBe(false);
  expect(more.querySelector('summary')?.textContent).toMatch(
    /^Layout and view/,
  );
  await user.selectOptions(
    screen.getByLabelText('Checkpoint'),
    'sd_xl_base_1.0.safetensors',
  );
  const sets = screen.getByText(/Sets steps 30, cfg 7/).closest('details')!;
  expect(sets.open).toBe(false);
  expect(sets.querySelector('summary')?.textContent).toMatch(/What .* sets/);
  const primary = screen.getByLabelText('Prompt');
  expect(primary.closest('details')).toBeNull();
});

test('offers a profile only for an exact checkpoint match', async () => {
  const user = userEvent.setup();
  show();
  await loaded();
  await user.selectOptions(
    screen.getByLabelText('Checkpoint'),
    'sd_xl_base_1.0.safetensors',
  );
  const profile = screen.getByLabelText(
    'Checkpoint profile',
  ) as HTMLSelectElement;
  expect(profile.value).toBe('sdxl-base');
  expect(screen.getByText(/Sets steps 30, cfg 7/)).toBeTruthy();
  await user.selectOptions(
    screen.getByLabelText('Checkpoint'),
    'my-merge.safetensors',
  );
  expect(screen.queryByLabelText('Checkpoint profile')).toBeNull();
  expect(screen.getByText(/No profile for this checkpoint/)).toBeTruthy();
});

test('reviews every value with its source, then submits the pinned request once', async () => {
  const user = userEvent.setup();
  show();
  await loaded();
  await user.selectOptions(
    screen.getByLabelText('Checkpoint'),
    'sd_xl_base_1.0.safetensors',
  );
  await user.click(
    screen.getByRole('button', { name: 'Review what will be submitted' }),
  );
  const review = await screen.findByRole('region', {
    name: 'Review before submitting',
  });
  const [validate] = server.callsTo(
    'POST',
    '/api/v1/workflows/character-portrait/validate',
  );
  expect(validate.body).toContain('"workflow_revision":"rev-1"');
  expect(validate.body).toContain('"preset":"portrait-2x3"');
  expect(validate.body).toContain(
    '"checkpoint_profile":"sdxl-base","checkpoint_profile_revision":"sha256:p1"',
  );
  expect(validate.body).toContain('"seed":18446744073709551615');
  const rows = within(review)
    .getAllByRole('row')
    .map((row) => row.textContent);
  expect(rows).toContain(
    'cfg7.0Checkpoint profile “SDXL base 1.0” (sdxl-base, revision sha256:p1)',
  );
  expect(rows).toContain('seed18446744073709551615Drawn in your browser');
  expect(
    rows.some(
      (row) =>
        row?.startsWith('prompt') &&
        row.endsWith(
          'Built from spec version 3 with the “Painterly concept art” template',
        ),
    ),
  ).toBe(true);
  expect(rows).toContain('width832Layout “Portrait 2:3”');
  expect(rows).toContain('negative_promptphotographWorkflow default');
  expect(within(review).getByText(/filename_prefix: node 9/)).toBeTruthy();

  await user.click(
    within(review).getByRole('button', { name: 'Generate one image' }),
  );
  await waitFor(() => expect(onRun).toHaveBeenCalledTimes(1));
  const [post] = server.callsTo('POST', '/api/v1/runs');
  expect(post.headers.get('Idempotency-Key')).toMatch(/^[0-9a-f-]{36}$/);
  expect(post.body).toBe(
    '{"workflow":"character-portrait","workflow_revision":"rev-1","preset":"portrait-2x3","parameters":{"checkpoint":"sd_xl_base_1.0.safetensors","prompt":"Painterly study of a river pilot. Crimson hooded cloak.","seed":18446744073709551615},"checkpoint_profile":"sdxl-base","checkpoint_profile_revision":"sha256:p1","character":{"id":"char-1","spec_version":3}}',
  );
  expect(
    (
      within(review).getByRole('button', {
        name: 'Submitted',
      }) as HTMLButtonElement
    ).disabled,
  ).toBe(true);
  expect(sessionStorage.length).toBe(0);
});

test('a changed prompt invalidates the review and needs a new one', async () => {
  const user = userEvent.setup();
  show();
  await loaded();
  await user.selectOptions(
    screen.getByLabelText('Checkpoint'),
    'my-merge.safetensors',
  );
  await user.click(
    screen.getByRole('button', { name: 'Review what will be submitted' }),
  );
  await screen.findByRole('region', { name: 'Review before submitting' });
  await user.type(screen.getByLabelText('Prompt'), ' extra');
  await waitFor(() =>
    expect(
      screen.queryByRole('region', { name: 'Review before submitting' }),
    ).toBeNull(),
  );
  expect(server.callsTo('POST', '/api/v1/runs')).toHaveLength(0);
});

test('needs a checkpoint and never guesses one', async () => {
  const user = userEvent.setup();
  show();
  await loaded();
  await user.click(
    screen.getByRole('button', { name: 'Review what will be submitted' }),
  );
  expect(
    await screen.findByText('Choose an installed checkpoint.'),
  ).toBeTruthy();
  expect(
    server.callsTo('POST', '/api/v1/workflows/character-portrait/validate'),
  ).toHaveLength(0);
});

test('keeps the key and body after an unknown outcome and retries identically', async () => {
  const user = userEvent.setup();
  let attempts = 0;
  server.on('POST', '/api/v1/runs', () => {
    if (++attempts === 1) throw new TypeError('network down');
    return new Response(JSON.stringify(run), {
      status: 200,
      headers: { 'Content-Type': 'application/json' },
    });
  });
  show();
  await loaded();
  await user.selectOptions(
    screen.getByLabelText('Checkpoint'),
    'sd_xl_base_1.0.safetensors',
  );
  await user.click(
    screen.getByRole('button', { name: 'Review what will be submitted' }),
  );
  await user.click(
    await screen.findByRole('button', { name: 'Generate one image' }),
  );
  await user.click(
    await screen.findByRole('button', { name: 'Retry the same request' }),
  );
  await waitFor(() => expect(onRun).toHaveBeenCalledTimes(1));
  const [first, second] = server.callsTo('POST', '/api/v1/runs');
  expect(second.headers.get('Idempotency-Key')).toBe(
    first.headers.get('Idempotency-Key'),
  );
  expect(second.body).toBe(first.body);
});

test('a reload offers the unsettled request again with the same key', async () => {
  const user = userEvent.setup();
  server.on('POST', '/api/v1/runs', () => {
    throw new TypeError('network down');
  });
  const first = show();
  await loaded();
  await user.selectOptions(
    screen.getByLabelText('Checkpoint'),
    'sd_xl_base_1.0.safetensors',
  );
  await user.click(
    screen.getByRole('button', { name: 'Review what will be submitted' }),
  );
  await user.click(
    await screen.findByRole('button', { name: 'Generate one image' }),
  );
  await screen.findByRole('button', { name: 'Retry the same request' });
  const [sent] = server.callsTo('POST', '/api/v1/runs');
  first.unmount();
  server.on(
    'POST',
    '/api/v1/runs',
    () =>
      new Response(JSON.stringify(run), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      }),
  );
  show();
  await user.click(
    await screen.findByRole('button', { name: 'Retry the same request' }),
  );
  await waitFor(() => expect(onRun).toHaveBeenCalled());
  const retried = server.callsTo('POST', '/api/v1/runs').at(-1)!;
  expect(retried.headers.get('Idempotency-Key')).toBe(
    sent.headers.get('Idempotency-Key'),
  );
  expect(retried.body).toBe(sent.body);
});

test('a server refusal is shown and nothing is reported as submitted', async () => {
  const user = userEvent.setup();
  server.on('POST', '/api/v1/runs', () =>
    problemResponseBody({
      status: 409,
      type: 'urn:genaimage:problem:workflow-changed',
      title: 'Workflow changed',
      detail: 'The workflow changed.',
      recovery: 'Reload.',
    }),
  );
  show();
  await loaded();
  await user.selectOptions(
    screen.getByLabelText('Checkpoint'),
    'sd_xl_base_1.0.safetensors',
  );
  await user.click(
    screen.getByRole('button', { name: 'Review what will be submitted' }),
  );
  await user.click(
    await screen.findByRole('button', { name: 'Generate one image' }),
  );
  expect(await screen.findByText('Workflow changed')).toBeTruthy();
  expect(onRun).not.toHaveBeenCalled();
  expect(sessionStorage.length).toBe(0);
});

test('hands a reviewed setup to variations without the swept seed', async () => {
  const user = userEvent.setup();
  show();
  await loaded();
  await user.selectOptions(
    screen.getByLabelText('Checkpoint'),
    'sd_xl_base_1.0.safetensors',
  );
  await user.click(
    screen.getByRole('button', { name: 'Review what will be submitted' }),
  );
  await user.click(
    await screen.findByRole('button', { name: 'Make variations of this' }),
  );
  const [source] = onVariations.mock.calls[0];
  expect(source.workflowRevision).toBe('rev-1');
  expect(source.preset).toBe('portrait-2x3');
  expect(source.character).toEqual({ id: 'char-1', specVersion: 3 });
  expect(Object.keys(source.parameters)).toEqual([
    'checkpoint',
    'prompt',
    'steps',
    'cfg',
  ]);
});

test('image inputs come only from a reference or an upload that the user chooses', async () => {
  const user = userEvent.setup();
  const sketch = `sha256:${'d'.repeat(64)}`;
  const sketchWorkflow = workflowFixture({
    id: 'character-sketch-to-image',
    presets: {},
    preset_info: {},
    parameters: {
      ...workflowFixture().parameters,
      sketch: {
        kind: 'image_upload',
        required: true,
        input: 'image',
        node: '2',
      },
    } as never,
  });
  server.on(
    'GET',
    '/api/v1/workflows/character-sketch-to-image',
    JSON.stringify(sketchWorkflow),
  );
  server.on(
    'POST',
    '/api/v1/workflows/character-sketch-to-image/validate',
    validation,
  );
  render(GuidedForm, {
    characterId: 'char-1',
    specVersion: versionFixture(1),
    workflows: [
      {
        ...summaries[0],
        id: 'character-sketch-to-image',
        name: 'Sketch to image',
      },
    ] as never,
    templates: [template],
    checkpoints: checkpointsFixture(),
    references: [
      {
        id: 'ref-1',
        character_id: 'char-1',
        upload_id: sketch,
        role: 'sketch',
        note: 'Front sketch',
        added_at: 'x',
        removed_at: null,
      },
      {
        id: 'ref-2',
        character_id: 'char-1',
        upload_id: `sha256:${'e'.repeat(64)}`,
        role: 'mask',
        note: 'Gone',
        added_at: 'x',
        removed_at: 'y',
      },
    ] as never,
    onRun,
    onVariations,
  });
  const choice = (await screen.findByLabelText(
    'Reference for sketch',
  )) as HTMLSelectElement;
  expect([...choice.options].map((option) => option.text)).toEqual([
    'Choose a reference',
    'sketch: Front sketch',
  ]);
  expect(choice.value).toBe('');
  expect(screen.queryByLabelText('Layout')).toBeNull();
  await user.selectOptions(
    screen.getByLabelText('Checkpoint'),
    'my-merge.safetensors',
  );
  await user.click(
    screen.getByRole('button', { name: 'Review what will be submitted' }),
  );
  expect(
    await screen.findByText('Choose an image for this input.'),
  ).toBeTruthy();
  expect(
    server.callsTo(
      'POST',
      '/api/v1/workflows/character-sketch-to-image/validate',
    ),
  ).toHaveLength(0);
  await user.selectOptions(choice, sketch);
  await user.click(
    screen.getByRole('button', { name: 'Review what will be submitted' }),
  );
  await screen.findByRole('region', { name: 'Review before submitting' });
  const [validate] = server.callsTo(
    'POST',
    '/api/v1/workflows/character-sketch-to-image/validate',
  );
  expect(validate.body).toContain(`"sketch":"${sketch}"`);
  expect(validate.body).not.toContain('preset');
});

async function reviewOnce(user: ReturnType<typeof userEvent.setup>) {
  await loaded();
  await user.selectOptions(
    screen.getByLabelText('Checkpoint'),
    'sd_xl_base_1.0.safetensors',
  );
  await user.click(
    screen.getByRole('button', { name: 'Review what will be submitted' }),
  );
  return screen.findByRole('region', { name: 'Review before submitting' });
}

test('an edited prompt is labelled as the user’s choice', async () => {
  const user = userEvent.setup();
  show();
  await loaded();
  await waitFor(() =>
    expect((screen.getByLabelText('Prompt') as HTMLTextAreaElement).value).toBe(
      'Painterly study of a river pilot. Crimson hooded cloak.',
    ),
  );
  await user.type(screen.getByLabelText('Prompt'), ' In rain.');
  const review = await reviewOnce(user);
  const rows = within(review)
    .getAllByRole('row')
    .map((row) => row.textContent);
  expect(
    rows.some(
      (row) => row?.startsWith('prompt') && row.endsWith('Your choice'),
    ),
  ).toBe(true);
});

test('an unsettled submission blocks review and sending until it is retried or discarded', async () => {
  const user = userEvent.setup();
  server.on('POST', '/api/v1/runs', () => {
    throw new TypeError('network down');
  });
  show();
  const review = await reviewOnce(user);
  await user.click(
    within(review).getByRole('button', { name: 'Generate one image' }),
  );
  await screen.findByRole('button', { name: 'Retry the same request' });
  const disabled = (name: string | RegExp) =>
    (screen.getByRole('button', { name }) as HTMLButtonElement).disabled;
  expect(disabled('Review what will be submitted')).toBe(true);
  expect(disabled('Generate one image')).toBe(true);
  expect(sessionStorage.length).toBe(1);
  await user.click(screen.getByRole('button', { name: 'Discard it' }));
  expect(sessionStorage.length).toBe(0);
  expect(disabled('Review what will be submitted')).toBe(false);
});

test('a 5xx answer keeps the unsettled slot', async () => {
  const user = userEvent.setup();
  server.on('POST', '/api/v1/runs', () =>
    problemResponseBody({ type: 'about:blank', title: 'Down', status: 503 }),
  );
  show();
  const review = await reviewOnce(user);
  await user.click(
    within(review).getByRole('button', { name: 'Generate one image' }),
  );
  await screen.findByRole('button', { name: 'Retry the same request' });
  expect(sessionStorage.length).toBe(1);
});

test('variations from a review keep each value’s source and the profile revision', async () => {
  const user = userEvent.setup();
  show();
  const review = await reviewOnce(user);
  await user.click(
    within(review).getByRole('button', { name: 'Make variations of this' }),
  );
  const source = onVariations.mock.calls[0][0];
  expect(source.sources.cfg).toBe(
    'Checkpoint profile “SDXL base 1.0” (sdxl-base, revision sha256:p1)',
  );
  expect(source.sources.width).toBe('Layout “Portrait 2:3”');
  expect(source.layout).toBe('Portrait 2:3');
  expect(source.profile).toEqual({
    id: 'sdxl-base',
    label: 'SDXL base 1.0',
    revision: 'sha256:p1',
  });
});

test('opens the advanced disclosure when a hidden field has an error', async () => {
  const user = userEvent.setup();
  show();
  await loaded();
  const summary = screen.getByText(/^Advanced settings/);
  expect(summary.textContent).toMatch(/hidden\)/);
  await user.click(summary);
  const steps = screen
    .getAllByLabelText(/steps/i)
    .find((element) => (element as HTMLInputElement).type !== 'range')!;
  await fireEvent.input(steps, { target: { value: 'abc' } });
  await user.click(summary);
  expect(summary.closest('details')!.open).toBe(false);
  await user.click(
    screen.getByRole('button', { name: 'Review what will be submitted' }),
  );
  expect(summary.closest('details')!.open).toBe(true);
});
