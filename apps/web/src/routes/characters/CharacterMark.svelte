<script lang="ts">
	let { name }: { name: string } = $props();

	const initials = $derived(
		name
			.trim()
			.split(/\s+/)
			.slice(0, 2)
			.map((part) => Array.from(part)[0])
			.join('')
			.toUpperCase()
	);
</script>

<span class="mark m-ornamented" aria-hidden="true"><span>{initials}</span></span>

<style>
	.mark {
		position: absolute;
		inset: 0;
		display: grid;
		place-items: center;
		container-type: inline-size;
		color: var(--on-accent-soft);
		background:
			radial-gradient(ellipse at 50% 35%, var(--surface-raised), transparent 80%),
			var(--accent-soft);
	}
	.mark span {
		display: grid;
		place-items: center;
		inline-size: 72%;
		aspect-ratio: 1;
		border: var(--border-width, 1px) solid var(--ornament);
		border-radius: 50%;
		outline: 1px solid var(--ornament-soft);
		outline-offset: 4px;
		font: var(--display-weight, 600) 23cqi/1 var(--font-name, var(--font-display));
		font-variation-settings: var(--name-axes, normal);
	}
</style>
