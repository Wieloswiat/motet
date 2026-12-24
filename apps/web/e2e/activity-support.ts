import { expect, type Page, type Request, type Response } from '@playwright/test';
import {
	at_motet_pilot_applications as applications,
	at_motet_pilot_away as away,
	at_motet_pilot_listactivity as activity
} from '@motet/lexicons';
import { app, interactionTimeout } from './journey-support.js';

// Each fresh account has at most one item. Other Worlds on the test tenor can
// fill pages without a match. Don't mistake the first empty page for absence.
export async function expectActivity(
	page: Page,
	path: '/' | '/inbox',
	actor: string,
	label: string | null,
	withheld: string[] = []
) {
	const region = page.getByRole('region', { name: 'Player activity', exact: true });
	const links = region.getByRole('link');
	const more = region.getByRole('button', { name: 'More activity', exact: true });
	let details = 0;

	function observe(request: Request) {
		if (
			request.url() === `${app}/xrpc/${applications.ApplicationsNsid}` ||
			request.url() === `${app}/xrpc/${away.AwayNsid}`
		)
			details++;
	}

	// The next empty page can arrive while we inspect its predecessor.
	const endpoint = `${app}/xrpc/${activity.ListActivityNsid}`;
	const replies: Response[] = [];

	function collect(response: Response) {
		if (response.url() === endpoint) replies.push(response);
	}

	page.on('request', observe);
	page.on('response', collect);

	try {
		for (let index = 0; index < 32; index++) {
			if (index === 0) await page.goto(path);
			else if (index % 3 === 0) await more.click();

			const reply =
				replies[index] ?? (await page.waitForResponse(endpoint, { timeout: interactionTimeout }));

			expect(reply.status()).toBe(200);
			expect(reply.headers()['cache-control']).toBe('private, no-store');
			expect(await reply.request().headerValue('X-Motet-Account')).toBe(actor);
			const text = await reply.text();
			const body: activity.ListActivityOutput = JSON.parse(text);
			expect(body.actor).toBe(actor);

			for (const secret of withheld)
				expect(text.includes(secret), 'private text in activity').toBe(false);

			if (!body.items.length && body.cursor) continue;
			expect(body.items.length).toBe(label ? 1 : 0);
			await expect(links).toHaveCount(body.items.length);

			if (label) await expect(links).toContainText(label);
			expect(details, 'activity must not fetch private details').toBe(0);

			return links;
		}

		throw new Error('Activity exceeded 32 pages on the local test tenor');
	} finally {
		page.off('response', collect);
		page.off('request', observe);
	}
}
