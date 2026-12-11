<script lang="ts">
  import { stateLabels } from './transfer-ui';
  import type { DownloadState } from './downloads';

  let { state, badge = false }: { state: DownloadState; badge?: boolean } = $props();
</script>

<span class:badge class="state {state}">{stateLabels[state] ?? state}</span>
