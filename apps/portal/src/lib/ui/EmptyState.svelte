<script lang="ts">
  import type { Snippet } from 'svelte';

  let {
    title,
    children,
    action,
  }: {
    title: string;
    children?: Snippet;
    action?: { label: string } & (
      { href: string; onclick?: never } | { onclick: () => void; href?: never }
    );
  } = $props();
</script>

<div class="ui-empty">
  <p class="ui-empty-title">{title}</p>
  {@render children?.()}
  {#if action?.href}
    <a class="ui-button primary" href={action.href}>{action.label}</a>
  {:else if action}
    <button class="ui-button primary" type="button" onclick={action.onclick}
      >{action.label}</button
    >
  {/if}
</div>
