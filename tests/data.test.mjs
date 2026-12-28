// Business records, backups, restore, export/import, jobs and tidying.
import { spawnSync } from 'node:child_process';
import { world, ok, eq, finish, fixture, S, sleep } from './kit.mjs';
import { mkdtempSync, readFileSync, readdirSync, writeFileSync, existsSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
const w = await world(4803), w2 = await world(4804);
try {
  const b = await w.call('brands.save', { name: 'Rise', niche: 'Founders' });
  await w.ai(); await w.apps(); await w.connect('youtube', b.id);
  await w.call('sources.add', { brand_id: b.id, url: `${w.mock}/feed.xml`, rights: 'licensed' });
  const v = await w.video(b.id);
  await w.call('projects.approve', { id: v.id });
  await w.call('projects.schedule', { id: v.id, at: Date.now() + 2 * 864e5 });

  console.log('Business');
  const s = await w.call('business.save_sponsor', { company: 'Acme, "Ltd"', contact: 'Sam', email: 'sam@acme.test' });
  ok(await w.err('business.save_sponsor', { company: 'X', email: 'nope' }), 'a bad email address is refused');
  const d = await w.call('business.save_deal', { sponsor_id: s.id, brand_id: b.id, title: 'Winter reels', stage: 'agreed', amount: 1200.5, currency: 'USD', due_on: '2020-01-01' });
  eq((await w.call('business.sponsors')).deals[0].payment, 'overdue', 'a late payment is shown as overdue');
  await w.call('business.pay', { id: d.id, amount: 500.25 });
  ok(/more than/.test((await w.err('business.pay', { id: d.id, amount: 900 })).message), 'cannot record more than what is owed');
  await w.call('business.save_entry', { type: 'expense', category: 'Software', amount: 19.99, currency: 'INR', date: '2026-12-01', description: '=1+1' });
  let l = await w.call('business.ledger');
  eq(l.totals.map((t) => [t.currency, t.income, t.expense]).sort(), [['INR', 0, 19.99], ['USD', 500.25, 0]], 'currencies are kept apart');
  eq(l.owed, [{ currency: 'USD', owed: 700.25 }], 'what is still owed');
  ok(/Payments were recorded/.test((await w.err('business.remove', { what: 'sponsor', id: s.id })).message), 'a sponsor with payments cannot vanish from the books');
  await w.call('business.remove', { what: 'entry', id: l.rows.find((r) => r.deal_id).id });
  eq((await w.call('business.sponsors')).deals[0].paid, 0, 'removing a payment puts the campaign right again');
  await w.call('business.pay', { id: d.id, amount: 1200.5 });
  ok((await w.call('business.deal', { id: d.id })).events.length >= 4, 'campaign history is kept');

  console.log('Export and import');
  const dir = mkdtempSync(join(tmpdir(), 'exp-'));
  const { files } = await w.call('export.run', { dir, parts: ['settings', 'brands', 'sources', 'business'] });
  const csv = await w.call('export.run', { dir, format: 'csv' });
  const all = readdirSync(dir).map((f) => readFileSync(join(dir, f), 'utf8')).join('\n');
  ok(!/test-key|yt-refresh|yt-access|g-secret|m-secret|googleusercontent/.test(all), 'no key, sign-in or app detail in any exported file');
  ok(csv.files.length === 3 && all.includes('"Acme, ""Ltd"""') && all.includes("'=1+1"), 'CSV is correctly quoted and safe in Excel');
  const prev = await w2.call('import.run', { path: files[0] });
  eq((await w2.call('brands.list')).length, 0, 'the preview changes nothing');
  ok(prev.changes.some((c) => /Rise: added/.test(c.text)), 'the preview lists what will change', prev);
  await w2.call('import.run', { path: files[0], apply: true });
  const bz = await w2.call('business.sponsors'), nb = (await w2.call('brands.list'))[0];
  eq([nb.name, nb.niche, nb.sources, bz.deals[0].brand_name, (await w2.call('business.ledger')).rows.length], ['Rise', 'Founders', 1, 'Rise', 2], 'everything arrives on another PC, linked to the right brand');
  await w2.call('import.run', { path: files[0], apply: true });
  eq([(await w2.call('brands.list')).length, (await w2.call('business.ledger')).rows.length], [1, 2], 'importing twice does not double anything');
  writeFileSync(join(dir, 'x.json'), '{}');
  ok(await w2.err('import.run', { path: join(dir, 'x.json') }), 'other files are refused');

  console.log('Backup and restore');
  await w.call('settings.set', { backup_videos: true, backup_keep: 2 });
  for (let i = 0; i < 3; i++) { const was = (await w.call('backup.get')).last?.at || 0; await w.call('backup.now'); await w.until('backup', async () => ((await w.call('backup.get')).last?.at || 0) > was); await sleep(1100); }
  const bk = await w.call('backup.get');
  eq(bk.files.length, 2, 'only the chosen number of backups is kept');
  const before = await w.call('projects.get', { id: v.id });
  const zip = join(dir, 'moved.zip'); writeFileSync(zip, readFileSync(bk.files[0].path));
  const r = await w2.call('backup.restore', { path: zip });
  // Windows ties keys to the account, and this test restores within the same one.
  if (process.platform === 'win32') eq(r.reconnect, [], 'the same Windows account keeps its sign-ins');
  else ok(r.reconnect.includes('Rise Stories') && r.reconnect.includes('Test AI'), 'on another PC it names what to reconnect', r);
  ok(existsSync(r.saved_first), 'the earlier state was saved first');
  const after = await w2.call('projects.get', { id: v.id });
  eq([after.title, after.history.length, after.approvals.length, after.plan], [before.title, before.history.length, before.approvals.length, before.plan], 'videos with full history are back');
  eq(after.posts[0].status, 'needs_verification', 'old schedules never publish by themselves after a restore');
  const m = await fetch(`http://127.0.0.1:4804/media/version/${after.current_version_id}/video`, { headers: { range: 'bytes=0-99' } });
  eq([m.status, (await m.arrayBuffer()).byteLength], [206, 100], 'the restored video plays');
  eq((await w2.call('business.ledger')).totals.length, 2, 'business records are back');
  ok(/not a Clipflow backup/.test((await w2.err('backup.restore', { path: files[0] })).message), 'other files are refused');
  eq((await fetch('http://127.0.0.1:4804/media/version/..%2f..%2fetc/video')).status, 404, 'only files Clipflow recorded can be opened');

  console.log('Low memory and controls');
  const same = async (mb) => { await w.kill(); await w.boot({ CLIPFLOW_FREE_MB: String(mb) }); };
  await same(700);
  const low = await w.video(b.id, 'Low memory');
  eq([low.width, low.height, low.profile], [1080, 1920, 'full'], '700 MB free still renders full quality');
  await same(300);
  const { id } = await w.call('projects.manual', { brand_id: b.id, path: fixture('music.mp4'), start: 1, end: 5, title: 'No memory', topic: 'x' });
  const j = await w.until('waits for memory', async () => (await w.call('jobs.get')).queue.find((x) => x.project_id === id && x.state === 'waiting'));
  ok(/memory/i.test(j.wait_reason), 'too little memory → waits and says so', j.wait_reason);
  await w.call('jobs.control', { id: j.id, action: 'cancel' });
  await w.until('stopped', async () => (await w.call('projects.get', { id })).status === 'failed');
  await same(16000);
  await w.call('projects.rework', { id, scope: 'all' }).catch(() => {});
  await w.call('jobs.pause', { paused: true });
  await w.kill(); await w.boot({ CLIPFLOW_FREE_MB: '16000' });
  ok((await w.call('jobs.get')).paused, 'a pause survives a restart');
  await w.call('jobs.pause', { paused: false });
  // The same clip with plenty of memory must look the same as with little.
  const rich = await w.video(b.id, 'Low memory');
  const at = (x) => w.sql('SELECT video_path FROM versions WHERE project_id=? ORDER BY number LIMIT 1', x.id)[0].video_path;
  const cmp = spawnSync(process.env.CLIPFLOW_FFMPEG || 'ffmpeg', ['-hide_banner', '-i', at(low), '-i', at(rich), '-lavfi', 'ssim', '-f', 'null', '-'], { encoding: 'utf8' }).stderr;
  const ssim = +(cmp.match(/All:([\d.]+)/)?.[1] || 0), size = statSync(at(low)).size / statSync(at(rich)).size;
  ok(ssim > 0.985, `little memory looks the same as plenty (similarity ${ssim}, file size ×${size.toFixed(2)})`);

  console.log('Tidying');
  w.sql("UPDATE versions SET created_at=0"); 
  await w.call('projects.edit_copy', { id: low.id, title: 'New text, same video' });
  w.sql("DELETE FROM settings WHERE key='last:cleanup'");
  w.sql("INSERT INTO jobs(id,kind,title,created_at) VALUES('c1','cleanup','Tidy',1)");
  await w.until('tidied', async () => w.sql("SELECT state FROM jobs WHERE id='c1'")[0]?.state === 'done' || !w.sql("SELECT 1 FROM jobs WHERE id='c1'")[0]);
  const f = w.sql('SELECT video_path FROM versions WHERE id=(SELECT current_version_id FROM projects WHERE id=?)', low.id)[0].video_path;
  ok(statSync(f).size > 1000, 'tidying never removes a video that is still in use');
  ok(/exactly/.test((await w.err('brands.delete', { id: b.id, confirm: 'rise' })).message), 'deleting a brand needs its exact name');
} catch (e) { ok(false, 'stopped: ' + e.stack); console.log(w.log.slice(-1500)); }
w2.end(); w.end(); finish();
