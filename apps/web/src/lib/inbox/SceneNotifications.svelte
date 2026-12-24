<script lang="ts">
	import Watch from './Watch.svelte';

	let { did, world, scene }: { did: string; world: string; scene: string } = $props();
</script>

<Watch {did} {world} {scene} compact />
