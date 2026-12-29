import { ReactNode, useEffect, useId, useRef, useState } from 'react';
import { AlertTriangle, Check, CheckCircle2, ChevronDown, Info, Instagram, Facebook, Loader2, Youtube, X, XCircle, Film } from 'lucide-react';
import { Any, PLATFORM, STATUS, ask, call, cx, dialog, drop, fail, go, media, secs, toast, toasts, useQ } from './lib';

export function Btn({ kind = 'plain', icon: I, children, onClick, small, title, disabled, ...r }: Any) {
  const [busy, set] = useState(false);
  const live = useRef(true); useEffect(() => { live.current = true; return () => { live.current = false; }; }, []);
  return <button type="button" {...r} title={title} aria-label={children ? undefined : title} className={cx('btn', kind, small && 'small', !children && 'square', r.className)} disabled={disabled || busy} onClick={async (e) => {
    const p = onClick?.(e); if (p?.then) { set(true); try { await p; } catch (x) { fail(x); } finally { if (live.current) set(false); } }
  }}>{busy ? <Loader2 className="spin" /> : I && <I />}{children}</button>;
}
export const Status = ({ s, text }: { s: string; text?: string }) => { const [l, t] = STATUS[s] || [s, 'mute']; return <span className={`status ${t}`}><i />{text || l}</span>; };
export const Dot = ({ c }: { c: string }) => <i className="dot" style={{ background: c }} />;
export const BrandTag = ({ name, color }: Any) => (name ? <span className="brandtag"><Dot c={color} />{name}</span> : null);
export const PIcon = ({ p }: { p: string }) => { const I = ({ youtube: Youtube, instagram: Instagram, facebook: Facebook } as Any)[p] || Film; return <I aria-label={PLATFORM[p]} className="picon" />; };
export const Head = ({ title, sub, children }: { title: ReactNode; sub?: ReactNode; children?: ReactNode }) => <header className="head"><div><h1>{title}</h1>{sub && <p>{sub}</p>}</div><div className="actions">{children}</div></header>;
export const Panel = ({ title, right, children, className, flush }: Any) => <section className={cx('panel', flush && 'flush', className)}>{(title || right) && <div className="panel-h"><h2>{title}</h2>{right}</div>}{children}</section>;
export const Empty = ({ title, children, action, small }: Any) => <div className={cx('empty', small && 'small')}><svg viewBox="0 0 120 64" aria-hidden><rect x="4" y="6" width="112" height="52" rx="6" /><path d="M4 18h112M4 46h112" /><path className="cut" d="M76 0 44 64" /></svg><h3>{title}</h3><p>{children}</p>{action}</div>;
export const Skel = ({ n = 3, h = 64 }) => <div className="skels" aria-busy="true">{Array.from({ length: n }, (_, i) => <div key={i} className="skel" style={{ height: h, animationDelay: `${i * 90}ms` }} />)}</div>;
export const Problem = ({ e, retry }: Any) => <div className="note bad"><XCircle /><div><b>{e.message}</b>{e.hint && <p>{e.hint}</p>}</div>{retry && <Btn small onClick={retry}>Try again</Btn>}</div>;
export const Note = ({ tone = 'info', title, children, action }: Any) => { const I = { info: Info, warn: AlertTriangle, bad: XCircle, good: CheckCircle2 }[tone as string]; return <div className={`note ${tone}`}><I /><div>{title && <b>{title}</b>}{children && <p>{children}</p>}</div>{action}</div>; };

