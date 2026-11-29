type Stored = { fingerprint: string; key: string };

/**
 * One idempotency key per reviewed request. The same request keeps its key
 * until the outcome is definitive, even across a reload, so a retry can never
 * write twice. The key is kept in sessionStorage with a fingerprint of the
 * body it was issued for; a different body always gets a new key.
 */
export function createKeys(scope: string) {
  const slot = `genaimage.character.key.v1:${encodeURIComponent(scope)}`;

  function read(): Stored | undefined {
    try {
      const stored = JSON.parse(sessionStorage.getItem(slot) ?? 'null');
      return stored &&
        typeof stored.key === 'string' &&
        typeof stored.fingerprint === 'string'
        ? { key: stored.key, fingerprint: stored.fingerprint }
        : undefined;
    } catch {
      return undefined;
    }
  }
  function write(value: Stored | undefined) {
    try {
      if (value) sessionStorage.setItem(slot, JSON.stringify(value));
      else sessionStorage.removeItem(slot);
    } catch {
      /* Without storage the key only lasts until the page reloads. */
    }
  }

  let current = read();
  return {
    next(fingerprint: string): string {
      if (current?.fingerprint !== fingerprint) {
        current = { fingerprint, key: crypto.randomUUID() };
        write(current);
      }
      return current.key;
    },
    settle() {
      current = undefined;
      write(undefined);
    },
  };
}
