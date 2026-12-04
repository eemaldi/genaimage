<script lang="ts">
  import { describeStatus } from '../../routes/jobs/run-model';
  import StatusBadge from './StatusBadge.svelte';

  let { status }: { status: string } = $props();
  let info = $derived(describeStatus(status));
</script>

<StatusBadge tone={info.tone} label={info.label} icon={info.icon} />
