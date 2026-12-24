<script lang="ts">
	import { getAbortSignal } from 'svelte';
	import { fetchPortrait } from './portrait.js';

	let { name, src }: { name: string; src?: string } = $props();
	let image = $state<string>();

	function load(node: HTMLElement) {
		const source = src;
		image = undefined;

		if (!source) return;

		if (source.startsWith('data:image/jpeg;base64,')) {
			image = source;

			return;
		}

		const signal = getAbortSignal();
		let url: string | undefined;

		const observer = new IntersectionObserver(
			async ([entry]) => {
				if (!entry.isIntersecting || signal.aborted) return;
				observer.disconnect();
				const jpeg = await fetchPortrait(source, signal);

				if (!jpeg || signal.aborted) return;
				url = URL.createObjectURL(jpeg);
				image = url;
			},
			{ rootMargin: '300px' }
		);

		observer.observe(node);

		return () => {
			observer.disconnect();

			if (url) URL.revokeObjectURL(url);
		};
	}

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

<span class="mark m-ornamented" aria-hidden="true" {@attach load}>
	<span>{initials}</span>
	{#if image}
		{#key image}
			<img src={image} alt="" draggable="false" onerror={() => (image = undefined)} />
		{/key}
	{/if}
</span>

<style>
	img {
		position: absolute;
		inset: 0;
		width: 100%;
		height: 100%;
		object-fit: cover;
	}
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
