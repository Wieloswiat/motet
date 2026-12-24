<script lang="ts">
	import StartWorld from '#lib/screens/StartWorld.svelte';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();
</script>

{#key data.session?.did}
	<StartWorld
		actor={data.session?.did ?? null}
		worldHandleDomain={data.worldHandleDomain}
		membersCapability={data.membersCapability}
		memberPlay={data.memberPlay}
	/>
{/key}
