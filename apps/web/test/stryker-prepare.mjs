import { execFileSync } from 'node:child_process';

execFileSync('../../node_modules/.bin/svelte-kit', ['sync'], { stdio: 'inherit' });

execFileSync('../../node_modules/.bin/panda', ['codegen'], { stdio: 'inherit' });
