<script lang="ts">
  import { outputThumbnailUrl } from '../api/client';
  import { galleryHref, thumbnailLimit, type OutputRef } from './output-refs';

  let { outputs }: { outputs: OutputRef[] } = $props();
  const shown = $derived(outputs.slice(0, thumbnailLimit));
  let broken = $state<string[]>([]);
</script>

{#if outputs.length}
  <div class="thumbnails">
    <ul aria-label="Generated images">
      {#each shown as output (output.id)}
        {#if !broken.includes(output.id)}
          <li>
            <a
              href={output.runId
                ? `#/runs/${encodeURIComponent(output.runId)}`
                : `#/gallery?output=${encodeURIComponent(output.id)}`}
              ><img
                src={outputThumbnailUrl(output.id, 256)}
                alt={`Output ${output.id.slice(0, 12)}`}
                width="128"
                height="128"
                loading="lazy"
                decoding="async"
                onerror={() => (broken = [...broken, output.id])}
              /></a
            >
          </li>
        {/if}
      {/each}
    </ul>
    {#if outputs.length > thumbnailLimit}
      <p>
        Showing {thumbnailLimit} of {outputs.length}.
        <a href={galleryHref(outputs)}>Show all in gallery</a>
      </p>
    {/if}
  </div>
{/if}

<style>
  .thumbnails p {
    margin: var(--space-2) 0 0;
    font-size: var(--text-small);
  }
  ul {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(7rem, 1fr));
    gap: var(--space-2);
    margin: 0;
    padding: 0;
    list-style: none;
  }
  img {
    display: block;
    inline-size: 100%;
    block-size: auto;
    aspect-ratio: 1;
    object-fit: cover;
    border: 1px solid var(--border);
    border-radius: var(--radius-control);
    background: var(--surface-muted, transparent);
  }
</style>
