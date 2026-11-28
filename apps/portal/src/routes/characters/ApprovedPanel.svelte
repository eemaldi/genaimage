<script lang="ts">
  import { api } from '../../lib/api/client';
  import type { components } from '../../lib/api/schema';
  import Button from '../../lib/ui/Button.svelte';
  import ProblemDetails, {
    type Problem,
  } from '../../lib/ui/ProblemDetails.svelte';
  import Select from '../../lib/ui/Select.svelte';
  import OutputTile from './OutputTile.svelte';
  import { toProblem } from './problem';

  type Item = components['schemas']['CharacterOutputResponse'];
  let {
    characterId,
    latestVersion,
    refreshKey,
  }: { characterId: string; latestVersion?: number; refreshKey: number } =
    $props();

  const pageSize = 24;
  let scope = $state<'current' | 'all'>('current');
  let items = $state.raw<Item[]>([]);
  let cursor = $state<string | null>();
  let loading = $state(false);
  let problem = $state<Problem>();
  let controller: AbortController | undefined;

  async function load(next?: string) {
    controller?.abort();
    const current = (controller = new AbortController());
    loading = true;
    problem = undefined;
    try {
      const page = await api.listCharacterOutputs(
        characterId,
        {
          state: 'approved',
          spec_version: scope === 'current' ? latestVersion : undefined,
          limit: pageSize,
          cursor: next,
        },
        { signal: current.signal },
      );
      if (current.signal.aborted) return;
      items = next ? [...items, ...page.outputs] : page.outputs;
      cursor = page.next_cursor ?? null;
    } catch (failure) {
      if (!current.signal.aborted)
        problem = toProblem(failure, 'Could not load the approved outputs');
    } finally {
      if (!current.signal.aborted) loading = false;
    }
  }

  // Reload when a decision is recorded elsewhere, the scope changes or a new version is saved.
  $effect(() => {
    void [refreshKey, scope, latestVersion];
    void load();
    return () => controller?.abort();
  });
</script>

<h2>Approved outputs</h2>
<Select
  label="Show approvals"
  bind:value={scope}
  options={[
    {
      value: 'current',
      label:
        latestVersion === undefined
          ? 'Current spec version'
          : `Against the current spec (version ${latestVersion})`,
    },
    { value: 'all', label: 'Against any version' },
  ]}
/>
{#if problem}<ProblemDetails {problem} />{/if}
{#if loading && !items.length}<p role="status">
    Loading approved outputs…
  </p>{/if}
{#if items.length}
  <ul class="grid" aria-label="Approved outputs">
    {#each items as item (item.output.id)}
      <li>
        <OutputTile
          output={item.output}
          label={`Output ${item.output.id}`}
          {characterId}
          specVersion={latestVersion ?? item.decision.spec_version}
          decision={item.decision}
          decided={() => void load()}
        />
      </li>
    {/each}
  </ul>
  {#if cursor}<Button disabled={loading} onclick={() => load(cursor!)}
      >Show more</Button
    >{/if}
{:else if !loading && !problem}
  <p>
    {scope === 'current'
      ? 'No outputs are approved against the current spec version.'
      : 'No outputs are approved yet.'}
  </p>
{/if}

<style>
  .grid {
    list-style: none;
    padding: 0;
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(15rem, 1fr));
    gap: var(--space-3);
  }
</style>
