import {
  parseBindingJson,
  requireExactNumberReads,
  stringifyBindingJson,
} from '../../lib/api/client';

export type PendingKind = 'run' | 'batch';
export type Pending<Body> = { key: string; body: Body; itemCount?: number };

const pendingSlot = (character: string, kind: PendingKind) =>
  `genaimage.character.pending.v1:${encodeURIComponent(character)}:${kind}`;

/** Keep an unsettled submission so a reload retries it with the same key and exact body. */
export function savePending<Body>(
  character: string,
  kind: PendingKind,
  pending: Pending<Body>,
) {
  try {
    sessionStorage.setItem(
      pendingSlot(character, kind),
      JSON.stringify({
        key: pending.key,
        body: stringifyBindingJson(pending.body),
        itemCount: pending.itemCount,
      }),
    );
  } catch {
    /* Without storage the request cannot be restored after a reload. */
  }
}

export function loadPending<Body>(
  character: string,
  kind: PendingKind,
): Pending<Body> | undefined {
  try {
    const stored = JSON.parse(
      sessionStorage.getItem(pendingSlot(character, kind)) ?? 'null',
    );
    if (!stored || typeof stored.key !== 'string') return undefined;
    if (typeof stored.body !== 'string') return undefined;
    requireExactNumberReads();
    const body = parseBindingJson(stored.body) as Body;
    // Refuse a body that would not be sent exactly as it was reviewed.
    if (stringifyBindingJson(body) !== stored.body) return undefined;
    return {
      key: stored.key,
      body,
      itemCount: Number.isSafeInteger(stored.itemCount)
        ? stored.itemCount
        : undefined,
    };
  } catch {
    return undefined;
  }
}

export function clearPending(character: string, kind: PendingKind) {
  try {
    sessionStorage.removeItem(pendingSlot(character, kind));
  } catch {
    /* Nothing was stored. */
  }
}

export type Generation = { kind: PendingKind; id: string };
const recentSlot = (character: string) =>
  `genaimage.character.recent.v1:${encodeURIComponent(character)}`;
const recentLimit = 6;

export function loadRecent(character: string): Generation[] {
  try {
    const parsed: unknown = JSON.parse(
      sessionStorage.getItem(recentSlot(character)) ?? '[]',
    );
    if (!Array.isArray(parsed)) return [];
    return parsed
      .filter(
        (item): item is Generation =>
          !!item &&
          (item.kind === 'run' || item.kind === 'batch') &&
          typeof item.id === 'string',
      )
      .slice(0, recentLimit);
  } catch {
    return [];
  }
}

export function rememberGeneration(
  character: string,
  generation: Generation,
): Generation[] {
  const next = [
    generation,
    ...loadRecent(character).filter(
      (item) => item.kind !== generation.kind || item.id !== generation.id,
    ),
  ].slice(0, recentLimit);
  try {
    sessionStorage.setItem(recentSlot(character), JSON.stringify(next));
  } catch {
    /* The generation stays visible until the page reloads. */
  }
  return next;
}