export function Field({ label, hint, children, error, wide }: Any) { return <label className={cx('field', wide && 'wide')}><span className="lab">{label}</span>{children}{error ? <span className="err">{error}</span> : hint && <span className="hint">{hint}</span>}</label>; }
export const Input = ({ value, onChange, ...r }: Any) => <input {...r} value={value ?? ''} onChange={(e) => onChange(r.type === 'number' ? (e.target.value === '' ? null : +e.target.value) : e.target.value)} />;
export const Area = ({ value, onChange, max, ...r }: Any) => <span className="area"><textarea rows={3} {...r} value={value ?? ''} onChange={(e) => onChange(e.target.value)} />{max && <em className={cx((value || '').length > max && 'over')}>{(value || '').length}/{max}</em>}</span>;
export const Select = ({ value, onChange, options, ...r }: Any) => <span className="select"><select {...r} value={value ?? ''} onChange={(e) => onChange(e.target.value)}>{options.map(([v, l]: Any) => <option key={v} value={v}>{l}</option>)}</select><ChevronDown /></span>;
export const Toggle = ({ on, onChange, label, hint, disabled }: Any) => <label className={cx('toggle', disabled && 'off')}><span><b>{label}</b>{hint && <small>{hint}</small>}</span><input type="checkbox" role="switch" checked={!!on} disabled={disabled} onChange={(e) => onChange(e.target.checked)} /><i /></label>;
export const Seg = ({ value, onChange, options, label }: Any) => <div className="seg" role="group" aria-label={label}>{options.map(([v, l]: Any) => <button key={v} type="button" aria-pressed={v === value} onClick={() => onChange(v)}>{l}</button>)}</div>;
export const Choice = ({ value, onChange, options, name }: Any) => { const id = useId(); return <div className="choices" role="radiogroup" aria-label={name}>{options.map(([v, l, d]: Any) => <label key={v} className={cx('choice', v === value && 'on')}><input type="radio" name={id} checked={v === value} onChange={() => onChange(v)} /><span><b>{l}</b>{d && <small>{d}</small>}</span>{v === value && <Check />}</label>)}</div>; };
export const Bar = ({ v }: { v: number | null }) => <div className={cx('bar', v == null && 'wait')} role="progressbar" aria-label="Progress" aria-valuenow={v == null ? undefined : Math.round(v * 100)}><i style={{ width: v == null ? '30%' : `${Math.round(v * 100)}%` }} /></div>;

export function Thumb({ id, dur, className }: { id?: string; dur?: number; className?: string }) {
  const [bad, set] = useState(false); useEffect(() => set(false), [id]);
  return <span className={cx('thumb', className)}>{id && !bad ? <img src={media(`version/${id}/thumb`)} alt="" loading="lazy" onError={() => set(true)} /> : <Film />}{dur ? <em>{secs(dur)}</em> : null}</span>;
}
export const Player = ({ id, src, className, refx }: Any) => <video key={id || src} ref={refx} className={cx('player', className)} src={src || media(`version/${id}/video`)} poster={id && media(`version/${id}/thumb`)} controls playsInline preload="metadata" />;

