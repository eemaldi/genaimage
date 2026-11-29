export type Poller = { stop: () => void; refresh: () => void };

/**
 * Reads until `done`, backing off to `max`. Requests never overlap, an aborted
 * request is ignored, and a run of failures stops the loop instead of hammering the server.
 */
export function startPolling<T>(options: {
  read: (signal: AbortSignal) => Promise<T>;
  done: (value: T) => boolean;
  onValue: (value: T) => void;
  onError: (failure: unknown) => void;
  /** Called once the run of failures has stopped the loop. */
  onGiveUp?: () => void;
  first?: number;
  max?: number;
  maxFailures?: number;
}): Poller {
  const { first = 1000, max = 5000, maxFailures = 5 } = options;
  let stopped = false;
  let delay = first;
  let failures = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let controller: AbortController | undefined;
  let running = false;

  async function tick() {
    if (stopped || running) return;
    running = true;
    const mine = (controller = new AbortController());
    try {
      const value = await options.read(mine.signal);
      if (stopped || mine.signal.aborted) return;
      failures = 0;
      options.onValue(value);
      if (options.done(value)) return;
      timer = setTimeout(() => void tick(), delay);
      delay = Math.min(Math.ceil(delay * 1.5), max);
    } catch (failure) {
      if (stopped || mine.signal.aborted) return;
      options.onError(failure);
      if (++failures < maxFailures)
        timer = setTimeout(() => void tick(), delay);
      else options.onGiveUp?.();
    } finally {
      running = false;
    }
  }

  void tick();
  return {
    stop() {
      stopped = true;
      clearTimeout(timer);
      controller?.abort();
    },
    refresh() {
      if (stopped || running) return;
      clearTimeout(timer);
      delay = first;
      failures = 0;
      void tick();
    },
  };
}
