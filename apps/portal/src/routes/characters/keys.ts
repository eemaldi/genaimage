/**
 * One idempotency key per reviewed request. The same request keeps its key
 * until the outcome is definitive, so a retry can never write twice.
 */
export function createKeys() {
  let current: { fingerprint: string; key: string } | undefined;
  return {
    next(fingerprint: string): string {
      if (current?.fingerprint !== fingerprint)
        current = { fingerprint, key: crypto.randomUUID() };
      return current.key;
    },
    settle() {
      current = undefined;
    },
  };
}
