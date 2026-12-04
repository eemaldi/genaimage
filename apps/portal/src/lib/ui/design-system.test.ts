import { cleanup, fireEvent, render, screen } from '@testing-library/svelte';
import { createRawSnippet } from 'svelte';
import { afterEach, expect, it, vi } from 'vitest';
import { statuses } from '../../routes/jobs/run-model';
import EmptyState from './EmptyState.svelte';
import RunStatusBadge from './RunStatusBadge.svelte';
import StatusBadge, { type Tone } from './StatusBadge.svelte';

afterEach(cleanup);

it.each<[Tone, string]>([
  ['success', '✓'],
  ['warning', '!'],
  ['danger', '✕'],
  ['info', 'i'],
  ['neutral', '–'],
])('shows the %s tone as text plus a decorative icon', (tone, icon) => {
  const { container } = render(StatusBadge, { tone, label: 'Some state' });
  const badge = container.querySelector('.ui-badge')!;
  expect(badge.getAttribute('data-tone')).toBe(tone);
  expect(badge.textContent).toBe(`${icon}Some state`);
  const decoration = badge.querySelector('[aria-hidden="true"]')!;
  expect(decoration.textContent).toBe(icon);
  expect(screen.getByText('Some state')).toBe(badge);
});

it('lets a status override the default icon without losing its text', () => {
  const { container } = render(StatusBadge, {
    tone: 'info',
    label: 'Queued',
    icon: '◷',
  });
  expect(container.querySelector('[aria-hidden="true"]')!.textContent).toBe(
    '◷',
  );
  expect(container.textContent).toContain('Queued');
});

it('renders a link as the single primary action of an empty state', () => {
  render(EmptyState, {
    title: 'No runs yet',
    action: { label: 'Open Generate', href: '#/generate' },
  });
  const link = screen.getByRole('link', { name: 'Open Generate' });
  expect(link.getAttribute('href')).toBe('#/generate');
  expect(link.classList.contains('primary')).toBe(true);
  expect(screen.getByText('No runs yet')).toBeTruthy();
});

it('renders a button action that calls back once and explains what to do', async () => {
  const onclick = vi.fn();
  render(EmptyState, {
    title: 'No characters',
    action: { label: 'Create character', onclick },
    children: createRawSnippet(() => ({
      render: () => '<p>Characters keep a look consistent.</p>',
    })),
  });
  expect(screen.getByText('Characters keep a look consistent.')).toBeTruthy();
  await fireEvent.click(
    screen.getByRole('button', { name: 'Create character' }),
  );
  expect(onclick).toHaveBeenCalledOnce();
});

it('offers no action when none is given', () => {
  render(EmptyState, { title: 'Nothing here' });
  expect(screen.queryByRole('button')).toBeNull();
  expect(screen.queryByRole('link')).toBeNull();
});

it.each(Object.entries(statuses))(
  'shows run status %s with its label, icon and tone',
  (status, info) => {
    const { container } = render(RunStatusBadge, { status });
    const badge = container.querySelector('.ui-badge')!;
    expect(badge.getAttribute('data-tone')).toBe(info.tone);
    expect(badge.textContent).toBe(`${info.icon}${info.label}`);
  },
);

it('never shows an unrecognised run status as success', () => {
  const { container } = render(RunStatusBadge, { status: 'succeeded' });
  const badge = container.querySelector('.ui-badge')!;
  expect(badge.getAttribute('data-tone')).toBe('warning');
  expect(badge.textContent).toContain('Unknown status');
});
