import { expect, test } from 'vitest';
import { lostAnnouncement, lostCopy } from './lost';

test('the copy follows the recorded reason and never blames a crash for a cancellation', () => {
  const cancelled = { lost_reason: 'cancellation_unconfirmed' } as const;
  expect(lostCopy(cancelled)).toMatch(/cancellation was requested/);
  expect(lostCopy(cancelled)).not.toMatch(/crash/);
  expect(lostAnnouncement(cancelled)).toMatch(/cancellation request/);

  for (const absent of [{ lost_reason: 'prompt_absent' as const }, {}]) {
    expect(lostCopy(absent)).toMatch(/restart or crash/);
    expect(lostCopy(absent)).toMatch(/cleared or pruned/);
    expect(lostCopy(absent)).toMatch(/no outputs were recorded/);
    expect(lostAnnouncement(absent)).toMatch(/outcome is unknown/);
  }
});
