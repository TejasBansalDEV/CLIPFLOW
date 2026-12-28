import { useEffect, useRef, useState } from 'react';
import { FileVideo, Folder, Globe, Instagram, Link2, MoreHorizontal, Plus, RefreshCw, Rss, Trash2, Youtube, Loader2 } from 'lucide-react';
import { Any, RIGHTS, ago, ask, call, cx, pick, plural, toast, useBrand, useBrands, useQ } from '../lib';
import { BrandTag, Btn, Empty, Field, Head, Input, Modal, Note, Panel, Select, Skel, Status, Toggle } from '../kit';

export const KIND: Record<string, [string, Any]> = { youtube_channel: ['YouTube channel', Youtube], youtube_playlist: ['YouTube playlist', Youtube], youtube_video: ['YouTube video', Youtube], instagram: ['Instagram profile', Instagram], rss: ['News feed', Rss], website: ['Website', Globe], video_url: ['Video link', Link2], file: ['Video file', FileVideo], folder: ['Folder', Folder] };
export const KindIcon = ({ k }: { k: string }) => { const I = KIND[k]?.[1] || Globe; return <I />; };

/** Paste anything; shows what Clipflow recognised before it is added. */
export function AddSource({ brand, onDone, compact }: Any) {
  const brands = useBrands() || []; const [b, setB] = useState(brand || ''); const [url, set] = useState(''); const [found, setFound] = useState<Any>(null); const [err, setErr] = useState<Any>(null); const [busy, setBusy] = useState(false); const [rights, setRights] = useState('unknown'); const [folder, setFolder] = useState(''); const n = useRef(0);
  useEffect(() => { if (!b && brands.length) setB(brands[0].id); }, [brands.length]);
  useEffect(() => { setFound(null); setErr(null); const q = url.trim(); if (q.length < 4) return; const k = ++n.current; setBusy(true); const t = setTimeout(() => call('sources.detect', { url: q }).then((d) => { if (k === n.current) { setFound(d); if (d.rights) setRights(d.rights); } }, (e) => { if (k === n.current) setErr(e); }).finally(() => { if (k === n.current) setBusy(false); }), 550); return () => clearTimeout(t); }, [url]);
  const add = async () => { const s = await call('sources.add', { brand_id: b, url: url.trim(), rights, folder }); toast({ level: 'success', title: `${s.name} added` }); set(''); setFound(null); onDone?.(s); };
  return <div className="stack">
    <Field label="Paste a link" hint="A YouTube channel, website, news feed, Instagram profile or video link"><Input value={url} onChange={set} autoFocus={!compact} placeholder="https://www.youtube.com/@channel" /></Field>
    <div className="row"><Btn small icon={FileVideo} onClick={async () => { const f = await pick('video'); if (f) set(f); }}>Video file</Btn><Btn small icon={Folder} onClick={async () => { const f = await pick('folder'); if (f) set(f); }}>Watch a folder</Btn></div>
    {busy && url.trim().length > 3 && !found && <p className="row muted"><Loader2 className="spin" />Looking at that link…</p>}
    {err && <Note tone="bad" title={err.message}>{err.hint}</Note>}
    {found && <><div className="found"><div className="row nowrap"><KindIcon k={found.kind} /><b className="cut-t">{found.name || found.url}</b><span className="muted smallt">{KIND[found.kind]?.[0]}</span></div>{found.preview.length > 0 && <ul>{found.preview.slice(0, compact ? 3 : 5).map((p: Any) => <li key={p.url} className="cut-t">{p.title}</li>)}</ul>}</div>
      {found.warning && <Note tone="warn" title="Added, but not readable yet">{found.warning}</Note>}
      <div className="form">{!brand && <Field label="Brand"><Select value={b} onChange={setB} options={brands.map((x) => [x.id, x.name])} /></Field>}<Field label="May you use this material?" hint={RIGHTS.find((r) => r[0] === rights)![2]}><Select value={rights} onChange={setRights} options={RIGHTS.map(([v, l]) => [v, l])} /></Field>{!compact && <Field label="Group (optional)"><Input value={folder} onChange={setFolder} placeholder="News" /></Field>}</div>
      <div><Btn kind="primary" icon={Plus} onClick={add} disabled={!b}>Add source</Btn></div></>}
  </div>;
}