export function Modal({ title, onClose, children, foot, wide }: Any) {
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => { const d = ref.current!; if (!d.open) d.showModal(); return () => d.close(); }, []);
  return <dialog ref={ref} className={cx('modal', wide && 'wide')} onCancel={(e) => { e.preventDefault(); onClose(); }} aria-label={title}>
    <div className="modal-h"><h2>{title}</h2><Btn kind="ghost" icon={X} title="Close" onClick={onClose} /></div><div className="modal-b">{children}</div>{foot && <div className="modal-f">{foot}</div>}</dialog>;
}
export function Dialogs() {
  const d = dialog.use(); const [v, set] = useState(''); useEffect(() => set(''), [d]);
  if (!d) return null;
  const okay = () => { if (d.input && !d.optional && !v.trim()) return; d.done(d.input ? v.trim() : 'yes'); };
  return <Modal title={d.title} onClose={() => d.done(null)} foot={<><Btn onClick={() => d.done(null)}>Cancel</Btn><Btn kind={d.danger ? 'danger' : 'primary'} onClick={okay} disabled={d.input && !d.optional && !v.trim()}>{d.ok || 'OK'}</Btn></>}>
    {d.body && <div className="prose">{d.body}</div>}
    {d.input && <Field label={d.input}>{d.multiline ? <Area value={v} onChange={set} placeholder={d.placeholder} autoFocus /> : <Input value={v} onChange={set} placeholder={d.placeholder} autoFocus onKeyDown={(e: Any) => e.key === 'Enter' && okay()} />}</Field>}
  </Modal>;
}
export function Toasts() {
  const l = toasts.use();
  return <div className="toasts" role="status" aria-live="polite">{l.map((t) => { const I = ({ success: CheckCircle2, error: XCircle, warning: AlertTriangle } as Any)[t.level] || Info; return <div key={t.id} className={cx('toast', t.level)}><I /><div onClick={() => { if (t.link) { go(t.link); drop(t.id); } }} className={t.link && 'link'}><b>{t.title}</b>{t.body && <p>{t.body}</p>}</div><button aria-label="Dismiss" onClick={() => drop(t.id)}><X /></button></div>; })}</div>;
}
/** Live picture of how captions will look. Matches the renderer's sizes. */
export function CaptionPreview({ style, className, topic, children }: { style: Any; className?: string; topic?: string; children?: ReactNode }) {
  const words = ['This', 'is', 'how', 'it', 'looks']; const [i, set] = useState(0);
  useEffect(() => { const t = setInterval(() => set((x) => (x + 1) % words.length), 420); return () => clearInterval(t); }, []);
  const s = style.caption_style, box = s?.startsWith('box'), up = (t: string) => (style.caps ? t.toUpperCase() : t);
  const hi = (s === 'box-highlight' || s === 'clean') && style.animate !== false;
  const font = { fontFamily: style.font === 'Anton' ? 'Anton' : style.font === 'Inter' ? 'Instrument Sans Variable' : 'Montserrat', fontWeight: style.font === 'Anton' ? 400 : 800 };
  return <div className={cx('cap-prev', style.caption_pos, className)} style={font}>{children}
    {(style.hook !== false || topic) && <div className="cp-hook"><span>{up(topic || 'Nobody believed')}</span>{!topic && <span className={s === 'box-yellow' ? '' : 'y'}>{up('it would work')}</span>}</div>}
    {!topic && <div className={cx('cp-line', box && 'box', s === 'box-yellow' && 'y')}>{words.map((w, k) => <span key={k} className={cx(hi && k === i && 'y')}>{up(w)} </span>)}</div>}
    {style.progress_bar && <i className="cp-bar" />}
  </div>;
}
export const Shortcut = ({ k }: { k: string }) => <kbd>{k}</kbd>;

/** The one place that switches the downloader on. It always explains the rights first. */
export async function turnOnDownloader() {
  if (!(await ask({ title: 'Turn on the downloader?', body: <><p>It fetches videos from YouTube and other sites so Clipflow can cut clips from them.</p><p>YouTube's terms do not allow downloads without permission, and other people's videos are usually protected by copyright. Use it only for material you own or may use. Clipflow asks for a rights check, but that gives no legal protection.</p></>, ok: 'I understand, turn it on' }))) return;
  await call('settings.set', { downloader: true }); await call('tools.install', { what: 'downloader' }); toast({ title: 'Installing the video downloader', body: 'Videos start by themselves when it is ready.', link: 'activity' });
}
/** Says why no videos are made, with the button that solves it. */
export function VideosWaiting({ n }: { n?: number }) {
  const { data: s } = useQ('settings.get', {}, 'settings'); if (!s || s.downloader || !n) return null;
  return <Note tone="warn" title={n === 1 ? '1 good YouTube video is waiting' : `${n} good YouTube videos are waiting`} action={<Btn small kind="primary" onClick={turnOnDownloader}>Turn on the downloader</Btn>}>Clipflow can't cut clips from them while the video downloader is off, so it only makes text posts from websites.</Note>;
}
