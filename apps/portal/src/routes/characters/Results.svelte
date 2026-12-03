<script lang="ts">
  import { onDestroy } from 'svelte';
  import { SvelteMap, SvelteSet } from 'svelte/reactivity';
  import { api } from '../../lib/api/client';
  import type { components } from '../../lib/api/schema';
  import Button from '../../lib/ui/Button.svelte';
  import ProblemDetails, {
    type Problem,
  } from '../../lib/ui/ProblemDetails.svelte';
  import OutputTile from './OutputTile.svelte';
  import { toProblem } from './problem';

  type Output = components['schemas']['OutputResponse'];
  type Status = components['schemas']['RunStatus'];
  export type Entry = {
    key: string;
    label: string;
    runId?: string | null;
    status?: Status | null;
    error?: string | null;
    /** The batch was not linked to this character. */
    unlinked?: boolean;
  };

  let {
    entries,
    characterId,
    specVersion,
    decided,
    vary,
  }: {
    entries: Entry[];
    characterId: string;
    specVersion: number;
    decided?: () => void;
    vary?: (output: Output) => void;
  } = $props();

  const step = 12;
  const pageLimit = 50;
  const maxPages = 10;
  const truncated = new SvelteSet<string>();
  const outputs = new SvelteMap<string, Output[]>();
  const problems = new SvelteMap<string, Problem>();
  // Not reactive: a failed run must never re-trigger its own request.
  // eslint-disable-next-line svelte/prefer-svelte-reactivity
  const requested = new Set<string>();
  const controller = new AbortController();
  let visible = $state(step);
  onDestroy(() => controller.abort());

  const labels: Record<Status, string> = {
    created: 'Created',
    submitting: 'Submitting',
    unknown_submission: 'Outcome unknown: reconcile it in Jobs',
    queued: 'Queued',
    running: 'Running',
    completed: 'Completed',
    failed: 'Failed',
    cancelling: 'Cancelling',
    cancelled: 'Cancelled',
    lost: 'Lost: ComfyUI no longer knows it, so its outcome is unknown',
  };

  /** Follows the cursor; past `maxPages` pages the cap is stated, never hidden. */
  async function collect(run: string): Promise<Output[]> {
    const all: Output[] = [];
    let cursor: string | undefined;
    for (let page = 0; page < maxPages; page++) {
      const result = await api.listOutputs(
        { run, limit: pageLimit, cursor },
        { signal: controller.signal },
      );
      all.push(...result.outputs);
      if (!result.next_cursor) return all;
      cursor = result.next_cursor;
    }
    truncated.add(run);
    return all;
  }

  function request(run: string) {
    requested.add(run);
    problems.delete(run);
    collect(run)
      .then((all) => outputs.set(run, all))
      .catch((failure: unknown) => {
        if (controller.signal.aborted) return;
        // The run stays requested: only the user's "Try again" asks once more.
        problems.set(
          run,
          toProblem(failure, `Could not load outputs of ${run}`),
        );
      });
  }

  // Only a run the backend reports as completed can have outputs worth showing.
  $effect(() => {
    for (const entry of entries) {
      const run = entry.runId;
      if (!run || entry.status !== 'completed' || requested.has(run)) continue;
      request(run);
    }
  });

  let tiles = $derived(
    entries.flatMap((entry) =>
      (entry.runId ? (outputs.get(entry.runId) ?? []) : []).map(
        (output, index, all) => ({
          key: output.id,
          output,
          unlinked: entry.unlinked,
          label:
            all.length > 1 ? `${entry.label}, image ${index + 1}` : entry.label,
        }),
      ),
    ),
  );
  let confirmed = $derived(
    entries.filter(
      (entry) =>
        entry.runId && entry.status === 'completed' && outputs.has(entry.runId),
    ),
  );
</script>

<ul class="entries" aria-label="Runs">
  {#each entries as entry (entry.key)}
    <li>
      <strong>{entry.label}</strong>:
      {entry.status ? labels[entry.status] : 'Waiting for the server'}
      {#if entry.runId}· <a href={`#/runs/${encodeURIComponent(entry.runId)}`}
          >run detail</a
        >{/if}
      {#if entry.error}<span class="error"> · {entry.error}</span>{/if}
      {#if entry.runId && entry.status === 'completed' && outputs.has(entry.runId) && !outputs.get(entry.runId)?.length}
        <span class="error">
          · Completed, but the server lists no outputs for this run.</span
        >
      {/if}
      {#if entry.runId && truncated.has(entry.runId)}
        <span class="error">
          · Only the first {maxPages * pageLimit} outputs of this run are shown.</span
        >
      {/if}
      {#if entry.runId && problems.has(entry.runId)}
        <ProblemDetails problem={problems.get(entry.runId)!} />
        <Button onclick={() => request(entry.runId!)}>Try again</Button>
      {/if}
    </li>
  {/each}
</ul>
<p role="status" class="visually-hidden">
  {confirmed.length} of {entries.length} runs have confirmed outputs.
</p>
{#if tiles.length}
  <ul class="grid" aria-label="Confirmed outputs">
    {#each tiles.slice(0, visible) as tile (tile.key)}
      <li>
        <OutputTile
          output={tile.output}
          label={tile.label}
          {characterId}
          {specVersion}
          {vary}
          unlinked={tile.unlinked}
          decided={() => decided?.()}
        />
      </li>
    {/each}
  </ul>
  {#if tiles.length > visible}
    <Button onclick={() => (visible += step)}
      >Show more ({tiles.length - visible} remaining)</Button
    >
  {/if}
{/if}

<style>
  .entries {
    padding-inline-start: var(--space-4);
  }
  .error {
    color: var(--danger);
  }
  .grid {
    list-style: none;
    padding: 0;
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(15rem, 1fr));
    gap: var(--space-3);
  }
</style>
