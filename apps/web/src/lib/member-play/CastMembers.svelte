<script lang="ts">
	import { flushSync, onMount } from 'svelte';
	import { at_motet_pilot_membership as membership } from '@motet/lexicons';
	import { procedure, XrpcError } from '#lib/api.js';
	import { subscribeAccounts } from '#lib/components/accounts.js';
	import { isString } from '#lib/text.js';
	import { playerDid, playerLabels } from '#lib/components/players.js';

	let {
		actor,
		world,
		privateScene,
		cast,
		add
	}: {
		actor: string;
		world: string;
		privateScene?: { onfailure: (error?: XrpcError) => void; onArchive: () => void };
		cast: string[];
		add: (did: string, handle?: string) => boolean;
	} = $props();

	let toggle = $state<HTMLButtonElement>();
	let request = $state.raw<AbortController>();
	let members = $state.raw<string[]>();
	let labels = $state.raw<Map<string, string>>();
	let issue = $state('');
	let left = $state(false);
	const choices = $derived(members?.filter((did) => !cast.includes(did)));

	function suspend() {
		flushSync(() => {
			left = true;
			hide();
		});
	}

	onMount(() => {
		left = document.hidden;
		const events = new AbortController();

		for (const name of [
			'motet:changing-account',
			'motet:leaving-account',
			'motet:stale-account',
			'pagehide'
		]) {
			window.addEventListener(name, suspend, { signal: events.signal });
		}

		// A verified return restores the button, never the owner's previous roster.
		const unsubscribe = subscribeAccounts(([current]) => {
			if (current?.did === actor && !document.hidden) left = false;
			else suspend();
		});

		return () => {
			unsubscribe();
			events.abort();
			request?.abort();
		};
	});

	function hide() {
		request?.abort();
		request = undefined;
		members = undefined;
		labels = undefined;
		issue = '';
	}

	async function show() {
		if (left || document.hidden) return;
		request = new AbortController();
		const { signal } = request;

		try {
			// The scene grant also covers GMs. Only the World can confirm the owner.
			const reply = await procedure<membership.MembershipInput, membership.MembershipOutput>(
				membership.MembershipNsid,
				{ actor, world, action: 'status', membersOnly: !!privateScene },
				AbortSignal.any([signal, AbortSignal.timeout(35_000)]),
				actor
			);

			if (signal.aborted) return;

			// An invitation or an outside status is a successful lookup, not reader access.
			if (
				privateScene &&
				(reply.membersOnly !== true || !['owner', 'member'].includes(reply.status))
			)
				throw new XrpcError(403, 'Forbidden', 'Membership not confirmed');

			if (privateScene && reply.archived) {
				privateScene.onArchive();

				return;
			}

			if (reply.status !== 'owner') {
				issue = 'Only the World owner can choose from members.';

				return;
			}

			if (reply.membersOnly !== !!privateScene || reply.archived || !reply.members) {
				if (privateScene) throw new Error('No member list');
				issue = 'Members aren’t available for this public scene.';

				return;
			}

			if (
				reply.members.length > 100 ||
				!reply.members.every(({ member }) => isString(member) && playerDid(member))
			)
				throw new Error('Invalid member list');
			members = reply.members.map(({ member }) => member);
			const handles = await playerLabels(actor, members, signal);

			if (!signal.aborted) labels = handles;
		} catch (error) {
			if (signal.aborted) return;

			if (privateScene) privateScene.onfailure(error instanceof XrpcError ? error : undefined);
			else issue = 'Couldn’t load members. Try a handle or DID.';
		}
	}
</script>

<svelte:document
	onvisibilitychange={() => {
		if (document.hidden) suspend();
	}}
/>

{#if !left}
	<button
		bind:this={toggle}
		type="button"
		class="m-button m-button--variant_text m-button--size_sm"
		title="World owner only"
		aria-expanded={!!request}
		onclick={() => (request ? hide() : show())}
	>
		<span class="m-icon" aria-hidden="true">group</span>
		{request ? 'Hide members' : 'Choose from members'}
	</button>
{/if}
{#if request}
	{#if issue}
		<span role="alert" class="m-field__help">{issue}</span>
	{:else if choices?.length}
		{#if !privateScene}<span class="m-field__help">The public cast lists each player’s DID.</span
			>{/if}
		<div class="m-listbox__root" role="group" aria-label="World members">
			{#each choices as did (did)}
				{@const handle = labels?.get(did)}
				<button
					type="button"
					class="m-listbox__option"
					onclick={() => {
						if (add(did, handle)) toggle?.focus();
					}}
				>
					<span class="m-visually-hidden">Add</span>
					<span class="m-listbox__optionText">
						{#if handle}<bdi>@{handle}</bdi>{/if}
						<bdi class="m-listbox__optionDescription">{did}</bdi>
					</span>
					<span class="m-icon" aria-hidden="true">add</span>
				</button>
			{/each}
		</div>
	{:else}
		<span role="status" class="m-field__help"
			>{choices ? 'No other members to add.' : 'Loading members…'}</span
		>
	{/if}
{/if}

<style>
	button {
		justify-self: start;
	}
	.m-listbox__root {
		min-width: 0;
	}
	.m-listbox__option {
		width: 100%;
		text-align: start;
		overflow-wrap: anywhere;
	}
	.m-listbox__option:hover {
		background-color: var(--surface-quiet);
	}
</style>
