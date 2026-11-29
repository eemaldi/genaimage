<script lang="ts">
  import type { RouteProps } from '../../router';
  import ProblemDetails from '../../lib/ui/ProblemDetails.svelte';
  let { params }: RouteProps = $props();
  const view = import('./CharacterView.svelte');
</script>

{#await view}
  <h1>Character</h1>
  <p role="status">Loading character…</p>
{:then { default: CharacterView }}
  {#key params.id}<CharacterView id={params.id} />{/key}
{:catch}
  <h1>Character</h1>
  <ProblemDetails
    problem={{
      title: 'Could not load the character page',
      recovery: 'Reload the page to try again.',
    }}
  />
{/await}
