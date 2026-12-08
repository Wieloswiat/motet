<!--
	A choice inside a sentence: "While I'm away, GMs may move [Lady Maren and
	Anwen] along." Several values read as words.
-->
<script lang="ts">
	import { tick } from 'svelte';

	interface Option {
		value: string;
		label: string;
		/** The word the sentence uses, such as "Lady Maren" for "Lady Maren of Ost". */
		short: string | null;
	}

	let {
		label,
		options,
		value = $bindable([]),
		pid,
		multiple = true,
		all,
		none
	}: {
		label: string;
		options: readonly Option[];
		/** The picked values; a single choice holds one. */
		value: readonly string[];
		pid: string;
		multiple?: boolean;
		/** The words for every option picked. */
		all: string;
		/** The words for none picked. */
		none: string;
	} = $props();

	let open = $state(false);
	let rootEl = $state<HTMLElement | null>(null);
	let triggerEl = $state<HTMLButtonElement | null>(null);
	let listEl = $state<HTMLElement | null>(null);

	const word = (picked: string): string => {
		const option = options.find((o) => o.value === picked);

		return option ? (option.short ?? option.label) : picked;
	};

	const summary = $derived.by(() => {
		if (value.length === 0) return none;

		if (!multiple) return word(value[0] ?? '');

		if (value.length === options.length) return all;

		const names = value.map(word);
		const [first = '', ...rest] = names;

		return new Intl.ListFormat('en', { style: 'long', type: 'conjunction' }).format(
			names.length > 2 ? [first, `${rest.length} more`] : names
		);
	});

	function choose(picked: string): void {
		if (!multiple) {
			value = [picked];
			open = false;
			triggerEl?.focus();

			return;
		}

		value = value.includes(picked) ? value.filter((v) => v !== picked) : [...value, picked];
	}

	function toggle(): void {
		open = !open;

		if (open) {
			void tick().then(() => {
				listEl?.querySelector<HTMLElement>('[role="option"]')?.focus();
			});
		}
	}

	function handleListKeydown(event: KeyboardEvent): void {
		if (!listEl) return;

		const items = Array.from(listEl.querySelectorAll<HTMLElement>('[role="option"]'));
		const idx = items.findIndex((item) => item === document.activeElement);

		if (event.key === 'Escape') {
			event.preventDefault();
			open = false;
			triggerEl?.focus();
		} else if (event.key === 'ArrowDown') {
			event.preventDefault();
			items[(idx + 1 + items.length) % items.length]?.focus();
		} else if (event.key === 'ArrowUp') {
			event.preventDefault();
			items[(idx - 1 + items.length) % items.length]?.focus();
		}
	}

	function handlePointerDown(event: PointerEvent): void {
		if (open && rootEl && event.target instanceof Node && !rootEl.contains(event.target)) {
			open = false;
		}
	}
</script>

<svelte:window onpointerdown={handlePointerDown} />

<span class="m-inline-select__root" bind:this={rootEl}
	><button
		bind:this={triggerEl}
		class="m-inline-select__trigger"
		type="button"
		aria-haspopup="listbox"
		aria-expanded={open}
		aria-controls={open ? `${pid}-list` : undefined}
		aria-label="{label}: {summary}"
		onclick={toggle}
		><span class="m-inline-select__value">{summary}</span><span
			class="m-icon m-inline-select__indicator"
			aria-hidden="true">expand_more</span
		></button
	>{#if open}<div
			bind:this={listEl}
			id="{pid}-list"
			class="m-listbox__root"
			data-inline=""
			role="listbox"
			aria-label={label}
			aria-multiselectable={multiple ? 'true' : undefined}
			tabindex="-1"
			onkeydown={handleListKeydown}
		>
			{#each options as option (option.value)}
				{@const selected = value.includes(option.value)}
				<button
					type="button"
					class="m-listbox__option"
					role="option"
					aria-selected={selected}
					onclick={() => choose(option.value)}
				>
					<span>{option.label}</span>
				</button>
			{/each}
		</div>{/if}</span
>
