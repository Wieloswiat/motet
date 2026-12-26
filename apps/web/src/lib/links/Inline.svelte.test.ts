import { expect, it } from 'vitest';
import { render } from 'vitest-browser-svelte';
import Inline from './Inline.svelte';

const path = '/w/did%3Aweb%3Aharbour.test/play/Pier%3A3?from=2:18';

// Raw HTML or a loose href check would let a label add UI or navigate away from Motet.
it('renders the exact reader destination and leaves HTML, scripts and external links inert', async () => {
	const label = '<button>نهر</button> *Pier*';
	const literal = '[site](//other.test) [bad](javascript:alert(1)) <a href="/">Exit</a>';
	const text = `“[${label}](${path})” — ${literal}`;
	const screen = await render(Inline, { text, rich: true });
	await expect.element(screen.getByRole('link')).toHaveAttribute('href', path);
	await expect.element(screen.getByRole('button')).not.toBeInTheDocument();
	expect(screen.container.textContent).toBe(`“${label}” — ${literal}`);
});

// Re-parsing literal code as markup would expose a live link where the author wrote an example.
it('keeps links-only prose verbatim and scopes rich formatting to complete spans', async () => {
	const sample = `[*boat*](${path})`;
	const marks = `*East*, **west** _or_ \` ${sample} \``;
	const text = `${marks}: [harbour](${path}).`;
	const screen = await render(Inline, { text });
	expect(screen.container.textContent).toBe(`${marks}: harbour.`);
	await screen.rerender({ text, rich: true });
	expect(screen.container.textContent).toBe(`East, west or  ${sample} : harbour.`);
	expect(
		Array.from(screen.container.querySelectorAll('strong'), (node) => node.textContent)
	).toEqual(['East', 'west']);
	expect(screen.container.querySelector('em')?.textContent).toBe('or');
	expect(screen.container.querySelector('code')?.textContent).toBe(` ${sample} `);
	await expect.element(screen.getByRole('link')).toHaveTextContent('harbour');
});

// A run of tiny spans could exhaust the DOM budget or truncate a post's ending.
it('keeps the rest of a dense post readable without one element per mark', async () => {
	const text = '*a* '.repeat(8192) + 'end';
	const screen = await render(Inline, { text, rich: true });
	expect(screen.container.childElementCount).toBeLessThan(256);
	expect(screen.container.textContent?.replaceAll('*', '')).toBe(text.replaceAll('*', ''));
});
