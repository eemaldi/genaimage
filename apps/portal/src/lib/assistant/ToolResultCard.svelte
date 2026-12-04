<script lang="ts">
  import { formatExactJson } from '../api/client';
  import Button from '../ui/Button.svelte';
  import { onDestroy } from 'svelte';
  import { events } from '../api/events';
  import { asRecord, generateAction } from './card-utils';
  import { confirmedOutputs } from './output-refs';
  import {
    autoFetchLimit,
    cardOrder,
    fetchRunOutputs,
    registerCard,
    runOutputs,
    submittedRunIds,
  } from './run-outputs';
  import { showAdvanced } from '../ui/advanced';
  import { lostCopy } from '../lost';
  import { resultSummary } from './tool-summary';
  import OutputThumbnails from './OutputThumbnails.svelte';
  import type { OutputRef } from './output-refs';

  let {
    tool,
    ok,
    result,
    error,
    callArguments,
  }: {
    tool: string;
    ok?: boolean;
    conversationId: string;
    toolCallId: string;
    result?: unknown;
    error?: string;
    callArguments?: unknown;
  } = $props();

  const record = $derived(asRecord(result));
  const runId = $derived(
    tool === 'submit_run' &&
      typeof record?.run_id === 'string' &&
      record.run_id.length > 0
      ? record.run_id
      : undefined,
  );
  const confirmed = $derived(
    ok === true && (tool !== 'submit_run' || runId !== undefined),
  );
  const failed = $derived(ok === false);
  const generated = $derived(
    tool === 'propose_run' && confirmed ? generateAction(result) : undefined,
  );
  const listed = $derived(confirmedOutputs(tool, ok, result));
  const runIds = $derived(submittedRunIds(tool, ok, result));
  const slot = registerCard();
  let active = $derived($cardOrder.slice(-autoFetchLimit).includes(slot.token));
  const fetched = $derived(
    runIds.flatMap((id) => ($runOutputs[id] ?? []) as OutputRef[]),
  );
  const outputs = $derived(listed.length ? listed : fetched);

  onDestroy(slot.release);

  $effect(() => {
    if (!active || !runIds.length) return;
    for (const id of runIds) void fetchRunOutputs(id);
    const stop = events.on('run_completed', (event) => {
      if (runIds.includes(event.run.id))
        void fetchRunOutputs(event.run.id, true);
    });
    return stop;
  });
  const resultJson = $derived(
    result === undefined ? '' : formatExactJson(result),
  );
  const lost = $derived(
    tool === 'run_status' && confirmed && record?.status === 'lost',
  );
  const outcome = $derived(
    lost
      ? 'Run lost'
      : confirmed
        ? 'Succeeded'
        : failed
          ? 'Failed'
          : 'Unknown outcome',
  );
  const summary = $derived(resultSummary(tool, ok, result, error));
  const argumentsJson = $derived(
    callArguments === undefined ? '' : formatExactJson(callArguments),
  );
  const notes = $derived(
    Array.isArray(record?.truncation_notes)
      ? record.truncation_notes.filter(
          (note): note is string => typeof note === 'string',
        )
      : [],
  );
</script>

<details
  class:failed
  class:succeeded={confirmed && !lost}
  class:unknown={(!confirmed && !failed) || lost}
  class:simple={!$showAdvanced}
  class="tool-card"
>
  <summary>
    {#if $showAdvanced}
      <span class="eyebrow">Tool result</span>
      <strong>{tool}</strong>
      <span class="outcome">{outcome}</span>
    {:else}
      <span class="human" class:error-text={failed}>{summary}</span>
    {/if}
  </summary>
  <div class="tool-body" aria-live="polite">
    {#if lost}<p role="status">
        {lostCopy({ lost_reason: record?.lost_reason as never })}
      </p>{/if}
    {#if argumentsJson && !$showAdvanced}<p class="label">
        Arguments (exact JSON)
      </p>
      <pre><code>{argumentsJson}</code></pre>{/if}
    {#if error}<p class="error-text" role="alert">{error}</p>{/if}
    {#if !confirmed && !failed && !error}<p class="error-text" role="alert">
        The run outcome is unknown. Check Jobs.
      </p>{/if}
    {#if resultJson}<p class="label">Result (exact JSON)</p>
      <pre><code>{resultJson}</code></pre>{/if}
    {#if record?.truncated === true}
      <p role="status">This tool result was truncated.</p>
      {#if notes.length}
        <ul>
          {#each notes as note, index (index)}<li>{note}</li>{/each}
        </ul>
      {/if}
    {/if}
    {#if !active && runIds.length && tool !== 'submit_run'}
      {#each runIds.slice(0, 5) as id (id)}<a
          href={`#/runs/${encodeURIComponent(id)}`}>View run {id}</a
        >{/each}
    {/if}
    {#if runId}<a
        class="ui-button primary"
        href={`#/runs/${encodeURIComponent(runId)}`}>Open run {runId}</a
      >{/if}
    {#if generated?.href}
      <a class="ui-button primary" href={generated.href}>Open in Generate</a>
      <p class="note">
        Prefilled and pinned for review. The run is not submitted.
      </p>
    {:else if generated?.error}
      <Button disabled>Open in Generate</Button>
      <p class="disabled-reason" role="status">
        Open in Generate is unavailable: {generated.error}
      </p>
    {/if}
  </div>
</details>
<OutputThumbnails {outputs} />

<style>
  .tool-card {
    border: 1px solid var(--border);
    border-inline-start-width: 0.3rem;
    border-radius: var(--radius-control);
    overflow: hidden;
  }
  .succeeded {
    border-inline-start-color: var(--accent);
  }
  .failed {
    border-inline-start-color: var(--danger);
  }
  .unknown {
    border-inline-start-color: var(--muted);
  }
  summary {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-3);
    cursor: pointer;
  }
  .human {
    font-size: var(--text-small);
  }
  .simple .human:not(.error-text) {
    color: var(--muted);
  }
  .simple summary {
    padding: var(--space-2) var(--space-3);
  }
  .outcome {
    margin-inline-start: auto;
  }
  .eyebrow,
  .label,
  .note,
  .disabled-reason {
    color: var(--muted);
    font-size: var(--text-small);
  }
  .eyebrow {
    text-transform: uppercase;
    letter-spacing: 0.05em;
  }
  .tool-body {
    display: grid;
    justify-items: start;
    gap: var(--space-2);
    padding: 0 var(--space-3) var(--space-3);
  }
  p,
  ul {
    margin: 0;
  }
  pre {
    max-inline-size: 100%;
    margin: 0;
    overflow: auto;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .error-text {
    color: var(--danger);
  }
</style>
