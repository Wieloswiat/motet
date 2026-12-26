import { afterEach, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import '../../app.css';
import Article from './Article.svelte';
import { article } from './article.js';

const path = '/profile/did%3Aplc%3Aaaaaaaaaaaaaaaaaaaaaaaaa';

afterEach(() => {
	vi.restoreAllMocks();
});

// Treating a callout as part of the preceding quote would lose the author's distinction.
// A general Markdown renderer could turn the author's HTML or external URL into active links.
it('keeps notes distinct from quotes and only links to the intended public reader', async () => {
	const blocks = article(`### Watch
> I heard the bells.
> [!NOTE]
> Witness: [Mira](${path})
- [Other](https://other.test)
3. <a href="/">Inert</a>`);

	const screen = await render(Article, { blocks });
	await expect.element(screen.getByRole('heading', { name: 'Watch', level: 3 })).toBeVisible();
	await expect.element(screen.getByRole('blockquote')).toHaveTextContent('I heard the bells.');
	const note = screen.getByRole('note');
	await expect.element(note.getByRole('link', { name: 'Mira' })).toHaveAttribute('href', path);
	await expect
		.element(screen.getByRole('list').first())
		.toHaveTextContent('[Other](https://other.test)');
	await expect.element(screen.getByRole('list').last()).toHaveTextContent('<a href="/">Inert</a>');
	expect(screen.getByRole('link').elements()).toHaveLength(1);
});

// Two identical headings can point to different places. Clipboard denial must not lose the pin.
it('offers the selected section of the exact revision for manual copying from the keyboard', async () => {
	if (navigator.clipboard)
		vi.spyOn(navigator.clipboard, 'writeText').mockRejectedValue(new Error());
	const version = 'bafyrei' + 'a'.repeat(52);
	const url = `/w/did%3Aweb%3Aharbour.test/lore?page=3mbw7n5hz2222&version=${version}`;
	const blocks = article('## Map\n\n## Map');
	const screen = await render(Article, { blocks, sectionLink: (id: string) => `${url}#${id}` });
	const copies = screen.getByRole('button', { name: 'Copy section link: Map' });
	await userEvent.tab();
	await userEvent.tab();
	await expect.element(copies.last()).toHaveFocus();
	await userEvent.keyboard('{Enter}');
	const field = screen.getByRole('textbox', { name: 'Section link' });
	await expect.element(field).toHaveValue(`${location.origin}${url}#section-3`);
	await userEvent.tab();
	await expect.element(field).toHaveFocus();
});

// Reusing the details node by position could reveal a different page without consent.
it('closes a spoiler before showing another revision at the same position', async () => {
	const screen = await render(Article, { blocks: article(':::spoiler Clue\nFirst') });
	await screen.getByText('Clue').click();
	await expect.element(screen.getByText('First')).toBeVisible();
	await screen.rerender({ blocks: article(':::spoiler Clue\n### Second') });
	await expect.element(screen.getByText('Second')).not.toBeVisible();
	await expect.element(screen.getByRole('heading')).not.toBeInTheDocument();
});

// A wide roster must not push the reader or its controls beyond a phone viewport.
it('lets keyboard users scroll a wide table without scrolling the page sideways', async () => {
	await page.viewport(360, 780);

	const blocks = article(
		`|Name|Home|Rank|Badge|Pace|Watch|\n|[Mira](${path})|Dale|Guard|Sun|Daily|Night|`
	);

	const screen = await render(Article, { blocks });
	const table = screen.getByRole('region', { name: 'Lore table' });
	await userEvent.tab();
	await expect.element(table).toHaveFocus();
	await userEvent.keyboard('{ArrowRight}');
	await expect.poll(() => table.element().scrollLeft).toBeGreaterThan(0);
	expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(innerWidth);
});
