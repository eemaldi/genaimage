<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../../lib/api/client';
  import type { components } from '../../lib/api/schema';
  import Button from '../../lib/ui/Button.svelte';
  import ProblemDetails, {
    type Problem,
  } from '../../lib/ui/ProblemDetails.svelte';
  import { dateTime, toProblem } from './problem';

  type Run = components['schemas']['RunResponse'];
  let { characterId }: { characterId: string } = $props();
  const pageSize = 25;
  let runs = $state.raw<Run[]>([]);
  let cursor = $state<string | null>();
  let loading = $state(true);
  let problem = $state<Problem>();
  let controller: AbortController | undefined;

  async function load(next?: string) {
    controller?.abort();
    const current = (controller = new AbortController());
    loading = true;
    problem = undefined;
    try {
      const page = await api.listCharacterRuns(
        characterId,
        { limit: pageSize, cursor: next },
        { signal: current.signal },
      );
      if (current.signal.aborted) return;
      runs = next ? [...runs, ...page.runs] : page.runs;
      cursor = page.next_cursor ?? null;
    } catch (failure) {
      if (!current.signal.aborted)
        problem = toProblem(failure, 'Could not load the linked runs');
    } finally {
      if (!current.signal.aborted) loading = false;
    }
  }
  onMount(() => {
    void load();
    return () => controller?.abort();
  });
</script>

<h2>Linked runs</h2>
<p>
  Runs submitted with this character, including its linked variation batches.
  Older unlinked batches appear in <a href="#/jobs">Jobs</a>.
</p>
{#if problem}<ProblemDetails {problem} />{/if}
{#if loading && !runs.length}<p role="status">Loading runs…</p>{/if}
{#if runs.length}
  <table>
    <caption>Runs linked to this character, newest first</caption>
    <thead>
      <tr
        ><th scope="col">Run</th><th scope="col">Status</th><th scope="col"
          >Spec version</th
        ><th scope="col">Workflow</th><th scope="col">Created</th></tr
      >
    </thead>
    <tbody>
      {#each runs as run (run.id)}
        <tr>
          <th scope="row"
            ><a href={`#/runs/${encodeURIComponent(run.id)}`}>{run.id}</a></th
          >
          <td>{run.status}</td>
          <td>{run.character?.spec_version ?? ''}</td>
          <td>{run.workflow_id}</td>
          <td>{dateTime(run.created_at)}</td>
        </tr>
      {/each}
    </tbody>
  </table>
  {#if cursor}<Button disabled={loading} onclick={() => load(cursor!)}
      >Show more runs</Button
    >{/if}
{:else if !loading && !problem}
  <p>No runs are linked to this character yet.</p>
{/if}

<style>
  table {
    border-collapse: collapse;
    width: 100%;
  }
  th,
  td {
    text-align: start;
    padding: var(--space-1) var(--space-3);
    border-block-end: 1px solid var(--border);
    overflow-wrap: anywhere;
  }
</style>
