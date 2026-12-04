<script lang="ts">
  import { onMount } from 'svelte';
  import { loadBuildInfo, UPDATE_DOCS_URL, type BuildInfo } from './build-info';

  let build = $state<BuildInfo | null>();

  onMount(() => {
    let mounted = true;
    void loadBuildInfo().then((value) => {
      if (mounted) build = value;
    });
    return () => {
      mounted = false;
    };
  });

  const shortCommit = (commit: string) =>
    commit === 'unknown' ? commit : commit.slice(0, 7);
</script>

<p class="build-info">
  {#if build}
    GenAImage {build.version} · commit
    <code title={build.commit}>{shortCommit(build.commit)}</code> · built {build.date}
  {:else if build === null}
    Build information unavailable
  {:else}
    Loading build information…
  {/if}
  ·
  <a href={UPDATE_DOCS_URL} target="_blank" rel="noopener noreferrer"
    >How to update</a
  >
</p>
