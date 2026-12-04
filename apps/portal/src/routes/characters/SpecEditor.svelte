<script lang="ts">
  import Button from '../../lib/ui/Button.svelte';
  import Input from '../../lib/ui/Input.svelte';
  import Select from '../../lib/ui/Select.svelte';
  import {
    categories,
    derivedElementIds,
    requirements,
    views,
    type Draft,
    type Problems,
  } from './spec';

  let {
    draft = $bindable(),
    problems,
    disabled = false,
  }: { draft: Draft; problems: Problems; disabled?: boolean } = $props();

  const hex = /^#[0-9a-fA-F]{6}$/;
  const removeAt = <T,>(items: T[], index: number) =>
    items.filter((_, position) => position !== index);

  function addElement() {
    draft.elements.push({
      id: '',
      category: 'other',
      description: '',
      requirement: 'mandatory',
    });
  }
  // Elements that are still new follow their description; saved ones never move.
  $effect(() => {
    const ids = derivedElementIds(draft.elements);
    draft.elements.forEach((element, index) => {
      if (!element.fixed && element.id !== ids[index]) element.id = ids[index];
    });
  });
  function toggleView(value: (typeof views)[number]['value'], on: boolean) {
    draft.views = on
      ? [...draft.views, value]
      : draft.views.filter((view) => view !== value);
  }
</script>

<fieldset class="bare" {disabled}>
  <Input
    label="Summary"
    bind:value={draft.summary}
    multiline
    rows={3}
    error={problems.summary}
    hint="Who the character is, in a sentence or two. Used as the subject of the prompt."
  />
</fieldset>

<fieldset {disabled}>
  <legend>Elements</legend>
  <p class="hint">
    Mandatory elements must appear, flexible ones may vary, and unspecified ones
    are kept for reference. A spec review checks only mandatory and flexible
    elements.
  </p>
  {#if problems.elements}<p class="ui-field-error">{problems.elements}</p>{/if}
  {#each draft.elements as element, index (index)}
    <fieldset class="item">
      <legend>Element {index + 1}</legend>
      <div class="row">
        <Select
          label={`Element ${index + 1} category`}
          bind:value={element.category}
          options={categories.map((value) => ({ value, label: value }))}
        />
        <Select
          label={`Element ${index + 1} requirement`}
          bind:value={element.requirement}
          options={requirements.map(({ value, label }) => ({ value, label }))}
        />
      </div>
      <Input
        label={`Element ${index + 1} description`}
        bind:value={element.description}
        multiline
        rows={2}
        error={problems[`element.${index}.description`]}
      />
      <p class="element-id">
        ID: <code>{element.id}</code>
        {element.fixed ? '(kept for good)' : '(follows the description)'}
      </p>
      {#if problems[`element.${index}.id`]}<p class="ui-field-error">
          {problems[`element.${index}.id`]}
        </p>{/if}
      <details open={!!problems[`element.${index}.id`]}>
        <summary>Advanced</summary>
        <Input
          label={`Element ${index + 1} ID`}
          bind:value={
            () => element.id,
            (id) => {
              element.id = id;
              element.fixed = true;
            }
          }
          hint="Changing the ID by hand stops it following the description. Never change the ID of a saved element."
          maxlength={48}
        />
      </details>
      <Button
        aria-label={`Remove element ${index + 1}`}
        onclick={() => (draft.elements = removeAt(draft.elements, index))}
        >Remove element</Button
      >
    </fieldset>
  {/each}
  <Button onclick={addElement}>Add an element</Button>
</fieldset>

<fieldset {disabled}>
  <legend>Palette</legend>
  {#if problems.palette}<p class="ui-field-error">{problems.palette}</p>{/if}
  {#each draft.palette as entry, index (index)}
    <fieldset class="item">
      <legend>Colour {index + 1}</legend>
      <div class="row">
        <Input
          label={`Colour ${index + 1} name`}
          bind:value={entry.name}
          error={problems[`palette.${index}.name`]}
        />
        <Input
          label={`Colour ${index + 1} hex value`}
          bind:value={entry.hex}
          placeholder="#aa3322"
          error={problems[`palette.${index}.hex`]}
          hint="Optional."
        />
        <Input
          label={`Colour ${index + 1} role`}
          bind:value={entry.role}
          placeholder="primary"
          error={problems[`palette.${index}.role`]}
          hint="Optional."
        />
        <span
          class="swatch"
          role="img"
          aria-label={hex.test(entry.hex)
            ? `Swatch ${entry.hex}`
            : 'No swatch: enter a hex value such as #aa3322'}
          style:background={hex.test(entry.hex) ? entry.hex : undefined}
        ></span>
      </div>
      <Button
        aria-label={`Remove colour ${index + 1}`}
        onclick={() => (draft.palette = removeAt(draft.palette, index))}
        >Remove colour</Button
      >
    </fieldset>
  {/each}
  <Button onclick={() => draft.palette.push({ name: '', hex: '', role: '' })}
    >Add a colour</Button
  >
</fieldset>

<fieldset {disabled}>
  <legend>Views</legend>
  <p class="hint">The views a complete set of concept art should cover.</p>
  <div class="row">
    {#each views as view (view.value)}
      <label
        ><input
          type="checkbox"
          checked={draft.views.includes(view.value)}
          onchange={(event) =>
            toggleView(view.value, event.currentTarget.checked)}
        />
        {view.label}</label
      >
    {/each}
  </div>
</fieldset>

<fieldset class="bare" {disabled}>
  <Input
    label="Style notes"
    bind:value={draft.style_notes}
    multiline
    rows={3}
    error={problems.style_notes}
    hint="Optional."
  />
</fieldset>

<style>
  fieldset {
    border: 1px solid var(--border);
    border-radius: var(--radius-control);
    margin-block: var(--space-3);
    display: grid;
    gap: var(--space-3);
    justify-items: start;
  }
  fieldset :global(.ui-field) {
    width: 100%;
  }
  .bare {
    border: 0;
    padding: 0;
  }
  .item {
    width: 100%;
    background: var(--surface);
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-3);
    align-items: flex-start;
    width: 100%;
  }
  .row :global(.ui-field) {
    flex: 1 1 12rem;
    width: auto;
  }
  .element-id {
    margin: 0;
    color: var(--muted);
  }
  .hint {
    margin: 0;
    color: var(--muted);
  }
  .swatch {
    inline-size: var(--tap-target);
    block-size: var(--tap-target);
    border: 1px solid var(--border);
    border-radius: var(--radius-control);
    align-self: center;
  }
  label {
    display: inline-flex;
    gap: var(--space-2);
    align-items: center;
  }
</style>
