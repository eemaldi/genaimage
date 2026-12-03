<script lang="ts">
  import { onDestroy } from 'svelte';
  import { api } from '../../lib/api/client';
  import type { components } from '../../lib/api/schema';
  import Button from '../../lib/ui/Button.svelte';
  import ProblemDetails, {
    type Problem,
  } from '../../lib/ui/ProblemDetails.svelte';
  import { startPolling, type Poller } from './polling';
  import { toProblem } from './problem';
  import Results, { type Entry } from './Results.svelte';
  import type { Generation } from './storage';

  type Output = components['schemas']['OutputResponse'];
  type Run = components['schemas']['RunResponse'];
  type Batch = components['schemas']['BatchResponse'];
  const finished = new Set(['completed', 'failed', 'cancelled', 'lost']);

  let {
    generation,
    characterId,
    specVersion,
    decided,
    vary,
  }: {
    generation: Generation;
    characterId: string;
    specVersion: number;
    decided?: () => void;
    vary?: (output: Output) => void;
  } = $props();

  let run = $state.raw<Run>();
  let batch = $state.raw<Batch>();
  let problem = $state.raw<Problem>();
  let poller: Poller | undefined;
  /** Why polling stopped without a finished answer, so the user can ask again. */
  let stopped = $state<'gave-up' | 'attention'>();
  const attention = new Set(['unknown_submission']);
  const needsAttention = (kind: string, value: Run | Batch) =>
    kind === 'run'
      ? attention.has((value as Run).status)
      : (value as Batch).items.some(
          (item) =>
            (item.run_status != null && attention.has(item.run_status)) ||
            item.submission === 'outcome_unknown',
        );

  $effect(() => {
    const { kind, id } = generation;
    run = batch = problem = stopped = undefined;
    poller = startPolling<Run | Batch>({
      read: (signal) =>
        kind === 'run'
          ? api.getRun(id, { signal })
          : api.getBatch(id, { signal }),
      done: (value) =>
        needsAttention(kind, value) ||
        (kind === 'run'
          ? finished.has((value as Run).status)
          : (value as Batch).state !== 'submitting' &&
            !(value as Batch).items.some(
              (item) =>
                item.run_status != null && !finished.has(item.run_status),
            )),
      onValue: (value) => {
        problem = undefined;
        stopped = needsAttention(kind, value) ? 'attention' : undefined;
        if (kind === 'run') run = value as Run;
        else batch = value as Batch;
      },
      onError: (failure) => {
        problem = toProblem(failure, 'Could not read the latest state');
      },
      onGiveUp: () => (stopped = 'gave-up'),
    });
    return () => poller?.stop();
  });
  onDestroy(() => poller?.stop());

  let entries = $derived<Entry[]>(
    generation.kind === 'run'
      ? [
          {
            key: generation.id,
            label: 'Single image',
            runId: run?.id ?? generation.id,
            status: run?.status,
            error: run?.error,
          },
        ]
      : (batch?.items ?? []).map((item) => ({
          key: String(item.index),
          label: `Variation ${item.index + 1}`,
          runId: item.run_id,
          unlinked: batch !== undefined && batch.character?.id !== characterId,
          status: item.run_status,
          error:
            item.error ??
            (item.submission === 'outcome_unknown'
              ? 'The submission outcome is unknown'
              : item.submission === 'failed'
                ? 'The submission failed'
                : undefined),
        })),
  );
</script>

<section aria-label={generation.kind === 'run' ? 'Single image' : 'Variations'}>
  <h3>
    {#if generation.kind === 'run'}Single image{:else}Variations{/if}
    <span class="id"
      >{generation.id}{#if generation.kind === 'batch'}
        · <a href={`#/batches/${encodeURIComponent(generation.id)}`}
          >batch detail</a
        >{/if}</span
    >
  </h3>
  {#if batch}<p>
      Batch state: {batch.state}. {batch.counts.submitted} of {batch.item_count} submitted.
    </p>{/if}
  {#if problem}<ProblemDetails {problem} />{/if}
  {#if stopped}
    <div class="stopped" role="status">
      <p>
        {#if stopped === 'attention'}
          A submission’s outcome is unknown, so checking has stopped. Reconcile
          it in <a href="#/jobs">Jobs</a>, then check again.
        {:else}
          Checking has stopped after repeated failures. Nothing is known about
          the latest state.
        {/if}
      </p>
      <Button onclick={() => poller?.refresh()}>Check again</Button>
    </div>
  {/if}
  <Results {entries} {characterId} {specVersion} {decided} {vary} />
</section>

<style>
  .stopped {
    margin-block: var(--space-3);
  }
  .id {
    font-size: var(--text-small);
    font-weight: normal;
    color: var(--muted);
    overflow-wrap: anywhere;
  }
</style>
