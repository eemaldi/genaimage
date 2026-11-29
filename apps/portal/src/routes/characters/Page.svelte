<script lang="ts">
  import type { RouteProps } from '../../router';
  import ProblemDetails from '../../lib/ui/ProblemDetails.svelte';
  let _props: RouteProps = $props();
  const list = import('./CharacterList.svelte');
</script>

{#await list}
  <h1>Characters</h1>
  <p role="status">Loading characters…</p>
{:then { default: CharacterList }}
  <CharacterList />
{:catch}
  <h1>Characters</h1>
  <ProblemDetails
    problem={{
      title: 'Could not load the characters page',
      recovery: 'Reload the page to try again.',
    }}
  />
{/await}
