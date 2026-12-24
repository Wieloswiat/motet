<script lang="ts">
	import { resolve } from '$app/paths';

	let { query }: { query: string } = $props();
	let field: HTMLInputElement;

	function shortcut(event: KeyboardEvent): void {
		if (
			event.key !== '/' ||
			event.defaultPrevented ||
			event.ctrlKey ||
			event.metaKey ||
			event.altKey ||
			event.isComposing
		)
			return;
		const target = event.target;

		if (
			target instanceof HTMLElement &&
			(target.isContentEditable || target.matches('input, textarea, select'))
		)
			return;

		// The design gallery hides the site header and provides its own shortcut.
		if (!field.getClientRects().length) return;
		event.preventDefault();
		field.focus();
		field.select();
	}
</script>

<svelte:window onkeydown={shortcut} />

<div class="search-slot">
	<form
		class="m-chrome__search"
		role="search"
		aria-label="Worlds"
		action={resolve('/search')}
		method="get"
	>
		<input
			bind:this={field}
			aria-label="Search Worlds"
			aria-keyshortcuts="/"
			type="search"
			name="q"
			value={query}
			placeholder="Search Worlds"
			autocomplete="off"
			autocapitalize="none"
			spellcheck="false"
			maxlength="2048"
		/>
		<button type="submit" aria-label="Find a World" title="Find a World">
			<span class="m-icon" aria-hidden="true">search</span>
		</button>
		<kbd class="m-chrome__kbd" aria-hidden="true">/</kbd>
	</form>
</div>

<style>
	form.m-chrome__search {
		padding-inline: 0 8px;
		width: clamp(240px, 30vw, 360px);
		gap: 0;
	}
	form:focus-within {
		outline: 2px solid var(--focus);
		background: var(--chrome-bg-solid);
	}
	input {
		flex: 1;
		min-width: 0;
		height: 40px;
		border: 0;
		background: transparent;
		color: var(--ink);
		outline: none;
		font: inherit;
	}
	input::placeholder {
		color: var(--ink-muted);
		opacity: 1;
	}
	button {
		order: -1;
		display: grid;
		place-items: center;
		width: 40px;
		height: 40px;
		cursor: pointer;
		background: transparent;
		color: var(--ink-muted);
		border: 0;
		border-radius: var(--radius-control);
	}
	button:hover,
	button:focus-visible {
		color: var(--accent);
		background: var(--chrome-hover);
	}
	form:focus-within kbd {
		display: none;
	}
	@media (max-width: 760px) {
		.search-slot {
			width: 40px;
			height: 40px;
		}
		form.m-chrome__search {
			width: 40px;
			padding: 0;
		}
		form.m-chrome__search input {
			display: block;
			font-size: 16px;
		}
		/* Keep one native search field for taps, keyboard focus and non-scripted visits. */
		form:not(:focus-within) input {
			position: absolute;
			inset: 0;
			width: 100%;
			opacity: 0;
			cursor: pointer;
		}
		form.m-chrome__search button {
			display: grid;
		}
		form:not(:focus-within) button {
			pointer-events: none;
		}
		form.m-chrome__search:focus-within {
			position: absolute;
			inset-inline-end: 4px;
			width: min(390px, calc(100vw - 36px));
			padding-inline-end: 8px;
			z-index: 1;
		}
	}
</style>
