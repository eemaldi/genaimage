import type { components } from '../../lib/api/schema';

import type { Tone } from '../../lib/ui/StatusBadge.svelte';

export type Run = components['schemas']['RunResponse'];
export type RunStatus = Run['status'];

export const statuses = {
  created: { label: 'Created', icon: '○', tone: 'neutral' },
  submitting: { label: 'Submitting', icon: '↑', tone: 'info' },
  unknown_submission: {
    label: 'Submission uncertain',
    icon: '?',
    tone: 'warning',
  },
  queued: { label: 'Queued', icon: '◷', tone: 'info' },
  running: { label: 'Running', icon: '▶', tone: 'info' },
  completed: { label: 'Completed', icon: '✓', tone: 'success' },
  failed: { label: 'Failed', icon: '!', tone: 'danger' },
  cancelling: { label: 'Cancelling', icon: '…', tone: 'warning' },
  cancelled: { label: 'Cancelled', icon: '×', tone: 'neutral' },
  lost: { label: 'Lost', icon: '⌀', tone: 'danger' },
} satisfies Record<RunStatus, { label: string; icon: string; tone: Tone }>;

export function isRunStatus(status: string): status is RunStatus {
  return Object.hasOwn(statuses, status);
}

export function describeStatus(status: string) {
  return isRunStatus(status)
    ? statuses[status]
    : { label: 'Unknown status', icon: '?', tone: 'warning' as Tone };
}

export const canCancel = (status: string) =>
  status === 'queued' || status === 'running';
