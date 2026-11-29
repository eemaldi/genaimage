<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../../lib/api/client';
  import type { components } from '../../lib/api/schema';
  import Button from '../../lib/ui/Button.svelte';
  import ProblemDetails, {
    type Problem,
  } from '../../lib/ui/ProblemDetails.svelte';
  import Select from '../../lib/ui/Select.svelte';
  import { dateTime, toProblem } from './problem';
  import SpecDiff from './SpecDiff.svelte';

  type SpecVersion = components['schemas']['SpecVersionResponse'];
  let {
    characterId,
    refreshKey,
    startFrom,
  }: {
    characterId: string;
    refreshKey: number;
    startFrom: (version: SpecVersion) => void;
  } = $props();
  const pageSize = 25;
  let versions = $state.raw<SpecVersion[]>([]);
  let cursor = $state<string | null>();
  let loading = $state(true);
  let problem = $state<Problem>();
  let from = $state('');
  let to = $state('');
  let controller: AbortController | undefined;
  let loaded = -1;

  async function load(next?: string) {
    controller?.abort();
    const current = (controller = new AbortController());
    loading = true;
    problem = undefined;
    try {
      const page = await api.listCharacterSpecs(
        characterId,
        { limit: pageSize, cursor: next },
        { signal: current.signal },
      );
      if (current.signal.aborted) return;
      versions = next ? [...versions, ...page.versions] : page.versions;
      cursor = page.next_cursor ?? null;
      if (!next) {
        to = String(versions[0]?.version ?? '');
        from = String(versions[1]?.version ?? '');
      }
    } catch (failure) {
      if (current.signal.aborted) return;
      problem = toProblem(failure, 'Could not load the spec versions');
    } finally {
      if (!current.signal.aborted) loading = false;
    }
  }

  $effect(() => {
    if (refreshKey === loaded) return;
    loaded = refreshKey;
    void load();
  });
  onMount(() => () => controller?.abort());

  const options = $derived(
    versions.map(({ version }) => ({
      value: String(version),
      label: `Version ${version}`,
    })),
  );
  const older = $derived(
    versions.find((item) => String(item.version) === from),
  );
  const newer = $derived(versions.find((item) => String(item.version) === to));
</script>

<section aria-labelledby="versions-heading">
  <h2 id="versions-heading">Version history</h2>
  {#if problem}<ProblemDetails {problem} />{/if}
  {#if loading && !versions.length}<p role="status">Loading versions…</p>{/if}
  {#if versions.length}
    <ol class="versions" aria-label="Spec versions, newest first">
      {#each versions as version (version.version)}
        <li>
          <strong>Version {version.version}</strong>
          <span
            >{dateTime(version.created_at)}{version.based_on == null
              ? ''
              : ` · based on version ${version.based_on}`}</span
          >
          {#if version.note}<span>“{version.note}”</span>{/if}
          <Button
            aria-label={`Start a new version from version ${version.version}`}
            onclick={() => startFrom(version)}
            >Start a new version from this</Button
          >
        </li>
      {/each}
    </ol>
    {#if cursor}<Button disabled={loading} onclick={() => load(cursor!)}
        >Show older versions</Button
      >{/if}
    {#if versions.length > 1}
      <h3>Compare two versions</h3>
      <div class="compare">
        <Select label="From" bind:value={from} {options} />
        <Select label="To" bind:value={to} {options} />
      </div>
      {#if older && newer}
        <SpecDiff
          before={older.spec}
          after={newer.spec}
          empty="These versions have the same content."
        />
      {/if}
    {/if}
  {:else if !loading && !problem}
    <p>No versions yet. Save the first one above.</p>
  {/if}
</section>

<style>
  .versions {
    list-style: none;
    padding: 0;
    display: grid;
    gap: var(--space-2);
  }
  li {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-3);
    align-items: center;
    padding: var(--space-2) var(--space-3);
    border: 1px solid var(--border);
    border-radius: var(--radius-control);
    background: var(--surface);
  }
  .compare {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-3);
  }
</style>
