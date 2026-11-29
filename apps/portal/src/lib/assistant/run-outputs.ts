import { get, writable } from 'svelte/store';
import { api } from '../api/client';
import { asRecord } from './card-utils';
import type { OutputRef } from './output-refs';

export const autoFetchLimit = 5;
const maxRunsPerCard = 12;

const byRun = writable<Record<string, OutputRef[]>>({});
const inFlight = new Set<string>();
const latest = new Map<string, number>();
const cards = writable<symbol[]>([]);

export const runOutputs = { subscribe: byRun.subscribe };

export function submittedRunIds(
  tool: string,
  ok: boolean | undefined,
  result: unknown,
): string[] {
  if (ok !== true) return [];
  const record = asRecord(result);
  if (tool === 'submit_run' || tool === 'rerun_with_changes')
    return typeof record?.run_id === 'string' && record.run_id
      ? [record.run_id]
      : [];
  if (tool === 'submit_variations' && Array.isArray(record?.items))
    return [
      ...new Set(
        record.items.flatMap((item) => {
          const id = asRecord(item)?.run_id;
          return typeof id === 'string' && id ? [id] : [];
        }),
      ),
    ].slice(0, maxRunsPerCard);
  return [];
}

/** The newest few result cards fetch their outputs; older ones link to the run. */
export function registerCard(): { token: symbol; release: () => void } {
  const token = Symbol('result-card');
  cards.update((list) => [...list, token]);
  return {
    token,
    release: () =>
      cards.update((list) => list.filter((entry) => entry !== token)),
  };
}

export const cardOrder = { subscribe: cards.subscribe };

export async function fetchRunOutputs(runId: string, force = false) {
  if (!force) {
    if (inFlight.has(runId) || get(byRun)[runId]?.length) return;
  }
  const sequence = (latest.get(runId) ?? 0) + 1;
  latest.set(runId, sequence);
  inFlight.add(runId);
  try {
    const page = await api.listOutputs({
      run: runId,
      status: 'completed',
      limit: 50,
    });
    if (latest.get(runId) !== sequence) return;
    byRun.update((all) => ({
      ...all,
      [runId]: page.outputs.map(({ id, run_id }) => ({ id, runId: run_id })),
    }));
  } catch {
    /* Without confirmed outputs the card shows none. */
  } finally {
    if (latest.get(runId) === sequence) inFlight.delete(runId);
  }
}

export function resetRunOutputs() {
  inFlight.clear();
  latest.clear();
  byRun.set({});
  cards.set([]);
}
