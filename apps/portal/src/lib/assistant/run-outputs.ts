import { writable } from 'svelte/store';
import { api } from '../api/client';
import { asRecord } from './card-utils';
import type { OutputRef } from './output-refs';

export const autoFetchLimit = 5;
const maxRunsPerCard = 12;

const byRun = writable<Record<string, OutputRef[]>>({});
const requested = new Set<string>();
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
  if (requested.has(runId) && !force) return;
  requested.add(runId);
  try {
    const page = await api.listOutputs({
      run: runId,
      status: 'completed',
      limit: 50,
    });
    byRun.update((all) => ({
      ...all,
      [runId]: page.outputs.map(({ id, run_id }) => ({ id, runId: run_id })),
    }));
  } catch {
    requested.delete(runId);
  }
}

export function resetRunOutputs() {
  requested.clear();
  byRun.set({});
  cards.set([]);
}
