<script lang="ts">
  import StatusBadge from '../../lib/ui/StatusBadge.svelte';
  import {
    checkLabel,
    describeCheckStatus,
    splitInlineCode,
    type DoctorCheck,
  } from './model';

  let { checks }: { checks: readonly DoctorCheck[] } = $props();
</script>

{#snippet inline(text: string)}
  {#each splitInlineCode(text) as segment, index (index)}
    {#if segment.code}<code>{segment.text}</code>{:else}{segment.text}{/if}
  {/each}
{/snippet}

<ul class="doctor-checks">
  {#each checks as check, position (position)}
    {@const info = describeCheckStatus(check.status)}
    <li
      class="doctor-check ui-card"
      data-tone={info.tone}
      data-check={check.id}
    >
      <h3>
        {checkLabel(check.id)}
        <StatusBadge tone={info.tone} label={info.label} icon={info.icon} />
      </h3>
      <p>{@render inline(check.summary)}</p>
      {#if check.items.length}
        <ul>
          {#each check.items as item, index (index)}
            <li>{@render inline(item)}</li>
          {/each}
        </ul>
      {/if}
      {#if check.status !== 'ok'}
        <p class="fix">
          <strong>How to fix:</strong>
          {@render inline(check.fix ?? 'No fix was provided by the server.')}
        </p>
      {/if}
    </li>
  {/each}
</ul>

<style>
  .doctor-checks {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: var(--space-3);
    margin-block-start: var(--stack-default);
  }
  .doctor-check[data-tone='success'] {
    background: var(--surface);
    border-color: var(--border);
  }
  .doctor-check[data-tone='neutral'] {
    background: var(--subtle);
  }
  .doctor-check h3 {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
    align-items: center;
    margin: 0;
  }
  .doctor-check p,
  .doctor-check ul {
    margin: var(--space-2) 0 0;
  }
  .fix {
    font-weight: 600;
  }
</style>
