<script lang="ts">
	import Watch from './Watch.svelte';

	let { did, world, compact = false }: { did: string; world: string; compact?: boolean } = $props();
</script>

<Watch {did} {world} {compact} />
