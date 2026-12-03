<script lang="ts">
  import { onMount, tick, untrack } from 'svelte';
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
  import InheritedList from './InheritedList.svelte';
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
    /** Absent when only an unsettled batch from an earlier visit needs attention. */
    source?: VariationSource;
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
  let status = $state('');
  let heading = $state<HTMLElement>();
  // An unsettled batch: nothing else may be previewed or sent until it is retried or discarded.
  let restored = $state.raw<
    { key: string; body: SubmitBatchRequest } | undefined
  >(
    loadPending<SubmitBatchRequest>(
      untrack(() => characterId),
      'batch',
    ),
  );

  let current = $derived(
    !!source &&
      reviewed?.source === source &&
      reviewed.preview.item_count === count
      ? reviewed
      : undefined,
  );
  const text = (value: unknown) =>
    typeof value === 'string' ? value : formatExactJson(value, 0);

  onMount(() => {
    void tick().then(() => heading?.focus());
  });

  async function preview(event: SubmitEvent) {
    event.preventDefault();
    if (!source || previewing || creating || restored || countError) return;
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
      const sent = source;
      const expected = count;
      const seeds = drawSeeds(sent.seedParameter, expected);
      const body = buildBatchBody(sent, seeds);
      const result = await api.previewBatch(body);
      if (
        result.workflow_revision !== sent.workflowRevision ||
        result.item_count !== expected
      ) {
        problem = {
          title: 'The preview does not match the request',
          detail: `Expected ${expected} items on revision ${sent.workflowRevision}.`,
          recovery: 'Reload the page and set the variations up again.',
        };
        return;
      }
      reviewed = {
        source: sent,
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
    // Never overwrite an unsettled slot with a different request.
    if (restored && restored.key !== key) return;
    creating = true;
    problem = undefined;
    restored = { key, body };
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
      }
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
    if (active && !active.created && !creating && !restored)
      void send(active.body, active.key);
  }

  const sourceOf = (from: VariationSource, name: string) =>
    name === from.seedParameter.name
      ? from.seedSource
      : (from.sources[name] ?? from.unrecordedSource);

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

{#if source || restored}
  <section aria-labelledby="variations-heading">
    <h2 id="variations-heading" tabindex="-1" bind:this={heading}>
      Make variations
    </h2>
    {#if source}
      <p>
        Each variation runs the same pinned workflow revision <code
          >{source.workflowRevision}</code
        >
        with a different seed. Origin: {source.origin}. {#if source.character}They
          are linked to this character, spec version {source.character
            .specVersion}.{:else}They are not linked to this character, because
          the run they vary recorded no character link.{/if}
      </p>
    {/if}
    {#if restored}
      <section class="notice" aria-labelledby="restored-batch">
        <h3 id="restored-batch">
          {creating ? 'Creating the batch' : 'A batch did not finish'}
        </h3>
        <p>
          A batch of {restored.body.max_items} items
          {creating ? 'is being sent' : 'was sent but its outcome is unknown'}.
          Until it is settled, nothing else can be previewed or sent. Retrying
          sends the same request with the same Idempotency-Key.
        </p>
        <div class="actions">
          <Button
            onclick={() => send(restored!.body, restored!.key)}
            disabled={creating}>Retry the same request</Button
          >
          <Button
            disabled={creating}
            onclick={() => {
              clearPending(characterId, 'batch');
              restored = undefined;
            }}>Discard it</Button
          >
        </div>
      </section>
    {/if}
    {#if source}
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
        <Button type="submit" disabled={previewing || creating || !!restored}
          >{previewing ? 'Previewing…' : 'Preview every item'}</Button
        >
      </form>
    {/if}
    <p role="status">{status}</p>
    {#if problem}<ProblemDetails {problem} />{/if}
    {#if current}
      <h3>Preview of {current.preview.item_count} items</h3>
      <dl class="facts">
        <dt>Workflow</dt>
        <dd>
          <code>{current.source.workflow}</code>, revision
          <code>{current.source.workflowRevision}</code>
        </dd>
        <dt>Character</dt>
        <dd>
          {#if current.source.character}<code
              >{current.source.character.id}</code
            >, spec version {current.source.character.specVersion}{:else}Not
            linked{/if}
        </dd>
        <dt>Layout</dt>
        <dd>{current.source.layout ?? 'None'}</dd>
        {#if current.source.profile}
          <dt>Checkpoint profile</dt>
          <dd>
            {current.source.profile.label} ({current.source.profile.id}),
            revision
            {current.source.profile.revision}.
            {#if current.source.profile.unused}
              You overrode all of its values, so none of them is used.
            {:else if current.source.profile.revision === 'unknown'}
              The profile revision is unknown, so no profile link is sent; its
              values are sent as explicit values.
            {:else}
              Its values are also sent as explicit values.
            {/if}
          </dd>
        {/if}
      </dl>
      {#if current.source.recordedOnly}
        <p>
          Runs do not record the layout or checkpoint profile that set their
          values, so the values are shown as the run recorded them.
        </p>
      {/if}
      <table>
        <caption>Shared by every item</caption>
        <thead>
          <tr
            ><th scope="col">Parameter</th><th scope="col">Value</th><th
              scope="col">Source</th
            ></tr
          >
        </thead>
        <tbody>
          {#each shared.rows as name (name)}
            <tr>
              <th scope="row">{name}</th>
              <td class="value"
                >{text(current.preview.items[0].effective_parameters[name])}</td
              >
              <td>{sourceOf(current.source, name)}</td>
            </tr>
          {/each}
        </tbody>
      </table>
      <InheritedList items={current.preview.inherited_inputs ?? []} />
      <table>
        <caption>Values that differ between items</caption>
        <thead>
          <tr
            ><th scope="col">Item</th>{#each shared.differing as name (name)}<th
                scope="col"
                >{name}<br /><small>{sourceOf(current.source, name)}</small></th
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
      <div class="actions">
        <Button
          variant="primary"
          onclick={create}
          disabled={creating || !!restored || !!current.created}
          >{current.created
            ? 'Created'
            : `Create ${current.preview.item_count} variations`}</Button
        >
      </div>
    {/if}
  </section>
{/if}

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
  .facts {
    display: grid;
    grid-template-columns: max-content 1fr;
    gap: var(--space-1) var(--space-3);
  }
  .facts dd {
    margin: 0;
  }
  .notice {
    margin-block: var(--space-3);
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-3);
    margin-block-start: var(--space-3);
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
  tbody th {
    white-space: nowrap;
  }
  td:last-child {
    min-width: 11rem;
  }
  table {
    width: 100%;
  }
  .value {
    font-family: var(--font-code);
    overflow-wrap: anywhere;
    white-space: pre-wrap;
  }
</style>
