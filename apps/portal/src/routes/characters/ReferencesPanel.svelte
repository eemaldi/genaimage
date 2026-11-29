<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import { api } from '../../lib/api/client';
  import type { components } from '../../lib/api/schema';
  import Button from '../../lib/ui/Button.svelte';
  import Input from '../../lib/ui/Input.svelte';
  import ProblemDetails, {
    type Problem,
  } from '../../lib/ui/ProblemDetails.svelte';
  import Select from '../../lib/ui/Select.svelte';
  import ImageField from '../generate/ImageField.svelte';
  import { createKeys } from './keys';
  import { dateTime, isDefinitive, toProblem } from './problem';

  type Reference = components['schemas']['ReferenceResponse'];
  type Role = components['schemas']['ReferenceRole'];
  let { characterId }: { characterId: string } = $props();

  const uid = $props.id();
  const pageSize = 50;
  const keys = createKeys(untrack(() => `${characterId}:reference`));
  const roles: { value: Role; label: string }[] = [
    { value: 'reference', label: 'Reference: a look to match' },
    { value: 'sketch', label: 'Sketch: a drawing to develop' },
    { value: 'mask', label: 'Mask: an area to repaint' },
  ];
  let references = $state.raw<Reference[]>([]);
  let cursor = $state<string | null>();
  let showRemoved = $state(false);
  let loading = $state(true);
  let problem = $state<Problem>();
  let uploadId = $state('');
  let role = $state<Role>('reference');
  let note = $state('');
  let uploadMessage = $state('');
  let adding = $state(false);
  let addProblem = $state<Problem>();
  let unsure = $state(false);
  let status = $state('');
  let confirming = $state<string>();
  let removing = $state('');
  let removeProblem = $state<Problem>();
  let controller: AbortController | undefined;

  async function load(next?: string) {
    controller?.abort();
    const current = (controller = new AbortController());
    loading = true;
    problem = undefined;
    try {
      const page = await api.listCharacterReferences(
        characterId,
        { include_removed: showRemoved, limit: pageSize, cursor: next },
        { signal: current.signal },
      );
      if (current.signal.aborted) return;
      references = next ? [...references, ...page.references] : page.references;
      cursor = page.next_cursor ?? null;
    } catch (failure) {
      if (!current.signal.aborted)
        problem = toProblem(failure, 'Could not load the references');
    } finally {
      if (!current.signal.aborted) loading = false;
    }
  }
  $effect(() => {
    void showRemoved;
    void load();
  });
  onMount(() => () => controller?.abort());

  async function add(event: SubmitEvent) {
    event.preventDefault();
    if (adding || !uploadId) return;
    const body = { upload_id: uploadId, role, ...(note ? { note } : {}) };
    const key = keys.next(JSON.stringify(body));
    adding = true;
    addProblem = undefined;
    unsure = false;
    try {
      const added = await api.addCharacterReference(characterId, body, key);
      keys.settle();
      status = `Attached the ${added.role} image. It is not used by any generation unless you choose it.`;
      uploadId = '';
      note = '';
      await load();
    } catch (failure) {
      if (isDefinitive(failure)) keys.settle();
      else unsure = true;
      addProblem = toProblem(failure, 'Could not attach the image');
    } finally {
      adding = false;
    }
  }

  async function remove(reference: Reference) {
    removing = reference.id;
    removeProblem = undefined;
    try {
      const removed = await api.removeCharacterReference(
        characterId,
        reference.id,
      );
      references = references.map((item) =>
        item.id === removed.id ? removed : item,
      );
      if (!showRemoved)
        references = references.filter((item) => !item.removed_at);
      status = 'Removed the reference. The record is kept and can be shown.';
      confirming = undefined;
    } catch (failure) {
      removeProblem = toProblem(failure, 'Could not remove the reference');
    } finally {
      removing = '';
    }
  }
</script>

<h2>Reference images</h2>
<p>
  References are images you attach to this character. A generation uses one only
  when you choose it on the Generate tab. Removing one keeps its record.
</p>

<form onsubmit={add}>
  <h3>Attach an image</h3>
  <ImageField
    id={`${uid}-upload`}
    label="Image"
    required
    value={uploadId || undefined}
    change={(id) => (uploadId = id)}
    status={(message) => (uploadMessage = message ?? '')}
  />
  {#if uploadMessage}<p role="status">{uploadMessage}</p>{/if}
  <Select label="Role" bind:value={role} options={roles} />
  <Input label="Note (optional)" bind:value={note} maxlength={1000} />
  <Button type="submit" variant="primary" disabled={adding || !uploadId}
    >{unsure ? 'Retry with the same key' : 'Attach to the character'}</Button
  >
  {#if unsure}<p role="status">
      The outcome is unknown. Retrying re-sends the identical request with the
      same Idempotency-Key.
    </p>{/if}
  {#if addProblem}<ProblemDetails problem={addProblem} />{/if}
</form>
<p role="status">{status}</p>

<h3>Attached images</h3>
<label
  ><input type="checkbox" bind:checked={showRemoved} /> Show removed references</label
>
{#if problem}<ProblemDetails {problem} />{/if}
{#if removeProblem}<ProblemDetails problem={removeProblem} />{/if}
{#if loading && !references.length}<p role="status">Loading references…</p>{/if}
{#if references.length}
  <ul class="refs" aria-label="References">
    {#each references as reference (reference.id)}
      <li class:removed={!!reference.removed_at}>
        <strong>{reference.role}</strong>
        <span>added {dateTime(reference.added_at)}</span>
        <code>{reference.upload_id}</code>
        {#if reference.note}<span>“{reference.note}”</span>{/if}
        {#if reference.removed_at}
          <span>Removed {dateTime(reference.removed_at)}</span>
        {:else if confirming === reference.id}
          <span>Remove this reference? Its record is kept.</span>
          <Button
            variant="primary"
            disabled={removing === reference.id}
            aria-label={`Confirm removing the ${reference.role} reference`}
            onclick={() => remove(reference)}>Remove</Button
          >
          <Button onclick={() => (confirming = undefined)}>Keep</Button>
        {:else}
          <Button
            aria-label={`Remove the ${reference.role} reference ${reference.upload_id.slice(0, 19)}`}
            onclick={() => (confirming = reference.id)}>Remove…</Button
          >
        {/if}
      </li>
    {/each}
  </ul>
  {#if cursor}<Button disabled={loading} onclick={() => load(cursor!)}
      >Show more</Button
    >{/if}
{:else if !loading && !problem}
  <p>No references attached.</p>
{/if}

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
  .refs {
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
  li.removed {
    opacity: 0.7;
  }
  code {
    overflow-wrap: anywhere;
  }
</style>
