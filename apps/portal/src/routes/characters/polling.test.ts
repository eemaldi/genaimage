import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { startPolling } from './polling';

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

test('backs off until done and then stops reading', async () => {
  const read = vi.fn<() => Promise<number>>();
  read.mockResolvedValueOnce(1).mockResolvedValueOnce(2).mockResolvedValue(3);
  const seen: number[] = [];
  startPolling({
    read,
    done: (value) => value === 3,
    onValue: (value) => seen.push(value),
    onError: () => undefined,
  });
  await vi.advanceTimersByTimeAsync(20_000);
  expect(seen).toEqual([1, 2, 3]);
  expect(read).toHaveBeenCalledTimes(3);
});

test('stops after repeated failures and never reads once stopped', async () => {
  const errors: unknown[] = [];
  const read = vi.fn().mockRejectedValue(new Error('down'));
  startPolling({
    read,
    done: () => false,
    onValue: () => undefined,
    onError: (failure) => errors.push(failure),
  });
  await vi.advanceTimersByTimeAsync(60_000);
  expect(read).toHaveBeenCalledTimes(5);
  expect(errors).toHaveLength(5);

  const again = vi.fn().mockResolvedValue(0);
  const poller = startPolling({
    read: again,
    done: () => false,
    onValue: () => undefined,
    onError: () => undefined,
  });
  poller.stop();
  await vi.advanceTimersByTimeAsync(10_000);
  expect(again.mock.calls.length).toBeLessThanOrEqual(1);
});
