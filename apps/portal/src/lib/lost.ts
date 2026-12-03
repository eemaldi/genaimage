import type { components } from './api/schema';

type Run = Pick<components['schemas']['RunResponse'], 'lost_reason'>;

/** What a lost run means, from the reason the server recorded. */
export function lostCopy(run: Run): string {
  return run.lost_reason === 'cancellation_unconfirmed'
    ? 'A cancellation was requested; ComfyUI no longer holds the prompt and no outputs were recorded. The cancellation was never confirmed and nothing was resubmitted.'
    : 'ComfyUI no longer holds this prompt, for example after a restart or crash, or because its history was cleared or pruned. Its outcome is unknown, no outputs were recorded and nothing was resubmitted.';
}

export function lostAnnouncement(run: Run): string {
  return run.lost_reason === 'cancellation_unconfirmed'
    ? 'lost after a cancellation request: ComfyUI no longer holds it and its cancellation was never confirmed'
    : 'lost: ComfyUI no longer holds it, so its outcome is unknown';
}
