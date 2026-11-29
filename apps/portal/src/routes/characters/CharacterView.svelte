<script lang="ts">
  import { onMount } from 'svelte';
  import { SvelteSet } from 'svelte/reactivity';
  import { api } from '../../lib/api/client';
  import type { components } from '../../lib/api/schema';
  import Button from '../../lib/ui/Button.svelte';
  import ProblemDetails, {
    type Problem,
  } from '../../lib/ui/ProblemDetails.svelte';
  import Tabs from '../../lib/ui/Tabs.svelte';
  import ApprovedPanel from './ApprovedPanel.svelte';
  import GeneratePanel from './GeneratePanel.svelte';
  import ReferencesPanel from './ReferencesPanel.svelte';
  import RunsPanel from './RunsPanel.svelte';
  import SpecPanel from './SpecPanel.svelte';
  import { dateTime, toProblem } from './problem';
  import './characters.css';

  type Character = components['schemas']['CharacterResponse'];
  type SpecVersion = components['schemas']['SpecVersionResponse'];

  let { id }: { id: string } = $props();
  let character = $state.raw<Character>();
  let latest = $state.raw<SpecVersion>();
  let problem = $state<Problem>();
  let loading = $state(true);
  let tab = $state('spec');
  let decisions = $state(0);
  const opened = new SvelteSet<string>(['spec']);
  const tabs = [
    { id: 'spec', label: 'Spec' },
    { id: 'references', label: 'References' },
    { id: 'generate', label: 'Generate' },
    { id: 'approved', label: 'Approved' },
    { id: 'runs', label: 'Runs' },
  ];
  let controller: AbortController | undefined;

  $effect(() => {
    opened.add(tab);
  });

  async function load() {
    controller?.abort();
    const current = (controller = new AbortController());
    loading = true;
    problem = undefined;
    try {
      const found = await api.getCharacter(id, { signal: current.signal });
      const version =
        found.latest_spec_version == null
          ? undefined
          : await api.getCharacterSpec(id, found.latest_spec_version, {
              signal: current.signal,
            });
      if (current.signal.aborted) return;
      character = found;
      latest = version;
    } catch (failure) {
      if (current.signal.aborted) return;
      problem = toProblem(failure, 'Could not load the character');
    } finally {
      if (!current.signal.aborted) loading = false;
    }
  }
  onMount(() => {
    void load();
    return () => controller?.abort();
  });

  /** A newer snapshot never gives way to an older one. */
  function saved(version: SpecVersion) {
    if (!latest || version.version > latest.version) latest = version;
  }
</script>

<div class="characters">
  <p><a href="#/characters">All characters</a></p>
  {#if loading && !character}
    <h1>Character</h1>
    <p role="status">Loading character…</p>
  {:else if problem}
    <h1>Character</h1>
    <ProblemDetails {problem} />
    <Button onclick={load}>Try again</Button>
  {:else if character}
    <h1>{character.name}</h1>
    <p>
      {latest ? `Spec version ${latest.version}` : 'No spec yet'} · created {dateTime(
        character.created_at,
      )} · <code>{character.id}</code>
    </p>
    <Tabs label="Character sections" {tabs} bind:value={tab}>
      {#snippet children(current)}
        {#if opened.has(current.id)}
          {#if current.id === 'spec'}
            <SpecPanel character={character!} {latest} {saved} />
          {:else if current.id === 'references'}
            <ReferencesPanel characterId={character!.id} />
          {:else if current.id === 'generate'}
            <GeneratePanel
              character={character!}
              {latest}
              decided={() => decisions++}
              editSpec={() => (tab = 'spec')}
            />
          {:else if current.id === 'approved'}
            <ApprovedPanel
              characterId={character!.id}
              latestVersion={latest?.version}
              refreshKey={decisions}
            />
          {:else}
            <RunsPanel characterId={character!.id} />
          {/if}
        {/if}
      {/snippet}
    </Tabs>
  {/if}
</div>
