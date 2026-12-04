<script lang="ts">
  import { onMount } from 'svelte';
  import { api, type CreateCharacterRequest } from '../../lib/api/client';
  import type { components } from '../../lib/api/schema';
  import Button from '../../lib/ui/Button.svelte';
  import Input from '../../lib/ui/Input.svelte';
  import ProblemDetails, {
    type Problem,
  } from '../../lib/ui/ProblemDetails.svelte';
  import { navigateHash } from '../../navigation';
  import { createKeys } from './keys';
  import { dateTime, isDefinitive, toProblem } from './problem';

  type Character = components['schemas']['CharacterResponse'];
  const pageSize = 25;
  const keys = createKeys('character:create');
  let characters = $state.raw<Character[]>([]);
  let cursor = $state<string | null>();
  let loading = $state(true);
  let listProblem = $state<Problem>();
  let name = $state('');
  let summary = $state('');
  let creating = $state(false);
  let createProblem = $state<Problem>();
  let unsure = $state(false);
  let nameError = $state<string>();
  let controller: AbortController | undefined;

  async function load(next?: string) {
    controller?.abort();
    const current = (controller = new AbortController());
    loading = true;
    listProblem = undefined;
    try {
      const page = await api.listCharacters(
        { limit: pageSize, cursor: next },
        { signal: current.signal },
      );
      if (current.signal.aborted) return;
      characters = next ? [...characters, ...page.characters] : page.characters;
      cursor = page.next_cursor ?? null;
    } catch (failure) {
      if (current.signal.aborted) return;
      listProblem = toProblem(failure, 'Could not load characters');
    } finally {
      if (!current.signal.aborted) loading = false;
    }
  }
  onMount(() => {
    void load();
    return () => controller?.abort();
  });

  function request(): CreateCharacterRequest {
    return summary
      ? {
          name,
          spec: { summary, elements: [], palette: [], views: [] },
        }
      : { name };
  }

  async function create(event: SubmitEvent) {
    event.preventDefault();
    if (creating) return;
    nameError = name.trim() ? undefined : 'Enter a name for the character.';
    if (nameError) return;
    const body = request();
    // The same reviewed request keeps its key until the outcome is definitive.
    const key = keys.next(JSON.stringify(body));
    creating = true;
    createProblem = undefined;
    unsure = false;
    try {
      const created = await api.createCharacter(body, key);
      keys.settle();
      navigateHash(`#/characters/${encodeURIComponent(created.character.id)}`);
    } catch (failure) {
      if (isDefinitive(failure)) keys.settle();
      else unsure = true;
      createProblem = toProblem(failure, 'Could not create the character');
    } finally {
      creating = false;
    }
  }
  import './characters.css';
</script>

<div class="characters">
  <h1>Characters</h1>
  <p class="page-intro">
    A character keeps its spec versions, reference images and approvals. Choose
    one to see the whole pipeline, or ask the assistant to work with it for you.
  </p>

  <section aria-labelledby="new-character">
    <h2 id="new-character">New character</h2>
    <form onsubmit={create}>
      <Input
        label="Name"
        bind:value={name}
        error={nameError}
        maxlength={200}
        hint="Required. One line; you can write the full spec afterwards."
      />
      <Input
        label="Summary (optional)"
        bind:value={summary}
        multiline
        rows={3}
        hint="Becomes spec version 1. Leave it empty to write the spec on the next page."
      />
      <Button type="submit" variant="primary" disabled={creating}
        >{unsure ? 'Retry with the same key' : 'Create character'}</Button
      >
    </form>
    {#if createProblem}<ProblemDetails problem={createProblem} />{/if}
    {#if unsure}
      <p role="status">
        The outcome is unknown. Retrying sends the same request with the same
        Idempotency-Key, so it can never create a second character.
      </p>
    {/if}
  </section>

  <section aria-labelledby="all-characters">
    <h2 id="all-characters">All characters</h2>
    {#if listProblem}<ProblemDetails problem={listProblem} />
      <Button onclick={() => load()}>Try again</Button>{/if}
    {#if loading && !characters.length}<p role="status">
        Loading characters…
      </p>{/if}
    {#if characters.length}
      <ul class="cards" aria-label="Characters">
        {#each characters as character (character.id)}
          <li>
            <a href={`#/characters/${encodeURIComponent(character.id)}`}
              >{character.name}</a
            >
            <span
              >{character.latest_spec_version == null
                ? 'No spec yet'
                : `Spec version ${character.latest_spec_version}`}
              · created {dateTime(character.created_at)}</span
            >
          </li>
        {/each}
      </ul>
      {#if cursor}<Button disabled={loading} onclick={() => load(cursor!)}
          >Show more characters</Button
        >{/if}
    {:else if !loading && !listProblem}
      <p>No characters yet. Create one above.</p>
    {/if}
  </section>
</div>

<style>
  form {
    display: grid;
    gap: var(--space-3);
    max-width: 38rem;
    justify-items: start;
  }
  form :global(.ui-field) {
    width: 100%;
  }
  .cards {
    list-style: none;
    padding: 0;
    display: grid;
    gap: var(--space-2);
  }
  .cards li {
    display: grid;
    gap: var(--space-1);
    padding: var(--space-3);
    border: 1px solid var(--border);
    border-radius: var(--radius-control);
    background: var(--surface);
  }
  .cards span {
    color: var(--muted);
    font-size: var(--text-small);
  }
</style>
