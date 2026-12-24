<script lang="ts">
	import type { at_motet_pilot_worlddefs as defs } from '@motet/lexicons';

	let {
		fields = [],
		answers = [],
		player
	}: { fields?: defs.Field[]; answers?: defs.Answer[]; player: string } = $props();

	const name = $derived(fields.find((field) => field.id === 'name'));
	const facts = $derived(fields.filter((field) => field.id !== 'name' && field.kind !== 'long'));
	const story = $derived(fields.filter((field) => field.kind === 'long'));

	function value(id: string) {
		return answers.find((answer) => answer.id === id)?.value.join('\n') ?? '—';
	}
</script>

<div class="summary">
	<article class="m-character__root m-ornamented m-marked">
		<div class="m-character__portrait" aria-hidden="true"><span class="m-icon">person</span></div>
		<div class="m-character__body">
			{#if name}
				<span class="m-character__epithet" dir="auto">{name.label}</span>
				<h3 class="m-character__name" dir="auto">{value('name')}</h3>
			{/if}
			<dl class="m-character__facts">
				{#each facts as field (field.id)}
					<dt dir="auto">{field.label}</dt>
					<dd dir="auto">{value(field.id)}</dd>
				{/each}
			</dl>
			<div class="m-character__owner"><span>Played by <bdi>{player}</bdi></span></div>
		</div>
	</article>
	{#each story as field (field.id)}
		<div class="story">
			<h3 dir="auto">{field.label}</h3>
			<p dir="auto">{value(field.id)}</p>
		</div>
	{/each}
</div>

<style>
	.summary {
		display: grid;
		gap: 16px;
		container-type: inline-size;
		min-width: 0;
		overflow-wrap: anywhere;
	}
	.m-character__portrait {
		display: grid;
		place-items: center;
		color: var(--ink-muted);
	}
	.m-icon {
		font-size: 44px;
	}
	.m-character__facts {
		grid-template-columns: fit-content(45%) minmax(0, 1fr);
	}
	dd,
	p {
		white-space: pre-wrap;
	}
	bdi {
		user-select: all;
	}
	.story h3 {
		font: 600 13px/18px var(--font-ui);
		color: var(--ink-muted);
		margin-bottom: 6px;
	}
	p {
		font: 16px/1.55 var(--font-reading);
	}
	@container (max-width:330px) {
		.m-character__facts {
			grid-template-columns: minmax(0, 1fr);
		}
	}
</style>
