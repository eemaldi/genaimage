<script lang="ts">
  import { formatExactJson, uploadContentUrl } from '../api/client';
  import { isUploadId, uploadRecord, type UploadRecord } from './uploads';

  let { value, json = true }: { value: unknown; json?: boolean } = $props();
  let record = $state<UploadRecord>();
  let broken = $state(false);
  const id = $derived(isUploadId(value) ? value : undefined);

  $effect(() => {
    record = undefined;
    broken = false;
    if (!id) return;
    let current = true;
    void uploadRecord(id).then((found) => {
      if (current) record = found;
    });
    return () => {
      current = false;
    };
  });
</script>

{#if id}
  <span class="upload">
    {#if record && !broken}<img
        src={uploadContentUrl(id)}
        alt={`Attached image ${record.original_filename}`}
        width="48"
        height="48"
        loading="lazy"
        decoding="async"
        onerror={() => (broken = true)}
      />{/if}
    <span>
      {#if record}<strong>{record.original_filename}</strong>{/if}
      <code>{id}</code>
    </span>
  </span>
{:else}
  <code>{json ? formatExactJson(value, 0) : String(value)}</code>
{/if}

<style>
  .upload {
    display: inline-flex;
    align-items: center;
    gap: var(--space-2);
    vertical-align: middle;
  }
  .upload > span {
    display: grid;
    min-inline-size: 0;
  }
  img {
    inline-size: 3rem;
    block-size: 3rem;
    object-fit: cover;
    border: 1px solid var(--border);
    border-radius: var(--radius-control);
  }
  code {
    overflow-wrap: anywhere;
    font-size: var(--text-small);
    color: var(--muted);
  }
</style>
