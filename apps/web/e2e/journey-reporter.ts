import { basename } from 'node:path';
import type {
	Location,
	Reporter,
	TestCase,
	TestError,
	TestResult
} from '@playwright/test/reporter';
import { safePreviewFailure } from './preview-ready.js';

// Only these files run without accounts. New journeys must not print raw failure details.
const anonymous = new Set(['design.e2e.ts', 'screens.e2e.ts', 'player-portal.e2e.ts']);

function at(location: Location) {
	return `${basename(location.file)}:${location.line}:${location.column}`;
}

function category(message = '') {
	if (/timeout|timed out/i.test(message)) return 'Timed out';

	if (message.includes('expect(')) return 'Assertion failed';

	if (message.includes('locator.')) return 'Element interaction failed';

	if (message.includes('page.goto')) return 'Navigation failed';

	return 'Journey failed';
}

export function diagnostics(
	test: Pick<TestCase, 'title' | 'location'>,
	result: Pick<TestResult, 'status' | 'duration' | 'annotations' | 'errors'>
) {
	const lines = [
		`${at(test.location)} ${test.title}: ${result.status} (${Math.round(result.duration / 100) / 10}s)`
	];

	if (result.status === 'passed' || result.status === 'skipped') return lines;

	for (const { type, description } of result.annotations) {
		if (type === 'members-wire' && description) lines.push(description);
	}

	for (const error of result.errors) {
		if (anonymous.has(basename(test.location.file)))
			lines.push(error.stack ?? error.message ?? 'Browser assertion failed.');
		else lines.push(`${category(error.message)} at ${at(error.location ?? test.location)}`);
	}

	return lines;
}

export default class JourneyReporter implements Reporter {
	printsToStdio() {
		return true;
	}

	onError(error: TestError) {
		console.error(safePreviewFailure(error.message) ?? 'Journey runner failed.');

		if (error.location) console.error(at(error.location));
	}

	onTestEnd(test: TestCase, result: TestResult) {
		console.log(diagnostics(test, result).join('\n'));
	}
}
