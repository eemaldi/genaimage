<script lang="ts">
  import type { components } from '../../lib/api/schema';

  type Inherited = components['schemas']['WorkflowInheritedInput'];
  let { items }: { items: Inherited[] } = $props();

  const describe = ({ source }: Inherited) =>
    source.kind === 'connection'
      ? `connected to node ${source.node} output ${source.output}`
      : source.json;
</script>

{#if items.length}
  <h4>Inherited from the workflow, not changed by this request</h4>
  <ul>
    {#each items as item (`${item.node}.${item.input}`)}
      <li>
        {item.parameter}: node {item.node} input {item.input}, {describe(item)}
      </li>
    {/each}
  </ul>
{/if}
