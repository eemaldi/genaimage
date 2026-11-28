<script lang="ts">
  import { onMount, tick } from 'svelte';
  import {
    api,
    ApiProblemError,
    formatExactJson,
    supportsExactNumberWrites,
    type SubmitBatchRequest,
  } from '../../lib/api/client';
  import type { components } from '../../lib/api/schema';
  import Button from '../../lib/ui/Button.svelte';
  import Field from '../../lib/ui/Field.svelte';
  import ProblemDetails, {
    type Problem,
  } from '../../lib/ui/ProblemDetails.svelte';
  import { buildBatchBody, drawSeeds, type VariationSource } from './guided';
  import { clearPending, loadPending, savePending } from './storage';
  import { isDefinitive, toProblem } from './problem';

  type Preview = components['schemas']['BatchPreviewResponse'];
  type Batch = components['schemas']['BatchResponse'];
  type Reviewed = {
    source: VariationSource;
    body: Readonly<SubmitBatchRequest>;
    key: string;
    preview: Preview;
    created?: string;
  };

  let {
    characterId,
    source,
    onBatch,
  }: {
    characterId: string;
    source: VariationSource;
    onBatch: (batch: Batch) => void;
  } = $props();

  let countText = $state('4');
  let count = $derived(/^\d{1,2}$/.test(countText) ? Number(countText) : NaN);
  let countError = $derived(
    count >= 2 && count <= 24
      ? undefined
      : 'Enter a whole number from 2 to 24.',
  );
  let reviewed = $state.raw<Reviewed>();
  let previewing = $state(false);
  let creating = $state(false);
  let problem = $state<Problem>();
  let unsure = $state(false);
  let status = $state('');
  let heading = $state<HTMLElement>();
  let restored = $state.raw<{ key: string; body: SubmitBatchRequest }>();

  let current = $derived(
    reviewed?.source === source && reviewed.preview.item_count === count
      ? reviewed
      : undefined,
  );
  const text = (value: unknown) =>
    typeof value === 'string' ? value : formatExactJson(value, 0);

  onMount(() => {
    restored = loadPending<SubmitBatchRequest>(characterId, 'batch');
    void tick().then(() => heading?.focus());
  });

  async function preview(event: SubmitEvent) {
    event.preventDefault();
    if (previewing || countError) return;
    problem = undefined;
    status = '';
    reviewed = undefined;
    if (!supportsExactNumberWrites()) {
      problem = {
        title: 'This browser cannot send exact numbers',
        recovery: 'Update to a current Chromium, Firefox or Safari release.',
      };
      return;
    }
    previewing = true;
    try {
      const seeds = drawSeeds(source.seedParameter, count);
      const body = buildBatchBody(source, seeds);
      const result = await api.previewBatch(body);
      if (
        result.workflow_revision !== source.workflowRevision ||
        result.item_count !== count
      ) {
        problem = {
          title: 'The preview does not match the request',
          detail: `Expected ${count} items on revision ${source.workflowRevision}.`,
          recovery: 'Reload the page and set the variations up again.',
        };
        return;
      }
      reviewed = {
        source,
        body,
        key: crypto.randomUUID(),
        preview: result,
      };
      status = `Previewed ${result.item_count} items. Nothing has been created yet.`;
    } catch (failure) {
      problem = toProblem(failure, 'Could not preview the variations');
    } finally {
      previewing = false;
    }
  }

  async function send(body: SubmitBatchRequest, key: string) {
    creating = true;
    problem = undefined;
    unsure = false;
    savePending(characterId, 'batch', { key, body });
    try {
      const batch = await api.createBatch(body, key);
      clearPending(characterId, 'batch');
      restored = undefined;
      if (reviewed?.key === key) reviewed = { ...reviewed, created: batch.id };
      status = `Batch ${batch.id} was recorded as ${batch.state}. Images appear below only once ComfyUI confirms them.`;
      onBatch(batch);
    } catch (failure) {
      if (isDefinitive(failure)) {
        clearPending(characterId, 'batch');
        restored = undefined;
      } else unsure = true;
      problem =
        failure instanceof ApiProblemError &&
        failure.type === 'urn:genaimage:problem:workflow-changed'
          ? {
              ...failure.problem,
              recovery:
                'Nothing was created. The workflow changed after the preview; set the variations up again.',
            }
          : toProblem(failure, 'Could not create the variations');
    } finally {
      creating = false;
    }
  }

  function create() {
    const active = current;
    if (active && !active.created && !creating)
      void send(active.body, active.key);
  }

  const shared = $derived.by(() => {
    const items = current?.preview.items ?? [];
    if (!items.length) return { rows: [], differing: [] as string[] };
    const names = Object.keys(items[0].effective_parameters);
    const differing = names.filter((name) =>
      items.some(
        (item) =>
          text(item.effective_parameters[name]) !==
          text(items[0].effective_parameters[name]),
      ),
    );
    return {
      rows: names.filter((name) => !differing.includes(name)),
      differing,
    };
  });
