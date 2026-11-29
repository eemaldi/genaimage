<script lang="ts">
  import { diffSpecs, type Spec } from './spec';

  let {
    before,
    after,
    empty = 'No differences.',
  }: { before: Spec; after: Spec; empty?: string } = $props();
  let changes = $derived(diffSpecs(before, after));
  const marks = { added: 'Added', removed: 'Removed', changed: 'Changed' };
</script>

{#if changes.length}
  <ul class="diff">
    {#each changes as change, index (index)}
      <li class={change.kind}>
        <strong>{marks[change.kind]} · {change.label}</strong>
        {#if change.before !== undefined}<span class="before"
            ><span class="visually-hidden">Before: </span>{change.before}</span
          >{/if}
        {#if change.after !== undefined}<span class="after"
            ><span class="visually-hidden">After: </span>{change.after}</span
          >{/if}
      </li>
    {/each}
  </ul>
{:else}
  <p>{empty}</p>
{/if}

<style>
  .diff {
    list-style: none;
    padding: 0;
    display: grid;
    gap: var(--space-2);
  }
  li {
    display: grid;
    gap: var(--space-1);
    padding: var(--space-2) var(--space-3);
    border-inline-start: 0.25rem solid var(--border);
    background: var(--surface);
    overflow-wrap: anywhere;
  }
  li.added {
    border-inline-start-color: var(--accent);
  }
  li.removed {
    border-inline-start-color: var(--danger);
  }
  .before {
    color: var(--muted);
    text-decoration: line-through;
  }
  .before::before {
    content: '− ';
  }
  .after::before {
    content: '+ ';
  }
</style>
