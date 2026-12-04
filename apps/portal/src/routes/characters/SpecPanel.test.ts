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
import {
  ApiNetworkError,
  ApiProblemError,
  type api,
} from '../../lib/api/client';
import {
  characterFixture,
  problemResponse,
  specFixture,
  versionFixture,
} from './fixtures';
import SpecPanel from './SpecPanel.svelte';

const fake = vi.hoisted(() => ({
  client: {
    createCharacterSpec: vi.fn<typeof api.createCharacterSpec>(),
    getCharacterSpec: vi.fn<typeof api.getCharacterSpec>(),
    listCharacterSpecs: vi.fn<typeof api.listCharacterSpecs>(),
  },
}));
vi.mock('../../lib/api/client', async (original) => ({
  ...(await original<typeof import('../../lib/api/client')>()),
  api: fake.client,
}));
const { client } = fake;
const saved = vi.fn();

beforeEach(() => {
  client.listCharacterSpecs.mockResolvedValue({
    versions: [
      versionFixture(2, { spec: { ...specFixture(), summary: 'Older pilot' } }),
      versionFixture(1),
    ],
  });
});
afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

const show = (latest = versionFixture(1)) =>
  render(SpecPanel, { character: characterFixture(), latest, saved });
const summary = () => screen.getByLabelText('Summary') as HTMLTextAreaElement;

test('saves a new version based on the one being edited, with one key', async () => {
  const user = userEvent.setup();
  client.createCharacterSpec.mockResolvedValue(
    versionFixture(2, {
      spec: { ...specFixture(), summary: 'A river pilot, older' },
    }),
  );
  show();
  expect(
    (
      screen.getByRole('button', {
        name: /Save as version 2/,
      }) as HTMLButtonElement
    ).disabled,
  ).toBe(true);
  await user.clear(summary());
  await user.type(summary(), 'A river pilot, older');
  await user.type(
    screen.getByLabelText('Note for this version (optional)'),
    'Aged up',
  );
  await user.click(screen.getByRole('button', { name: 'Save as version 2' }));
  await waitFor(() =>
    expect(client.createCharacterSpec).toHaveBeenCalledTimes(1),
  );
  expect(client.createCharacterSpec).toHaveBeenCalledWith(
    'char-1',
    {
      based_on: 1,
      spec: { ...specFixture(), summary: 'A river pilot, older' },
      note: 'Aged up',
    },
    expect.stringMatching(/^[0-9a-f-]{36}$/),
  );
  expect(saved).toHaveBeenCalledWith(expect.objectContaining({ version: 2 }));
  expect(await screen.findByText(/Saved as version 2/)).toBeTruthy();
});

test('names the summary and style notes once each', () => {
  show();
  expect(screen.getAllByText('Summary')).toHaveLength(1);
  expect(screen.getAllByText('Style notes')).toHaveLength(1);
  expect(screen.getByRole('group', { name: 'Elements' })).toBeTruthy();
});

test('shows validation problems and writes nothing', async () => {
  const user = userEvent.setup();
  show();
  await user.clear(summary());
  await user.click(screen.getByRole('button', { name: 'Save as version 2' }));
  expect(await screen.findByText('Enter a summary.')).toBeTruthy();
  expect(client.createCharacterSpec).not.toHaveBeenCalled();
});

test('edits elements, colours and views as a structured form', async () => {
  const user = userEvent.setup();
  client.createCharacterSpec.mockResolvedValue(versionFixture(2));
  show();
  await user.click(screen.getByRole('button', { name: 'Add an element' }));
  await user.type(screen.getByLabelText('Element 3 description'), 'Mud boots');
  await user.selectOptions(
    screen.getByLabelText('Element 3 requirement'),
    'flexible',
  );
  await user.selectOptions(
    screen.getByLabelText('Element 3 category'),
    'clothing',
  );
  await user.click(screen.getByRole('button', { name: 'Add a colour' }));
  await user.type(screen.getByLabelText('Colour 2 name'), 'bone');
  await user.type(screen.getByLabelText('Colour 2 hex value'), '#eeeedd');
  expect(
    screen.getByRole('img', { name: 'Swatch #eeeedd' }).getAttribute('style'),
  ).toContain('background');
  await user.click(screen.getByLabelText('Side'));
  await user.click(screen.getByLabelText('Front'));
  await user.click(screen.getByRole('button', { name: 'Remove element 2' }));
  await user.click(screen.getByRole('button', { name: 'Save as version 2' }));
  await waitFor(() => expect(client.createCharacterSpec).toHaveBeenCalled());
  expect(client.createCharacterSpec.mock.calls[0][1].spec).toEqual({
    summary: 'A river pilot',
    elements: [
      specFixture().elements![0],
      {
        id: 'clothing-mud-boots',
        category: 'clothing',
        description: 'Mud boots',
        requirement: 'flexible',
      },
    ],
    palette: [
      { name: 'crimson', hex: '#aa0000', role: 'primary' },
      { name: 'bone', hex: '#eeeedd' },
    ],
    views: ['three_quarter', 'side'],
  });
});