</script>

<section aria-labelledby="variations-heading">
  <h2 id="variations-heading" tabindex="-1" bind:this={heading}>
    Make variations
  </h2>
  <p>
    Each variation runs the same pinned workflow revision <code
      >{source.workflowRevision}</code
    >
    with a different seed. Origin: {source.origin}. Variations are not linked to
    the character automatically, because batches carry no character link; you
    judge them against the current spec version below.
  </p>
  {#if restored}
    <section class="notice" aria-labelledby="restored-batch">
      <h3 id="restored-batch">An earlier batch did not finish</h3>
      <p>
        A batch of {restored.body.max_items} items was sent but its outcome is unknown.
        Retrying sends the same request with the same Idempotency-Key.
      </p>
      <Button
        onclick={() => send(restored!.body, restored!.key)}
        disabled={creating}>Retry the same batch</Button
      >
      <Button
        onclick={() => {
          clearPending(characterId, 'batch');
          restored = undefined;
        }}>Discard it</Button
      >
    </section>
  {/if}
  <form onsubmit={preview}>
    <Field
      label="Number of variations"
      error={countError}
      hint="Seeds are chosen in your browser and shown in the preview."
    >
      {#snippet children(attrs)}
        <input
          {...attrs}
          class="ui-control"
          type="text"
          inputmode="numeric"
          bind:value={countText}
        />
      {/snippet}
    </Field>
    <Button type="submit" disabled={previewing}
      >{previewing ? 'Previewing…' : 'Preview every item'}</Button
    >
  </form>
  <p role="status">{status}</p>
  {#if problem}<ProblemDetails {problem} />{/if}
  {#if current}
    <h3>Preview of {current.preview.item_count} items</h3>
    <h4>Shared by every item</h4>
    <dl class="shared">
      {#each shared.rows as name (name)}
        <dt>{name}</dt>
        <dd>{text(current.preview.items[0].effective_parameters[name])}</dd>
      {/each}
    </dl>
    {#if current.preview.inherited_inputs?.length}
      <p>
        {current.preview.inherited_inputs.length} workflow inputs are inherited unchanged
        by every item.
      </p>
    {/if}
    <table>
      <caption>Values that differ between items</caption>
      <thead>
        <tr
          ><th scope="col">Item</th>{#each shared.differing as name (name)}<th
              scope="col">{name}</th
            >{/each}</tr
        >
      </thead>
      <tbody>
        {#each current.preview.items as item (item.index)}
          <tr>
            <th scope="row">{item.index + 1}</th>
            {#each shared.differing as name (name)}<td class="value"
                >{text(item.effective_parameters[name])}</td
              >{/each}
          </tr>
        {/each}
      </tbody>
    </table>
    <p>
      Batches take no checkpoint profile, so any profile values are sent as
      explicit values and shown above.
    </p>
    <Button
      variant="primary"
      onclick={create}
      disabled={creating || !!current.created}
      >{current.created
        ? 'Created'
        : unsure
          ? 'Retry with the same key'
          : `Create ${current.preview.item_count} variations`}</Button
    >
    {#if unsure}<p role="status">
        The outcome is unknown. Retrying re-sends the identical request with the
        same Idempotency-Key.
      </p>{/if}
  {/if}
</section>

<style>
  section {
    border: 1px solid var(--border);
    border-radius: var(--radius-panel);
    padding: var(--space-4);
    margin-block: var(--space-4);
    background: var(--surface);
  }
  form {
    display: flex;
    gap: var(--space-3);
    align-items: end;
    flex-wrap: wrap;
  }
  .shared {
    display: grid;
    grid-template-columns: max-content 1fr;
    gap: var(--space-1) var(--space-3);
    font-family: var(--font-code);
  }
  .shared dd {
    margin: 0;
    overflow-wrap: anywhere;
    white-space: pre-wrap;
  }
  table {
    border-collapse: collapse;
    margin-block: var(--space-3);
  }
  th,
  td {
    text-align: start;
    padding: var(--space-1) var(--space-3);
    border-block-end: 1px solid var(--border);
  }
  .value {
    font-family: var(--font-code);
  }
</style>
