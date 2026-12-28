import { Component, lazy, Suspense, useEffect, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { Activity as Pulse, BarChart3, Bell, Boxes, CalendarDays, CheckCheck, ChevronsUpDown, Clapperboard, Compass, Handshake, LayoutDashboard, Library as Lib, Plug, Radar, Send, Settings as Gear, Sparkles, Check } from 'lucide-react';
import { Any, ago, call, go, setBrand, startEvents, useBrand, useBrands, useProgress, useQ, useRoute, cx } from './lib';
import { Bar, Btn, Dialogs, Dot, Empty, Problem, Skel, Toasts } from './kit';
import './style.css'; import './screens.css';
import Overview from './screens/Overview'; import Brands from './screens/Brands'; import Sources from './screens/Sources'; import Discovery from './screens/Discovery'; import Studio from './screens/Studio'; import Approval from './screens/Approval'; import Library from './screens/Library'; import Published from './screens/Published'; import Activity from './screens/Activity'; import Settings from './screens/Settings'; import Integrations from './screens/Integrations'; import Providers from './screens/Providers';
const Calendar = lazy(() => import('./screens/Calendar')), Analytics = lazy(() => import('./screens/Analytics')), Business = lazy(() => import('./screens/Business')), Setup = lazy(() => import('./screens/Setup'));
const NAV: [string, [string, string, Any, Any][]][] = [
  ['', [['overview', 'Overview', LayoutDashboard, Overview], ['brands', 'Brands', Boxes, Brands]]],
  ['Find', [['sources', 'Source Monitor', Radar, Sources], ['discovery', 'Content Discovery', Compass, Discovery]]],
  ['Make', [['studio', 'AI Studio', Clapperboard, Studio], ['approval', 'Approval Centre', CheckCheck, Approval], ['library', 'Content Library', Lib, Library]]],
  ['Publish', [['calendar', 'Publishing Calendar', CalendarDays, Calendar], ['published', 'Published Content', Send, Published], ['analytics', 'Analytics', BarChart3, Analytics], ['sponsorships', 'Sponsorships', Handshake, Business]]],
  ['System', [['activity', 'Activity Centre', Pulse, Activity], ['providers', 'AI Providers', Sparkles, Providers], ['integrations', 'Integrations', Plug, Integrations], ['settings', 'Settings', Gear, Settings]]],
];
class Guard extends Component<Any, Any> { state = { e: null as Any }; static getDerivedStateFromError(e: Any) { return { e }; } render() { return this.state.e ? <div className="page"><Empty title="This page ran into a problem" action={<Btn onClick={() => this.setState({ e: null })}>Try again</Btn>}>Your data is safe. {String(this.state.e?.message || '')}</Empty></div> : (this as Any).props.children; } }
function Switcher() {
  const brands = useBrands() || [], id = useBrand(), cur = brands.find((b) => b.id === id); const [open, set] = useState(false);
  useEffect(() => { if (!open) return; const f = (e: Any) => { if (e.type === 'keydown' ? e.key === 'Escape' : !e.target.closest('.switch')) set(false); }; addEventListener('pointerdown', f); addEventListener('keydown', f); return () => { removeEventListener('pointerdown', f); removeEventListener('keydown', f); }; }, [open]);
  useEffect(() => { if (id && brands.length && !cur) setBrand(''); }, [brands.length, id]);
  const choose = (x: string) => { setBrand(x); set(false); };
  return <div className="switch"><button aria-haspopup="true" aria-expanded={open} onClick={() => set(!open)}>{cur ? <Dot c={cur.color} /> : <Boxes />}<span className="cut-t">{cur?.name || 'All brands'}</span><ChevronsUpDown /></button>{open && <div className="menu"><button aria-current={!id} onClick={() => choose('')}><Boxes />All brands{!id && <Check style={{ marginLeft: 'auto' }} />}</button>{brands.map((b) => <button key={b.id} aria-current={b.id === id} onClick={() => choose(b.id)}><Dot c={b.color} /><span className="cut-t">{b.name}</span>{b.id === id && <Check style={{ marginLeft: 'auto' }} />}</button>)}</div>}</div>;
}
function Live({ jobs }: Any) { const j = jobs?.running[0]; const p = useProgress(j); const n = jobs?.queue.length || 0; if (!jobs) return null; return <button className="live" onClick={() => go('activity')}><span className="row">{jobs.paused ? 'Paused' : j ? j.brand_name || 'Working' : n ? 'Waiting' : 'Nothing to do'}{n > 0 && <span className="num">{n} next</span>}</span><b>{j ? j.message || j.title : jobs.paused ? 'Click to resume' : n ? jobs.queue[0].wait_reason || jobs.queue[0].title : 'Watching your sources'}</b>{j && <Bar v={p} />}</button>; }
function Notes() {
  const { data } = useQ('notifications.list', {}, 'notifications'); const [open, set] = useState(false);
  useEffect(() => { if (!open) return; const f = (e: Any) => { if (e.type === 'keydown' ? e.key === 'Escape' : !e.target.closest('.notes,.bell')) set(false); }; addEventListener('pointerdown', f); addEventListener('keydown', f); return () => { removeEventListener('pointerdown', f); removeEventListener('keydown', f); }; }, [open]);
  return <><button className="bell" aria-label={`Notifications${data?.unread ? `, ${data.unread} new` : ''}`} aria-expanded={open} onClick={() => { set(!open); if (!open && data?.unread) call('notifications.read'); }}><Bell />{data?.unread > 0 && <b>{Math.min(99, data.unread)}</b>}</button>{open && <div className="notes panel flush"><div className="panel-h"><h2>Notifications</h2></div><div className="list first">{data?.rows.map((n: Any) => <button key={n.id} onClick={() => { set(false); if (n.link) go(n.link); }}><i className={`lv ${n.level}`} /><span className="grow"><b>{n.title}</b><span className="muted smallt two">{n.body}</span></span><span className="dim smallt">{ago(n.ts)}</span></button>)}{!data?.rows.length && <Empty small title="No notifications yet" />}</div></div>}</>;
}
function App() {
  const r = useRoute(), brand = useBrand(); const { data: st, error, reload } = useQ('settings.get', {}, 'settings'), { data: jobs } = useQ('jobs.get', {}, 'jobs'), { data: o } = useQ('overview.get', { brand }, 'projects posts jobs items');
  useEffect(() => { if (st?.theme) { document.documentElement.dataset.theme = st.theme; try { localStorage.theme = st.theme; } catch {} } }, [st?.theme]);
  useEffect(() => { document.querySelector('main')?.scrollTo(0, 0); }, [r.page, r.page === 'approval' ? '' : r.id]);
  if (error && !st) return <main><Problem e={error} retry={reload} /></main>; if (!st) return null;
  if (!st.onboarding?.done) return <><Suspense fallback={null}><Setup st={st} /></Suspense><Dialogs /><Toasts /></>;
  const badge: Any = { approval: [o?.review], activity: [o?.failed, 1], published: [o?.check, 1] }; const page = NAV.flatMap((g) => g[1]).find((n) => n[0] === r.page); const P = page?.[3] || Overview;
  return <div className="app"><div className="side"><div className="logo"><img src="./mark.svg" alt="" />Clipflow<Notes /></div><Switcher /><nav aria-label="Main">{NAV.map(([h, items]) => <div key={h}>{h && <h4>{h}</h4>}{items.map(([k, n, I]) => <a key={k} href={`#/${k}`} aria-current={(page?.[0] || 'overview') === k ? 'page' : undefined}><I />{n}{badge[k]?.[0] > 0 && <em className={cx(badge[k][1] && 'hot')}>{badge[k][0]}</em>}</a>)}</div>)}</nav><Live jobs={jobs} /></div>
    <main><Guard key={r.page + r.id}><Suspense fallback={<div className="page"><Skel /></div>}><P id={r.id} /></Suspense></Guard></main><Dialogs /><Toasts /></div>;
}
startEvents();
createRoot(document.getElementById('root')!).render(<App />);
