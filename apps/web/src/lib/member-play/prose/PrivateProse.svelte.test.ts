import { expect, it } from 'vitest';
import { render } from 'vitest-browser-svelte';
import '../../../app.css';
import PrivateProse from '../PrivateProse.svelte';
import { privatePostText } from './format.js';

// A public renderer could activate a pasted reference and hide its destination,
// or let formatting break a muted phrase. Older posts need a literal reading.
it('keeps links inert, preserves the exact source and checks both readings for mutes', async () => {
	const label = '[Alice](/profile/did%3Aweb%3Aalice.test)';
	const literal = `${label}  <a href="/">Exit</a>\n\n\t`;
	const body = `  Under _the sea_\n${literal}`;
	const displayed = `  Under the sea\n${literal}`;
	const screen = await render(PrivateProse, { body });
	await expect.element(screen.getByRole('link')).not.toBeInTheDocument();
	expect(screen.container.querySelector('em')?.textContent).toBe('the sea');
	expect(screen.container.querySelector('pre')?.textContent).toBe(displayed);
	expect(privatePostText(body)).toContain(displayed);
	await screen.getByRole('button', { name: 'Show source' }).click();
	expect(screen.container.querySelector('pre')?.textContent).toBe(body);
	expect(privatePostText(body)).toContain(body);
});
