import { onMount, untrack } from 'svelte';
import { XrpcError } from '#lib/api.js';
import { onSafetyChange } from '#lib/inbox/resource.svelte.js';
import { membershipDirectory } from '#lib/member-play/MemberWorlds.svelte';
import { hostedWorld } from '#lib/member-play/table.js';
import { clearOnLeave, type Filters } from '#lib/moderation/api.js';
import { readerFilters, visibility } from '#lib/moderation/reading.js';
import { worldHandle, worldLabel } from '#lib/motet/world-name.js';
import { activityVisit, automaticActivity } from './automatic.svelte.js';
import { listMemberActivity } from './member.js';
import { memberNavigation } from './member-navigation.svelte.js';

interface Check {
	actor: string;
	settings: Filters;
	controller: AbortController;
	automatic: boolean;
}

export interface Row {
	did: string;
	name: string;
	address: string;
	invited: boolean;
	page?: Awaited<ReturnType<typeof listMemberActivity>>;
	failed?: boolean;
}

export function memberFeed(actor: () => string, fromMenu: () => boolean) {
	const visit = fromMenu() ? undefined : activityVisit();
	const directory = membershipDirectory(actor);
	const navigation = memberNavigation(actor);
	const filters = readerFilters();
	let rows = $state<Row[]>([]);
	let renew = $state(false);
	let fresh = false;
	let batch: Check | undefined;
	let active = 0;
	const queue: { row: Row; cursor?: string }[] = [];

	function current(check: Check) {
		if (
			batch !== check ||
			!available ||
			document.hidden ||
			actor() !== check.actor ||
			filters() !== check.settings
		)
			return false;

		// Another tab can withdraw consent before the storage event reaches this one.
		if (check.automatic && !preference.read()) {
			hide();

			return false;
		}

		return true;
	}

	function hide() {
		fresh = false;
		batch?.controller.abort();
		batch = undefined;
		queue.length = 0;
		active = 0;
		navigation.cancel();
		directory.hide();
		rows = [];
		renew = false;
	}

	const left = clearOnLeave(hide);
	const available = $derived(directory.active && !!filters() && !left.aborted);

	const preference = automaticActivity(
		() => (available && !fromMenu() ? actor() : undefined),
		hide
	);

	onMount(() => {
		fresh = !document.hidden && (!visit || visit.fresh);

		if (visit) visit.fresh = false;

		// Keep one set of results per tab. A menu request awaiting safety settings takes priority.
		window.addEventListener(
			'motet:checking-private-activity',
			() => {
				if (!fresh || !fromMenu()) hide();
			},
			{ signal: left }
		);

		// A safety change can arrive while the initial settings are still pending.
		return onSafetyChange(hide);
	});

	$effect(() => {
		if (directory.active) return hide;
	});

	$effect(() => {
		actor();

		if (filters()) return hide;
	});

	// The menu action is itself a request. Neither path retries after a safety or account change.
	$effect(() => {
		if (!fresh || !available) return;
		const menu = fromMenu();

		if (!menu && preference.enabled === undefined && !preference.issue) return;
		fresh = false;

		if (menu || preference.enabled) untrack(() => void check(undefined, !menu));
	});

	async function check(cursor?: string, automatic = false) {
		const settings = filters();

		if (!settings || !available || document.hidden || (automatic && !preference.read())) return;
		window.dispatchEvent(new Event('motet:checking-private-activity'));
		const request = { actor: actor(), settings, controller: new AbortController(), automatic };
		batch = request;
		await directory.load(cursor);

		if (!current(request) || !directory.page) return;

		for (const world of directory.page.worlds) {
			if (!world.membersOnly || !hostedWorld(world.did)) continue;
			const name = worldLabel(world);
			const handle = worldHandle(world);
			const address = handle ? `@${handle}` : `…${world.did.slice(-6)}`;

			if (visibility(settings, { author: world.did, text: `${name} ${address}` }) !== 'show')
				continue;

			rows.push({ did: world.did, name, address, invited: world.status === 'invited' });
		}

		for (const row of rows) {
			if (!row.invited) queue.push({ row });
		}

		pump();
	}

	function load(row: Row, cursor?: string) {
		if (!batch || !current(batch) || !rows.includes(row) || !row.page) return;
		navigation.cancel();
		row.page = undefined;
		queue.push({ row, cursor });
		pump();
	}

	// A manual page request shares the two slots used to check the other Worlds.
	function pump() {
		while (batch && current(batch) && active < 2) {
			const request = queue.shift();

			if (!request) return;
			const check = batch;
			active++;
			void read(request.row, check, request.cursor).finally(() => {
				if (!current(check)) return;
				active--;
				pump();
			});
		}
	}

	async function read(row: Row, check: Check, cursor?: string) {
		const { actor, settings, controller } = check;

		try {
			const page = await listMemberActivity(actor, row.did, controller.signal, cursor);

			if (!current(check)) return;
			page.entries = page.entries.filter(
				({ label, unread, yourTurn }) =>
					(unread || yourTurn) &&
					visibility(settings, { author: row.did, text: `${row.name} ${label ?? ''}` }) === 'show'
			);
			row.page = page;
		} catch (error) {
			if (!current(check)) return;

			if (error instanceof XrpcError && (error.status === 401 || error.error === 'AuthRequired')) {
				window.dispatchEvent(new Event('motet:stale-account'));
			} else if (error instanceof XrpcError && error.error === 'OAuthSessionRequired') {
				hide();
				renew = true;
			} else row.failed = true;
		}
	}

	function open(row: Row, choice?: string) {
		if (!batch || !current(batch) || !rows.includes(row) || row.failed) return;

		if (!choice) void navigation.open(row.did);
		else if (row.page?.entries.some((entry) => entry.choice === choice))
			void navigation.open(row.did, { choice, cursor: row.page.cursor });
	}

	return {
		check,
		hide,
		load,
		open,
		directory,
		preference,
		get rows() {
			return rows;
		},
		get available() {
			return available;
		},
		get renew() {
			return renew || directory.issue === 'renew';
		},
		get failed() {
			return navigation.failed;
		}
	};
}
