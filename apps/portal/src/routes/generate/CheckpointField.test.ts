import { cleanup, render, screen, waitFor } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { afterEach, expect, it, vi } from 'vitest';
import { api, ApiProblemError } from '../../lib/api/client';
import type { components } from '../../lib/api/schema';
import Form from './Form.svelte';
import { encodeFormState } from './share';
import type { Workflow } from './model';

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const workflow = {
  revision: 'rev-1',
  id: 'text-to-image',
  version: '1',
  schema_version: 2,
  title: 'Text to image',
  workflow: 'api.json',
  outputs: [],
  presets: {},
  checkpoint_parameter: 'checkpoint',
  parameters: {
    checkpoint: {
      kind: 'string',
      node: '4',
      input: 'ckpt_name',
      description: 'ComfyUI checkpoint filename.',
      required: true,
    },
  },
} as unknown as Workflow;

const installed: components['schemas']['CheckpointsResponse'] = {
  checkpoints: ['sd15.safetensors', 'sdxl.safetensors'],
  locations: [],
  refresh_note: 'Refresh ComfyUI after adding a file.',
  profiles: {
    'sd15.safetensors': [],
    'sdxl.safetensors': [
      {
        id: 'sdxl-base',
        label: 'SDXL base',
        pack: 'character-art',
        revision: 'sha256:abc',
      },
    ],
  },
};

function renderForm(query = new URLSearchParams()) {
  return render(Form, {
    workflow,
    query,
    editingLocked: false,
    accepted: false,
    submit: vi.fn(),
    resetSubmission: vi.fn(),
    reloadWorkflow: vi.fn(),
  });
}

it('offers the installed checkpoints and shows the profile that lists the exact name', async () => {
  vi.spyOn(api, 'checkpoints').mockResolvedValue(installed);
  const user = userEvent.setup();
  renderForm();
  const picker = await screen.findByRole('combobox', { name: 'checkpoint' });
  expect(screen.queryByRole('textbox', { name: 'checkpoint' })).toBeNull();
  expect(
    [...(picker as HTMLSelectElement).options].map((option) => option.text),
  ).toEqual([
    'Choose an installed checkpoint',
    'sd15.safetensors',
    'sdxl.safetensors',
  ]);
  await user.selectOptions(picker, 'sd15.safetensors');
  expect(
    screen.getByText('No checkpoint profile lists this exact checkpoint.'),
  ).toBeTruthy();
  await user.selectOptions(picker, 'sdxl.safetensors');
  expect(screen.getByText('SDXL base')).toBeTruthy();
  expect(screen.getByText('character-art/sdxl-base')).toBeTruthy();
  expect(screen.getByText(/This form does not\s+apply it/)).toBeTruthy();
});

it('keeps a restored name that is not installed, flags it and never swaps it', async () => {
  vi.spyOn(api, 'checkpoints').mockResolvedValue(installed);
  const validate = vi.spyOn(api, 'validateWorkflow');
  const user = userEvent.setup();
  const hash = encodeFormState({
    workflow: workflow.id,
    version: '1',
    fields: [['checkpoint', { source: 'user', value: 'ghost.safetensors' }]],
  });
  renderForm(new URLSearchParams(hash.split('?')[1]));
  const picker = (await screen.findByRole('combobox', {
    name: 'checkpoint',
  })) as HTMLSelectElement;
  expect(picker.value).toBe('ghost.safetensors');
  expect(picker.selectedOptions[0].text).toBe(
    'ghost.safetensors (not installed)',
  );
  await user.click(screen.getByRole('button', { name: 'Review parameters' }));
  expect(
    await screen.findByText(/This checkpoint is not installed in ComfyUI/),
  ).toBeTruthy();
  expect(validate).not.toHaveBeenCalled();
  expect(picker.value).toBe('ghost.safetensors');
});

it('says the list is unavailable instead of offering a free-text field', async () => {
  const lookup = vi.spyOn(api, 'checkpoints').mockRejectedValueOnce(
    new ApiProblemError({
      type: 'about:blank',
      title: 'ComfyUI is unreachable',
      status: 503,
      detail: 'Connection refused.',
      recovery: 'Start ComfyUI.',
    }),
  );
  lookup.mockResolvedValue(installed);
  const user = userEvent.setup();
  renderForm();
  expect(await screen.findByText('ComfyUI is unreachable')).toBeTruthy();
  expect(screen.queryByRole('textbox', { name: 'checkpoint' })).toBeNull();
  await user.click(screen.getByRole('button', { name: 'Try again' }));
  await waitFor(() =>
    expect(screen.getByRole('combobox', { name: 'checkpoint' })).toBeTruthy(),
  );
});
