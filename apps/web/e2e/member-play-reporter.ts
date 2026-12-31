import { basename } from 'node:path';
import type {
	FullResult,
	Reporter,
	TestCase,
	TestError,
	TestResult
} from '@playwright/test/reporter';
import { safePreviewFailure } from './preview-ready.js';

export default class MembersPlayReporter implements Reporter {
	private passed = new Set<string>();
	private incomplete = false;

	printsToStdio(): boolean {
		return true;
	}

	onError(error: TestError): void {
		console.error(
			safePreviewFailure(error.message) ??
				'Members-play runner failed; check the isolated stack and Playwright preview.'
		);
	}

	onTestEnd(test: TestCase, result: TestResult): void {
		const file = basename(test.location.file);
		console.log(`${file}: ${result.status} (${Math.round(result.duration / 100) / 10}s)`);

		if (result.status === 'passed') {
			this.passed.add(file);

			return;
		}

		this.incomplete = true;
		const stage = result.annotations.findLast(({ type }) => type === 'members-stage');

		if (stage?.description) console.error(`Stage: ${stage.description}`);

		for (const { description } of result.annotations
			.filter(({ type }) => type === 'members-wire')
			.slice(-16)) {
			if (description) console.error(description);
		}

		// Playwright errors and snapshots can contain OAuth URLs, IDs or prose.
		for (const { location } of result.errors) {
			if (location) console.error(`${basename(location.file)}:${location.line}:${location.column}`);
		}
	}

	async onEnd(result: FullResult) {
		if (result.status !== 'passed') return;

		const required = ['member-play.e2e.ts', 'member-post.e2e.ts', 'member-duties.e2e.ts'];

		if (process.env.MOTET_TEST_WORLD_CONVERSION === 'true') required.push('visibility.e2e.ts');

		if (this.incomplete || required.some((name) => !this.passed.has(name))) {
			console.error('Members-play needs all enabled journeys to pass without skips.');

			return { status: 'failed' } as const;
		}
	}
}