export default function Sources() {
  const brand = useBrand(); const { data, error } = useQ<Any[]>('sources.list', { brand }, 'sources brands items'); const [add, setAdd] = useState(false); const [edit, setEdit] = useState<Any>(null);
  const groups = [...new Set((data || []).map((s) => s.folder || ''))].sort((a, b) => (a === '' ? 1 : b === '' ? -1 : a.localeCompare(b)));
  return <div className="page"><Head title="Source Monitor" sub="Clipflow checks these regularly and collects anything new. Nothing is collected twice."><Btn icon={RefreshCw} disabled={!data?.length} onClick={async () => { for (const s of data!.filter((s) => s.enabled)) await call('sources.check', { id: s.id }); toast({ title: 'Checking all active sources' }); }}>Check all</Btn><Btn kind="primary" icon={Plus} onClick={() => setAdd(true)}>Add source</Btn></Head>
    {error && <Note tone="bad" title={error.message} />}
    {!data ? <Skel /> : !data.length ? <Panel><Empty title="No sources yet" action={<Btn kind="primary" icon={Plus} onClick={() => setAdd(true)}>Add source</Btn>}>Add a channel, website or folder and Clipflow starts watching it.</Empty></Panel>
      : groups.map((g) => <Panel flush key={g} title={g || (groups.length > 1 ? 'Everything else' : plural(data.length, 'source'))}><div className="list first">{data.filter((s) => (s.folder || '') === g).map((s) => <div key={s.id} className={cx(!s.enabled && 'faded')}><span className="kico"><KindIcon k={s.kind} /></span><div className="grow"><b className="cut-t" style={{ display: 'block' }}>{s.name}</b>
        {s.last_status === 'error' ? <span className="smallt" style={{ color: 'var(--bad)' }}>{s.last_error} {s.last_hint}</span> : <span className="muted smallt">{KIND[s.kind]?.[0]}. {s.enabled ? `Checked ${ago(s.last_checked_at)}` : 'Switched off'}. {plural(s.items, 'find')} so far.</span>}</div>
        {!brand && <BrandTag name={s.brand_name} color={s.brand_color} />}{s.last_status === 'error' ? <Status s="error" /> : null}<button className="rights" onClick={() => setEdit(s)} title="Change rights">{RIGHTS.find((r) => r[0] === s.rights)?.[1]}</button>
        <Btn small kind="ghost" icon={RefreshCw} title="Check now" onClick={() => call('sources.check', { id: s.id })} /><Btn small kind="ghost" icon={MoreHorizontal} title="Edit source" onClick={() => setEdit(s)} /></div>)}</div></Panel>)}
    {add && <Modal title="Add a source" onClose={() => setAdd(false)}><AddSource brand={brand} onDone={() => setAdd(false)} /></Modal>}
    {edit && <EditSource s={edit} close={() => setEdit(null)} />}</div>;
}
function EditSource({ s, close }: Any) {
  const [e, set] = useState({ ...s, enabled: !!s.enabled }); const up = (p: Any) => set({ ...e, ...p });
  return <Modal title={s.name} onClose={close} foot={<><Btn kind="danger" icon={Trash2} onClick={async () => { if (await ask({ title: `Remove ${s.name}?`, body: 'Clipflow stops watching it. Finds and videos you already have are kept.', ok: 'Remove', danger: true })) { await call('sources.remove', { id: s.id }); close(); } }}>Remove</Btn><span className="grow" /><Btn onClick={close}>Cancel</Btn><Btn kind="primary" onClick={async () => { await call('sources.update', { id: s.id, name: e.name, folder: e.folder, rights: e.rights, rights_note: e.rights_note, interval_min: +e.interval_min, ...(e.enabled !== !!s.enabled && { enabled: e.enabled }) }); close(); }}>Save</Btn></>}>
    <p className="muted cut-t">{s.url}</p><Toggle on={e.enabled} onChange={(v: boolean) => up({ enabled: v })} label="Watch this source" />
    <div className="form"><Field label="Name"><Input value={e.name} onChange={(v: string) => up({ name: v })} /></Field><Field label="Group"><Input value={e.folder} onChange={(v: string) => up({ folder: v })} /></Field>
      <Field label="Check every"><Select value={String(e.interval_min)} onChange={(v: string) => up({ interval_min: +v })} options={[...new Set([30, 60, 180, 360, 720, 1440, s.interval_min])].sort((a: Any, b: Any) => a - b).map((m: Any) => [String(m), m < 60 ? `${m} minutes` : m === 60 ? '1 hour' : m < 1440 ? `${Math.round(m / 60)} hours` : `${Math.round(m / 1440)} day`])} /></Field><Field label="May you use this material?"><Select value={e.rights} onChange={(v: string) => up({ rights: v })} options={RIGHTS.map(([v, l]) => [v, l])} /></Field>
      <Field wide label="Notes about the rights" hint="For example: licence number, or who gave permission and when"><Input value={e.rights_note} onChange={(v: string) => up({ rights_note: v })} /></Field></div></Modal>;
}
