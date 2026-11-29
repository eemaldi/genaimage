import { asRecord } from './card-utils';

export type OutputRef = { id: string; runId?: string };

export const thumbnailLimit = 12;

function refs(value: unknown): OutputRef[] {
  if (!Array.isArray(value)) return [];
  return value.flatMap((entry) => {
    const record = asRecord(entry);
    const id = record?.output_id;
    if (typeof id !== 'string' || !id) return [];
    const runId = record?.run_id;
    return [{ id, runId: typeof runId === 'string' ? runId : undefined }];
  });
}

/** Outputs the backend itself listed; a run that is not completed shows none. */
export function confirmedOutputs(
  tool: string,
  ok: boolean | undefined,
  result: unknown,
): OutputRef[] {
  if (ok !== true) return [];
  const record = asRecord(result);
  if (tool === 'list_outputs') return refs(record?.outputs);
  if (tool === 'run_status')
    return record?.status === 'completed' ? refs(record.outputs) : [];
  if (tool === 'get_output') return refs([record]);
  return [];
}

export function submittedRunId(
  tool: string,
  ok: boolean | undefined,
  result: unknown,
): string | undefined {
  if (tool !== 'submit_run' || ok !== true) return;
  const runId = asRecord(result)?.run_id;
  return typeof runId === 'string' && runId ? runId : undefined;
}

export function galleryHref(outputs: OutputRef[]) {
  const runs = new Set(outputs.map(({ runId }) => runId));
  const [only] = runs;
  return runs.size === 1 && only
    ? `#/runs/${encodeURIComponent(only)}`
    : '#/gallery';
}
