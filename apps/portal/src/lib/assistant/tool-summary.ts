import { lostCopy } from '../lost';
import { asRecord } from './card-utils';

/** [while it runs, once it has run] */
const wording: Record<string, [string, string]> = {
  list_workflows: ['Looking up the workflows', 'Looked up the workflows'],
  inspect_workflow: ['Inspecting a workflow', 'Inspected a workflow'],
  list_checkpoints: [
    'Listing the installed checkpoints',
    'Listed the installed checkpoints',
  ],
  list_runs: ['Listing recent runs', 'Listed recent runs'],
  run_status: ['Checking a run', 'Checked a run'],
  list_outputs: ['Listing outputs', 'Listed outputs'],
  get_output: ['Reading an output', 'Read an output'],
  review_image: ['Reviewing an image', 'Reviewed an image'],
  review_against_spec: [
    'Reviewing an image against its spec',
    'Reviewed an image against its spec',
  ],
  list_annotations: ['Listing review notes', 'Listed review notes'],
  get_annotation: ['Reading a review note', 'Read a review note'],
  list_characters: ['Listing characters', 'Listed characters'],
  get_character: ['Reading a character', 'Read a character'],
  get_character_spec: ['Reading a character spec', 'Read a character spec'],
  propose_run: ['Preparing a run for review', 'Prepared a run for review'],
  submit_run: ['Submitting a run', 'Submitted a run'],
  rerun_with_changes: [
    'Preparing a re-run for review',
    'Prepared a re-run for review',
  ],
  submit_variations: [
    'Preparing variations for review',
    'Prepared variations for review',
  ],
  cancel_run: ['Requesting a cancellation', 'Requested a cancellation'],
  create_character: ['Preparing a new character', 'Prepared a new character'],
  update_character_spec: [
    'Preparing a spec version',
    'Prepared a spec version',
  ],
  decide_output: ['Preparing a decision', 'Prepared a decision'],
  attach_reference: ['Preparing a reference', 'Prepared a reference'],
  remove_reference: [
    'Preparing to remove a reference',
    'Prepared to remove a reference',
  ],
};

/** [result key, plural, singular] */
const nouns: Record<string, [string, string, string]> = {
  list_workflows: ['workflows', 'workflows', 'workflow'],
  list_checkpoints: ['checkpoints', 'checkpoints', 'checkpoint'],
  list_runs: ['runs', 'runs', 'run'],
  list_outputs: ['outputs', 'outputs', 'output'],
  list_annotations: ['annotations', 'review notes', 'review note'],
  list_characters: ['characters', 'characters', 'character'],
};

const words = (tool: string) => tool.replaceAll('_', ' ');
const sentence = (text: string) => text.replace(/\s+/g, ' ').trim();

/** One human line for a tool call that has not produced a result yet. */
export const callSummary = (tool: string) =>
  `${wording[tool]?.[0] ?? `Using ${words(tool)}`}…`;

/** One human line for a tool result; a failure or an unknown outcome says so. */
export function resultSummary(
  tool: string,
  ok: boolean | undefined,
  result: unknown,
  error?: string,
): string {
  const done = wording[tool]?.[1] ?? `Used ${words(tool)}`;
  if (ok === false) return sentence(`${done}: it failed. ${error ?? ''}`);
  if (ok !== true)
    return sentence(`${done}: the outcome is unknown. ${error ?? ''}`);
  const record = asRecord(result);
  if (tool === 'run_status' && record?.status === 'lost')
    return `The run was lost. ${lostCopy({ lost_reason: record.lost_reason as never })}`;
  if (tool === 'run_status' && typeof record?.status === 'string')
    return `Run ${String(record.run_id ?? '').slice(0, 8)} is ${record.status}.`;
  const [key, plural, singular] = nouns[tool] ?? [];
  const rows = key ? record?.[key] : undefined;
  if (Array.isArray(rows))
    return `Found ${rows.length} ${rows.length === 1 ? singular : plural}${record?.truncated === true ? ', with more available' : ''}.`;
  return `${done}.`;
}
