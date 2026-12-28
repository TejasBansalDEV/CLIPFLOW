// Runs every end-to-end group at the same time. Each has its own engine, data folder and ports.
import { spawn } from 'node:child_process';
const t = Date.now(), names = process.argv.slice(2).filter((a) => a[0] !== '-');
const r = await Promise.all((names.length ? names : ['pipeline', 'publish', 'data', 'ui']).map((n) => new Promise((done) => { let out = ''; const c = spawn(process.execPath, ['--no-warnings', `tests/${n}.test.mjs`], { env: { ...process.env, ...(process.env.OUT && { OUT: `${process.env.OUT}/${n}` }) } }); for (const s of [c.stdout, c.stderr]) s.on('data', (d) => { out += d; }); c.on('exit', (code) => { console.log(`== ${n} (${Math.round((Date.now() - t) / 1000)} s)\n${process.argv.includes('--quiet') && !code ? out.trim().split('\n').at(-1) : out}`); done(code); }); })));
process.exit(r.some(Boolean) ? 1 : 0);
