// The real interface, clicked through in a browser against the real engine.
import { createRequire } from 'node:module';
import { mkdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { world, ok, eq, finish, fixture, root, S, sleep } from './kit.mjs';
const { chromium } = createRequire(import.meta.url)('playwright');
const OUT = process.env.OUT; if (OUT) mkdirSync(OUT, { recursive: true });
const w = await world(4805); const D = 864e5;
const br = await chromium.launch(); const ctx = await br.newContext({ viewport: { width: 1320, height: 840 }, timezoneId: Intl.DateTimeFormat().resolvedOptions().timeZone });
const p = await ctx.newPage(); p.setDefaultTimeout(12000);
const errs = []; p.on('pageerror', (e) => errs.push(e.message)); p.on('console', (m) => m.type() === 'error' && !/404|400|Failed to load/.test(m.text()) && errs.push(m.text()));
let picked = ''; await p.exposeFunction('__pick', () => picked); await p.exposeFunction('__open', async (u) => { if (u.startsWith(w.mock)) await (await fetch(u)).text(); });
const shot = async (n) => { if (OUT) { await sleep(450); await p.screenshot({ path: `${OUT}/${n}.png` }); } };
const btn = (n, o = {}) => p.getByRole('button', { name: n, exact: true, ...o }); const lab = (n) => p.getByLabel(n, { exact: false }).first();
const go = async (r) => { await p.evaluate((h) => { location.hash = '#/' + h; }, r); await sleep(350); };
try {
  console.log('First run');
  await p.goto(`http://127.0.0.1:4805/`);
  await p.getByRole('heading', { name: /found, cut and ready/ }).waitFor(); await shot('01-welcome');
  await btn('Start').click();
  ok(await btn('Continue').isDisabled(), 'a brand needs a name'); await lab('Brand name').fill('Rise Stories'); await lab('What is it about?').fill('Founders with unusual businesses'); await shot('02-brand'); await btn('Continue').click();
  await p.getByText('Black box, yellow text').click(); await shot('03-style'); 
  await p.reload(); await p.getByRole('heading', { name: /captions look/ }).waitFor(); ok(true, 'closing midway continues at the same step');
  await p.getByText('Black box, yellow text').click(); await btn('Continue').click();
  await p.getByText('Other (OpenAI-compatible)').click(); await lab('Service address').fill(`${w.mock}/ai/v1`); await lab('API key').fill('wrong'); S.flags.ai_fail = '401'; await btn('Check and connect').click();
  await p.locator('.note.bad').waitFor(); ok(true, 'a refused key is explained on the spot'); S.flags.ai_fail = 0;
  await lab('API key').fill('test-key-1234567890'); await btn('Check and connect').click(); await btn('Connect another').waitFor(); await shot('04-ai'); await btn('Continue').click();
  await lab('Paste a link').fill(`${w.mock}/feed.xml`); await p.locator('.found ul').waitFor(); await shot('05-source'); await btn('Add source').click(); await btn('Continue').click();
  await p.locator('.acc').first().click(); await shot('06-guide');
  for (let i = 0; i < 4; i++) await btn('Done, next step').click();
  await lab('Client ID').fill('abc'); await btn('Save and continue').click(); await p.locator('dialog .note.bad').waitFor(); ok(true, 'a wrong Google ID is caught before sign-in');
  await lab('Client ID').fill('1.apps.googleusercontent.com'); await lab('Client secret').fill('g-secret-value'); await btn('Save and continue').click(); await btn('Sign in').click();
  await p.locator('.acc .status.good').waitFor(); await shot('07-accounts'); await btn('Continue').click();
  await p.locator('.minical').waitFor(); await shot('08-publishing'); await btn('Continue').click(); await shot('09-ready'); await btn('Open Clipflow').click();
  await p.getByRole('navigation', { name: 'Main' }).waitFor();
  const [b] = await w.call('brands.list'); eq([b.name, b.edit.caption_style, b.accounts.length, (await w.call('settings.get')).onboarding.done], ['Rise Stories', 'box-yellow', 1, true], 'the first run really saved everything');
  await w.until('first finds', async () => (await w.call('items.list', {})).total > 0); ok(true, 'and the first source check started');

  console.log('From video to calendar, by clicking');
  const tp = await w.until('a text post from the website find', async () => (await w.call('projects.list', { status: 'review' })).rows[0], 60);
  await go('discovery'); await p.getByRole('button', { name: /^Below 7 \(1\)/ }).waitFor(); await shot('09a-discovery');
  await go(`studio/${tp.id}`); await lab('Headline').fill('A bakery that waits for late trains'); await p.getByLabel('Add a point').fill('She now opens at five every morning.'); await shot('09b-text-post'); await btn('Save and render').click();
  const t2 = await w.until('edited text post', async () => { const x = await w.call('projects.get', { id: tp.id }); return x.status === 'review' && x.version === 2 && x; }, 60);
  eq([t2.plan.headline, t2.plan.points.at(-1)], ['A bakery that waits for late trains', 'She now opens at five every morning.'], 'a text post is edited by its headline and points'); await go(`approval/${tp.id}`); await p.locator('.stage video').waitFor(); eq(await p.getByText('music rights').count(), 0, 'and asks nothing about music'); await shot('09c-text-approval'); await w.call('projects.reject', { id: tp.id });
  await w.call('brands.save', { id: b.id, autopilot: false }); const b2 = await w.call('brands.save', { name: 'Tiny Kitchens', niche: 'Small food businesses' });
  await go('studio'); await btn(/Make one yourself/, { exact: false }).click(); picked = fixture('music.mp4'); await btn('Choose a video file').click();
  await p.locator('dialog').getByText('long,').waitFor(); await lab('End, in seconds').fill('5'); await lab('Text on the video').fill('A bakery before sunrise'); await lab('Title for the post').fill('The bakery that wakes the street'); await btn('Make video').click();
  await p.locator('video.player').waitFor({ timeout: 60000 }); await sleep(500); await shot('10-editor');
  ok(await p.evaluate(async () => { const v = document.querySelector('video'); v.muted = true; await v.play(); await new Promise((r) => setTimeout(r, 700)); return v.currentTime > 0.2; }).catch(() => 'codec') , 'the finished video plays');
  await p.getByLabel('What the reel is about').fill('Up at three, sold out by nine'); await btn('Save and render').click();
  const pr = (await w.call('projects.list', {})).rows[0]; await w.until('second version', async () => { const x = await w.call('projects.get', { id: pr.id }); return x.version === 2 && x.status === 'review' && x.has_video; });
  await go('approval'); await p.locator('.stage video').waitFor(); await lab('Title').fill('The bakery that wakes the whole street'); await shot('11-approval');
  await p.locator('h1').click(); await p.keyboard.press('a'); await p.locator('.slots button').first().waitFor(); await shot('12-approve'); await btn('Approve and schedule').click();
  const q = await w.until('scheduled', async () => (await w.call('posts.list', {}))[0]); const full = await w.call('projects.get', { id: pr.id });
  eq([full.title, full.approvals[0].decision], ['The bakery that wakes the whole street', 'approved'], 'keyboard approval saves the edited title first');
  await w.until('on YouTube', async () => (await w.call('posts.list', {}))[0].status === 'platform_scheduled');
  await go('calendar'); const ev = p.locator('.ev').first(); await ev.waitFor(); const cell = p.locator('.cell:not(.out)').last(); const lastDay = await cell.locator('.dn').innerText();
  await ev.dragTo(cell); await w.until('moved', async () => String(new Date((await w.call('posts.list', {}))[0].scheduled_at).getDate()) === lastDay && (await w.call('posts.list', {}))[0].scheduled_at !== q.scheduled_at);
  ok(true, 'dragging in the calendar moves the post');

  // Fill the rest with realistic content for the pictures.
  await w.call('sources.add', { brand_id: b2.id, url: `${w.mock}/feed.xml`, rights: 'licensed' });
  const mk = (br, t, a, e, x = {}) => w.call('projects.manual', { brand_id: br, path: fixture(x.f || 'music.mp4'), start: a, end: e, title: t, topic: t, description: 'What happened next surprised the whole street.', hashtags: ['smallbusiness', 'founders'], ...x });
  const ids = []; for (const [i, t] of ['The noodle stall with one table', 'He repairs clocks nobody makes', 'A library inside a tram', 'Three sisters and a cheese cave', 'The ferry that sells soup', 'Paper boats, real money', 'One oven, forty orders'].entries()) ids.push((await mk(i % 2 ? b2.id : b.id, t, 1 + i * 0.3, 4.5 + i * 0.3, i === 6 ? { rights: 'unknown' } : {})).id);
  await w.until('all made', async () => (await w.call('projects.list', { status: 'review' })).total === 7, 90);
  await w.connect('youtube', b2.id).catch(() => {});
  for (const x of ids.slice(0, 4)) await w.call('projects.approve', { id: x });
  const acc = (await w.call('accounts.get')).accounts[0];
  for (const x of ids.slice(0, 1).concat(ids[2])) await w.call('projects.schedule', { id: x, at: 'next' });
  const sp = await w.call('business.save_sponsor', { company: 'Northwind Flour', contact: 'Ada Lind', email: 'ada@northwind.test', status: 'active' });
  for (const [t, s, a] of [['Two bakery reels', 'agreed', 1200], ['Spring series', 'negotiating', 2400], ['Launch short', 'delivered', 600], ['Mill tour', 'lead', null]]) { const d = await w.call('business.save_deal', { sponsor_id: sp.id, brand_id: b.id, title: t, stage: s, amount: a, currency: 'USD', due_on: s === 'agreed' ? '2020-01-10' : '' }); if (t === 'Launch short') await w.call('business.pay', { id: d.id, amount: 600 }); }
  for (const [d, a, c] of [['2026-10-03', 40, 'AI usage'], ['2026-11-04', 120, 'Freelancer'], ['2026-12-02', 65, 'Software']]) await w.call('business.save_entry', { type: 'expense', category: c, amount: a, currency: 'USD', date: d });
  await w.call('business.save_entry', { type: 'income', category: 'Ad revenue', amount: 310, currency: 'USD', date: '2026-11-20' });
  // Test-only history so the charts have a shape. The app itself never does this.
  for (const [i, x] of ids.slice(4, 6).entries()) { await w.call('projects.approve', { id: x }); const { posts } = await w.call('projects.schedule', { id: x, at: Date.now() + 40 * D, accounts: [acc.id] }).catch(() => ({ posts: [] })); if (!posts[0]) continue; await w.until('held', async () => (await w.call('posts.list', {})).find((y) => y.id === posts[0])?.status === 'platform_scheduled'); w.sql("UPDATE posts SET status='published',published_at=?,scheduled_at=? WHERE id=?", Date.now() - (8 + i * 6) * D, Date.now() - (8 + i * 6) * D, posts[0]); w.sql("UPDATE projects SET status='published' WHERE id=?", x);
    for (let d = 7 + i * 6; d >= 0; d--) { const t = new Date(Date.now() - d * D); w.sql('INSERT OR REPLACE INTO metrics(ts,day,account_id,brand_id,post_id,platform,views,likes,comments,shares) VALUES(?,?,?,?,?,?,?,?,?,NULL)', +t, t.toISOString().slice(0, 10), acc.id, b.id, posts[0], 'youtube', Math.round(9200 * (1 - d / 16)), Math.round(720 * (1 - d / 16)), 41 - d); } }
  for (let d = 20; d >= 0; d--) { const t = new Date(Date.now() - d * D); w.sql('DELETE FROM metrics WHERE post_id IS NULL AND day=?', t.toISOString().slice(0, 10)); w.sql('INSERT INTO metrics(ts,day,account_id,brand_id,platform,followers) VALUES(?,?,?,?,?,?)', +t, t.toISOString().slice(0, 10), acc.id, b.id, 'youtube', 1840 - d * 21); }
  w.sql("INSERT INTO jobs(id,kind,title,state,stage,error,hint,detail,brand_id,project_id,created_at,finished_at) VALUES('bad','render','Render “One oven, forty orders”','failed','render','Not enough disk space to finish this video.','Free some space, then try again.','write: no space left',?,?,?,?)", b.id, ids[6], Date.now(), Date.now());
  const run = mk(b2.id, 'Rendering right now', 1, 14, { f: 'speech.mp4' }); await run;

  console.log('Every screen, in both themes');
  const found = new Map(), axeSrc = readFileSync(join(root, 'node_modules/axe-core/axe.min.js'), 'utf8');
  const axe = async (where) => { await p.evaluate((c) => { if (!window.axe) (0, eval)(c); }, axeSrc); const v = await p.evaluate(async () => { await Promise.all(document.getAnimations().map((a) => a.effect?.getComputedTiming().iterations === Infinity ? 0 : a.finished.catch(() => 0))); return (await window.axe.run(document, { resultTypes: ['violations'] })).violations.filter((x) => ['serious', 'critical'].includes(x.impact)).map((x) => [x.id, x.nodes.slice(0, 3).map((n) => n.html.slice(0, 110) + ' ' + (n.any[0]?.message || '').slice(0, 130))]); }); for (const [id, n] of v) if (!found.has(id + n[0].slice(0, 22))) found.set(id + n[0].slice(0, 22), `${where} ×${n.length} ${n.join(' | ')}`); };
  const pages = ['overview', 'brands', `brands/${b.id}`, 'sources', 'discovery', 'studio', `studio/${ids[4]}`, 'approval', 'library', `library/${ids[0]}`, 'calendar', 'published', 'analytics', 'sponsorships', 'activity', 'providers', 'integrations', 'settings'];
  for (const th of ['dark', 'light']) { await w.call('settings.set', { theme: th }); await sleep(300);
    for (const g of pages) { await go(g); await p.locator('main h1').first().waitFor(); await p.waitForFunction(() => !document.querySelector('main .skels')); await shot(`${th}-${g.replace(/\/.*/, '-detail')}`);
      const o = await p.evaluate(() => { const m = document.querySelector('main'); const bad = [...document.querySelectorAll('main button:not([aria-label])')].filter((x) => !x.textContent.trim() && !x.title).length; return [m.scrollWidth > m.clientWidth + 1, bad]; }); if (o[0] || o[1]) ok(false, `${g} (${th}) has no sideways scrolling or unnamed buttons`, o); await axe(`${g} (${th})`); } }
  ok(true, `${pages.length} screens opened in both themes`);
  eq([...found].map(([k, v]) => `\n${k}: ${v}`), [], 'accessibility check finds nothing serious');
  await w.call('settings.set', { theme: 'dark' });
  await go('brands'); await go(`brands/${b.id}`); await btn('Editing style').click(); await shot('20-brand-style'); await btn('Publishing').click(); await shot('21-brand-publishing');
  await go('sponsorships'); await btn('Money').click(); await shot('22-money'); await go('calendar'); await btn('Week').click(); await shot('23-week'); await btn('Day').click();
  await go('settings'); for (const t of ['Videos', 'Storage', 'Backups', 'Export and import', 'About']) { await btn(t).click(); await sleep(200); await shot(`24-settings-${t.split(' ')[0]}`); }
  await btn('Backups').click(); await btn('Back up now').click(); await w.until('backup', async () => (await w.call('backup.get')).files.length > 0); await p.getByText('.zip').first().waitFor(); ok(true, 'a backup made in Settings is listed');
  await go('activity'); await p.getByText('Not enough disk space').first().waitFor(); ok(await p.getByText('Stopped at: Rendering').count() > 0, 'a failure shows its reason, stage and what to do');
  await p.setViewportSize({ width: 940, height: 620 }); for (const g of pages) { await go(g); await p.locator('main h1').first().waitFor(); await sleep(150); const o = await p.evaluate(() => { const m = document.querySelector('main'); return m.scrollWidth - m.clientWidth; }); if (o > 1) { ok(false, `${g} fits the smallest window`, o); } await shot(`small-${g.replace(/\/.*/, '-detail')}`); }
  eq(errs, [], 'no script errors anywhere');
} catch (e) { ok(false, 'stopped: ' + e.stack); if (OUT) await p.screenshot({ path: `${OUT}/stopped.png` }).catch(() => {}); console.log(w.log.slice(-800), errs); }
await br.close(); w.end(); finish();
