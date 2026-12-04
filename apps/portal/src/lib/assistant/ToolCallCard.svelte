<script lang="ts">
  import { formatExactJson } from '../api/client';
  import { showAdvanced } from '../ui/advanced';
  import type { ToolCall } from './model';
  import { callSummary } from './tool-summary';

  let {
    toolCall,
    conversationId,
  }: { toolCall: ToolCall; conversationId: string } = $props();
  const formatted = $derived.by(() => {
    try {
      return { json: formatExactJson(toolCall.arguments), error: '' };
    } catch (error) {
      return {
        json: '',
        error:
          error instanceof Error
            ? error.message
            : 'The arguments cannot be shown.',
      };
    }
  });
</script>

<details
  class:simple={!$showAdvanced}
  class="tool-card"
  data-conversation-id={conversationId}
>
  <summary>
    {#if $showAdvanced}
      <span class="eyebrow">Tool call</span>
      <strong>{toolCall.name}</strong>
    {:else}
      <span class="human">{callSummary(toolCall.name)}</span>
    {/if}
  </summary>
  <div class="tool-body">
    <p class="label">Arguments (exact JSON)</p>
    {#if formatted.error}<p class="error-text" role="alert">
        {formatted.error}
      </p>{/if}
    <pre><code>{formatted.json}</code></pre>
  </div>
</details>

<style>
  .tool-card {
    background: var(--subtle);
    border: 1px solid var(--border);
    border-radius: var(--radius-control);
    overflow: hidden;
  }
  summary {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-3);
    cursor: pointer;
  }
  .eyebrow,
  .label {
    color: var(--muted);
    font-size: var(--text-small);
  }
  .eyebrow {
    text-transform: uppercase;
    letter-spacing: 0.05em;
  }
  .simple {
    background: none;
    border-style: dashed;
  }
  .human {
    color: var(--muted);
    font-size: var(--text-small);
  }
  .simple summary {
    padding: var(--space-2) var(--space-3);
  }
  .tool-body {
    display: grid;
    gap: var(--space-2);
    padding: 0 var(--space-3) var(--space-3);
  }
  p {
    margin: 0;
  }
  pre {
    margin: 0;
    max-inline-size: 100%;
    overflow: auto;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .error-text {
    color: var(--danger);
  }
</style>