test('retries an unknown outcome with the same key', async () => {
  const user = userEvent.setup();
  client.createCharacterSpec
    .mockRejectedValueOnce(new ApiNetworkError('Check.', new Error('x')))
    .mockResolvedValue(versionFixture(2));
  show();
  await user.type(summary(), '!');
  await user.click(screen.getByRole('button', { name: 'Save as version 2' }));
  await user.click(
    await screen.findByRole('button', {
      name: /Retry saving version 2 with the same key/,
    }),
  );
  await waitFor(() =>
    expect(client.createCharacterSpec).toHaveBeenCalledTimes(2),
  );
  const [first, second] = client.createCharacterSpec.mock.calls;
  expect(second[2]).toBe(first[2]);
  expect(second[1]).toEqual(first[1]);
});

test('a conflict shows the newer version and lets the author rebase', async () => {
  const user = userEvent.setup();
  const newer = versionFixture(3, {
    spec: { ...specFixture(), summary: 'Someone else rewrote this' },
  });
  client.createCharacterSpec
    .mockRejectedValueOnce(
      new ApiProblemError(
        problemResponse(409, 'character-spec-conflict', { latest: 3 }),
      ),
    )
    .mockResolvedValue(versionFixture(4));
  client.getCharacterSpec.mockResolvedValue(newer);
  show();
  await user.type(summary(), ' (mine)');
  await user.click(screen.getByRole('button', { name: 'Save as version 2' }));
  const conflict = await screen.findByRole('alert', {}, { timeout: 2000 });
  expect(within(conflict).getByText('Version 3 already exists')).toBeTruthy();
  expect(client.getCharacterSpec).toHaveBeenCalledWith('char-1', 3);
  expect(
    within(conflict).getAllByText(/Someone else rewrote this/).length,
  ).toBeGreaterThan(0);
  expect(saved).toHaveBeenCalledWith(newer);
  await user.click(
    within(conflict).getByRole('button', {
      name: /Keep my draft on top of version 3/,
    }),
  );
  expect(summary().value).toBe('A river pilot (mine)');
  await user.click(screen.getByRole('button', { name: 'Save as version 4' }));
  await waitFor(() =>
    expect(client.createCharacterSpec).toHaveBeenCalledTimes(2),
  );
  const [first, second] = client.createCharacterSpec.mock.calls;
  expect(second[1].based_on).toBe(3);
  expect(second[2]).not.toBe(first[2]);
});

test('a conflict can instead load the newer version and drop the draft', async () => {
  const user = userEvent.setup();
  client.createCharacterSpec.mockRejectedValue(
    new ApiProblemError(
      problemResponse(409, 'character-spec-conflict', { latest: 3 }),
    ),
  );
  client.getCharacterSpec.mockResolvedValue(
    versionFixture(3, { spec: { ...specFixture(), summary: 'Newer' } }),
  );
  show();
  await user.type(summary(), '!');
  await user.click(screen.getByRole('button', { name: 'Save as version 2' }));
  await user.click(
    await screen.findByRole('button', {
      name: /Discard my edits and use version 3/,
    }),
  );
  expect(summary().value).toBe('Newer');
  expect(screen.getByRole('heading', { name: /from version 3/ })).toBeTruthy();
});

test('starting from an old version refuses to drop unsaved edits', async () => {
  const user = userEvent.setup();
  show();
  await user.type(summary(), '!');
  await fireEvent.click(
    await screen.findByRole('button', {
      name: 'Start a new version from version 2',
    }),
  );
  expect(await screen.findByText(/You have unsaved changes/)).toBeTruthy();
  expect(summary().value).toBe('A river pilot!');
  await user.click(
    screen.getByRole('button', { name: 'Discard unsaved changes' }),
  );
  await user.click(
    screen.getByRole('button', { name: 'Start a new version from version 2' }),
  );
  expect(summary().value).toBe('Older pilot');
  // The base stays version 1, so a newer version would be reported rather than overwritten.
  expect(screen.getByRole('heading', { name: /from version 1/ })).toBeTruthy();
});

test('compares two versions in the history', async () => {
  show();
  const history = await screen.findByRole('region', {
    name: 'Version history',
  });
  expect(await within(history).findByText(/Changed · Summary/)).toBeTruthy();
  expect(within(history).getByText('Older pilot')).toBeTruthy();
});

test('a saved element keeps its ID while a new one follows its description', async () => {
  const user = userEvent.setup();
  show();
  const saved = specFixture().elements![0];
  const description = screen.getByLabelText('Element 1 description');
  await user.type(description, ' with a torn sleeve');
  expect(screen.getByText(saved.id)).toBeTruthy();
  await user.click(screen.getByRole('button', { name: 'Add an element' }));
  await user.type(screen.getByLabelText('Element 3 description'), 'Mud boots');
  expect(screen.getByText('other-mud-boots')).toBeTruthy();
  await user.selectOptions(
    screen.getByLabelText('Element 3 category'),
    'clothing',
  );
  expect(screen.getByText('clothing-mud-boots')).toBeTruthy();
});

test('a hand-edited ID stops following the description', async () => {
  const user = userEvent.setup();
  show();
  await user.click(screen.getByRole('button', { name: 'Add an element' }));
  await user.type(screen.getByLabelText('Element 3 description'), 'Mud boots');
  const id = screen.getByLabelText('Element 3 ID');
  await user.clear(id);
  await user.type(id, 'my-boots');
  await user.type(screen.getByLabelText('Element 3 description'), ' again');
  expect(screen.getByText('my-boots')).toBeTruthy();
});
