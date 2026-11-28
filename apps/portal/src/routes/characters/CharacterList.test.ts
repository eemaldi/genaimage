import { cleanup, render, screen, waitFor } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import {
  ApiNetworkError,
  ApiProblemError,
  type api,
} from '../../lib/api/client';
import CharacterList from './CharacterList.svelte';
import { characterFixture, problemResponse } from './fixtures';

const fake = vi.hoisted(() => ({
  client: {
    listCharacters: vi.fn<typeof api.listCharacters>(),
    createCharacter: vi.fn<typeof api.createCharacter>(),
  },
  navigate: vi.fn(),
}));
vi.mock('../../lib/api/client', async (original) => ({
  ...(await original<typeof import('../../lib/api/client')>()),
  api: fake.client,
}));
vi.mock('../../navigation', () => ({ navigateHash: fake.navigate }));
const { client } = fake;

beforeEach(() => {
  client.listCharacters.mockResolvedValue({
    characters: [
      characterFixture(),
      characterFixture({
        id: 'char-2',
        name: 'Orrin',
        latest_spec_version: null,
      }),
    ],
    next_cursor: 'cursor-1',
  });
});
afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

test('lists characters with a bounded page and loads more by cursor', async () => {
  const user = userEvent.setup();
  render(CharacterList);
  expect(
    (await screen.findByRole('link', { name: 'Mira' })).getAttribute('href'),
  ).toBe('#/characters/char-1');
  expect(screen.getByText(/No spec yet/)).toBeTruthy();
  expect(client.listCharacters).toHaveBeenCalledWith(
    { limit: 25, cursor: undefined },
    expect.anything(),
  );
  client.listCharacters.mockResolvedValueOnce({
    characters: [characterFixture({ id: 'char-3', name: 'Pell' })],
  });
  await user.click(
    screen.getByRole('button', { name: 'Show more characters' }),
  );
  expect(await screen.findByRole('link', { name: 'Pell' })).toBeTruthy();
  expect(client.listCharacters).toHaveBeenLastCalledWith(
    { limit: 25, cursor: 'cursor-1' },
    expect.anything(),
  );
  expect(
    screen.queryByRole('button', { name: 'Show more characters' }),
  ).toBeNull();
});

test('creates a character with one key and opens its page', async () => {
  const user = userEvent.setup();
  client.createCharacter.mockResolvedValue({
    character: characterFixture({ id: 'char/9' }),
  });
  render(CharacterList);
  await screen.findByRole('link', { name: 'Mira' });
  await user.click(screen.getByRole('button', { name: 'Create character' }));
  expect(
    await screen.findByText('Enter a name for the character.'),
  ).toBeTruthy();
  expect(client.createCharacter).not.toHaveBeenCalled();
  await user.type(screen.getByLabelText('Name'), 'Vesper');
  await user.type(
    screen.getByLabelText('Summary (optional)'),
    'A cartographer',
  );
  await user.click(screen.getByRole('button', { name: 'Create character' }));
  await waitFor(() => expect(client.createCharacter).toHaveBeenCalledTimes(1));
  expect(client.createCharacter).toHaveBeenCalledWith(
    {
      name: 'Vesper',
      spec: { summary: 'A cartographer', elements: [], palette: [], views: [] },
    },
    expect.stringMatching(/^[0-9a-f-]{36}$/),
  );
  expect(fake.navigate).toHaveBeenCalledWith('#/characters/char%2F9');
});

test('retries an unknown outcome with the same key and a new key after a problem', async () => {
  const user = userEvent.setup();
  client.createCharacter
    .mockRejectedValueOnce(
      new ApiNetworkError('Check the server.', new Error('x')),
    )
    .mockRejectedValueOnce(
      new ApiProblemError(problemResponse(422, 'invalid-character-request')),
    )
    .mockResolvedValue({ character: characterFixture() });
  render(CharacterList);
  await screen.findByRole('link', { name: 'Mira' });
  await user.type(screen.getByLabelText('Name'), 'Vesper');
  await user.click(screen.getByRole('button', { name: 'Create character' }));
  await user.click(
    await screen.findByRole('button', { name: 'Retry with the same key' }),
  );
  await waitFor(() => expect(client.createCharacter).toHaveBeenCalledTimes(2));
  const [first, second] = client.createCharacter.mock.calls.map(
    ([, key]) => key,
  );
  expect(second).toBe(first);
  // A definitive problem releases the key, so the next attempt is a new request.
  await user.click(screen.getByRole('button', { name: 'Create character' }));
  await waitFor(() => expect(client.createCharacter).toHaveBeenCalledTimes(3));
  expect(client.createCharacter.mock.calls[2][1]).not.toBe(first);
});
