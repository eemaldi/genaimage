import { cleanup, render, screen } from '@testing-library/svelte';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import BuildInfo from './BuildInfo.svelte';
import { resetBuildInfo, UPDATE_DOCS_URL } from './build-info';

const fake = vi.hoisted(() => ({ health: vi.fn() }));
vi.mock('./api/client', () => ({ api: fake }));

beforeEach(() => {
  resetBuildInfo();
  fake.health.mockReset();
});
afterEach(cleanup);

test('shows version, short commit, date and the update link', async () => {
  const commit = '7b5a938d2c29ae428b6a1f3e166a066c7edaf80f';
  fake.health.mockResolvedValue({
    build: { version: '0.1.0', commit, commit_date: '2026-12-04T12:20:44Z' },
  });
  render(BuildInfo);
  const code = await screen.findByText('7b5a938');
  expect(code.getAttribute('title')).toBe(commit);
  expect(document.body.textContent).toContain('GenAImage 0.1.0');
  expect(document.body.textContent).toContain(
    'commit date 2026-12-04T12:20:44Z',
  );
  expect(screen.queryByText(/Built without a commit/)).toBeNull();
  expect(
    screen.getByRole('link', { name: 'How to update' }).getAttribute('href'),
  ).toBe(UPDATE_DOCS_URL);
});

test('shows unknown as unknown', async () => {
  fake.health.mockResolvedValue({
    build: { version: '0.1.0', commit: 'unknown', commit_date: 'unknown' },
  });
  render(BuildInfo);
  expect(await screen.findByText('unknown', { selector: 'code' })).toBeTruthy();
  expect(document.body.textContent).toContain('commit date unknown');
  expect(
    screen.getByText(
      /Built without a commit. Rebuild with scripts\/compose-up.sh/,
    ),
  ).toBeTruthy();
});

test.each([
  ['an older server without build', () => Promise.resolve({})],
  ['an unreachable server', () => Promise.reject(new Error('offline'))],
])('says the build is unavailable for %s', async (_name, response) => {
  fake.health.mockImplementation(response);
  render(BuildInfo);
  expect(await screen.findByText(/Build information unavailable/)).toBeTruthy();
});

test('a refreshing display asks the server again instead of using the cache', async () => {
  fake.health.mockResolvedValue({
    build: { version: '0.1.0', commit: 'abcdef1234', commit_date: 'unknown' },
  });
  render(BuildInfo);
  await screen.findByText('abcdef1');
  cleanup();
  render(BuildInfo);
  await screen.findByText('abcdef1');
  expect(fake.health).toHaveBeenCalledTimes(1);
  cleanup();
  render(BuildInfo, { refresh: true });
  await screen.findByText('abcdef1');
  expect(fake.health).toHaveBeenCalledTimes(2);
});
