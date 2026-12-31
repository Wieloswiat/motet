<script lang="ts">
	import {
		at_motet_pilot_applications as applications,
		at_motet_pilot_membership as membership
	} from '@motet/lexicons';
	import { onMount } from 'svelte';
	import { procedure } from '#lib/api.js';

	let {
		world,
		actor,
		archived,
		review,
		desk,
		invite
	}: {
		world: string;
		actor: string;
		archived: boolean;
		review: () => void;
		desk: () => void;
		invite: () => void;
	} = $props();

	let reviews = $state('Checking applications…');
	let invitations = $state('Checking invitations…');

	async function checkApplications(signal: AbortSignal) {
		const unavailable = 'Couldn’t load applications.';

		try {
			const result = await procedure<
				applications.ApplicationsInput,
				applications.ApplicationsOutput
			>(applications.ApplicationsNsid, { world, actor, action: 'list' }, signal, actor);

			if (signal.aborted) return;

			if (result.world !== world || result.reviewer) {
				reviews = unavailable;

				return;
			}

			// A continuation can include more pending applications, so never present the page count as a total.
			const waiting = result.applications.filter((entry) => entry.status === 'pending').length;
			reviews = result.cursor
				? `${waiting} awaiting review on the first page`
				: `${waiting} awaiting review`;
		} catch {
			if (!signal.aborted) reviews = unavailable;
		}
	}

	async function checkInvitations(signal: AbortSignal) {
		const unavailable = 'Couldn’t load invitations.';

		try {
			const result = await procedure<membership.MembershipInput, membership.MembershipOutput>(
				membership.MembershipNsid,
				{ world, actor, action: 'status' },
				signal,
				actor
			);

			if (signal.aborted) return;
			invitations =
				result.status === 'owner' && result.invitations
					? `${result.invitations.length} ${archived ? 'pending' : 'awaiting a reply'}`
					: unavailable;
		} catch {
			if (!signal.aborted) invitations = unavailable;
		}
	}

	onMount(() => {
		const controller = new AbortController();
		void checkApplications(controller.signal);
		void checkInvitations(controller.signal);

		return () => controller.abort();
	});
</script>

{#snippet task(label: string, icon: string, detail: string, action: string, show: () => void)}
	<div class="task">
		<span class="m-icon" aria-hidden="true">{icon}</span>
		<div>
			<strong>{label}</strong>
			<p aria-live="polite">{detail}</p>
		</div>
		<button
			class="m-button m-button--variant_outline m-button--size_sm"
			type="button"
			onclick={show}>{action}</button
		>
	</div>
{/snippet}

<div>
	{@render task('Applications', 'how_to_reg', reviews, archived ? 'View' : 'Review', review)}
	{@render task('Invitations', 'mail', invitations, 'Manage invites', invite)}
	{@render task(
		'GM desk',
		'dashboard_customize',
		'Scenes, characters and co-GMs',
		'Open desk',
		desk
	)}
</div>

<style>
	.task {
		display: grid;
		grid-template-columns: 32px minmax(0, 1fr) auto;
		gap: 4px 14px;
		align-items: center;
		padding: 12px;
		border-bottom: 1px solid var(--line);
	}
	.m-icon,
	p {
		color: var(--ink-muted);
	}
	p {
		font-size: 14px;
		margin: 4px 0 0;
	}
	@media (max-width: 520px) {
		.task {
			grid-template-columns: 24px minmax(0, 1fr);
			padding-inline: 0;
		}
		button {
			grid-column: 2;
			justify-self: start;
		}
	}
</style>
