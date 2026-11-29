<script lang="ts">
  import { setShowAdvanced, showAdvanced } from './advanced';
</script>

<label class="advanced-toggle"
  ><input
    type="checkbox"
    checked={$showAdvanced}
    onchange={(event) => setShowAdvanced(event.currentTarget.checked)}
  /> Show advanced settings</label
>

<style>
  .advanced-toggle {
    display: inline-flex;
    align-items: center;
    gap: var(--space-2);
  }
</style>
