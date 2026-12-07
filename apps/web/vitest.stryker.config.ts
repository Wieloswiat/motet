import { defineConfig } from 'vitest/config';

export default defineConfig({
	test: {
		environment: 'node',
		expect: { requireAssertions: true },
		include: [
			'src/lib/plc/*.test.ts',
			'src/lib/owner-key/*.test.ts',
			'src/routes/w/*/play/records.test.ts',
			'src/routes/world-target.test.ts'
		]
	}
});
