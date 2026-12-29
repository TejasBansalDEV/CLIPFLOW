import { ArrowRight, CalendarDays, CheckCheck, Circle, CheckCircle2, X } from 'lucide-react';
import { Any, call, go, useBrand, useBrands, useQ, when, plural } from '../lib';
import { BrandTag, Btn, Empty, Head, Panel, PIcon, Note, Skel, Status, Thumb, VideosWaiting } from '../kit';

export default function Overview() {
  const brand = useBrand(), brands = useBrands();
  const { data: o } = useQ('overview.get', { brand }, 'projects posts jobs items');
  const { data: ai } = useQ('ai.get', {}, 'providers'), { data: ac } = useQ('accounts.get', {}, 'accounts'), { data: st } = useQ('settings.get', {}, 'settings'), { data: src } = useQ<Any[]>('sources.list', {}, 'sources');
  const { data: n } = useQ('items.counts', { brand }, 'items brands');
  if (!o || !brands || !ai || !ac || !src) return <div className="page"><Head title="Overview" /><Skel n={4} h={96} /></div>;
  const sel = brands.find((b) => b.id === brand);
  const steps = [
    [brands.length > 0, 'Create your first brand', 'brands/new'], [ai.providers.length > 0, 'Connect an AI provider', 'providers'],
    [ai.tasks.find((t: Any) => t.task === 'transcription')?.chain.length > 0 || st?.transcription === 'local', 'Set up speech to text', 'providers'],
    [src.length > 0, 'Add a source', 'sources'], [ac.accounts.some((a: Any) => a.brand_id), 'Connect a social account', 'integrations'],
  ] as [boolean, string, string][];
  const left = steps.filter((s) => !s[0]).length;
  const attention = o.failed + o.check;
  const own = src.filter((s) => s.enabled && (!brand || s.brand_id === brand)); const sites = own.length > 0 && own.every((s) => ['rss', 'website'].includes(s.kind));
  return <div className="page">
    <Head title={sel ? sel.name : 'Overview'} sub={o.review ? `${plural(o.review, 'video')} ${o.review === 1 ? 'is' : 'are'} waiting for your decision.` : 'Nothing is waiting for you right now.'}>
      <Btn kind="primary" icon={CheckCheck} onClick={() => go('approval')}>Review videos</Btn></Head>
    {left > 0 && !st?.onboarding?.hide_list && <Panel title="Finish setting up" right={<Btn kind="ghost" small icon={X} title="Hide this list" onClick={() => call('settings.set', { onboarding: { ...st.onboarding, hide_list: true } })} />}>
      <div className="setup">{steps.map(([ok, t, to]) => <button key={t} disabled={ok} onClick={() => go(to)}>{ok ? <CheckCircle2 color="var(--good)" /> : <Circle />}<span>{t}</span>{!ok && <ArrowRight />}</button>)}</div></Panel>}
    <VideosWaiting n={n?.youtube} />{sites && <Note title="You only watch websites" action={<Btn small onClick={() => go('sources')}>Add a channel</Btn>}>Websites give text posts. Add YouTube channels, Instagram profiles or a folder with videos to get clips.</Note>}
    <div className="tiles">
      <button className={`tile ${o.review ? 'hot' : ''}`} onClick={() => go('approval')}><span>Needs review</span><strong>{o.review}</strong><small>{o.making ? `${o.making} more in production` : 'None in production'}</small></button>
      <button className="tile" onClick={() => go('calendar')}><span>Scheduled</span><strong>{o.upcoming_total}</strong><small>{o.today ? `${o.today} due today` : 'None due today'}</small></button>
      <button className="tile" onClick={() => go('published')}><span>Published in 30 days</span><strong>{o.published_30}</strong><small>Confirmed by the platforms</small></button>
      <button className="tile" onClick={() => go('discovery')}><span>New finds this week</span><strong>{o.finds_week}</strong><small>From {plural(src.filter((s) => s.enabled && (!brand || s.brand_id === brand)).length, 'active source')}</small></button>
      <button className="tile" onClick={() => go(o.failed ? 'activity' : 'published')}><span>Needs attention</span><strong style={{ color: attention ? 'var(--bad)' : undefined }}>{attention}</strong><small>{attention ? 'See what went wrong' : 'Everything is running well'}</small></button>
    </div>
    <div className="split">
      <Panel title="Ready for review" right={o.review > 0 && <Btn small onClick={() => go('approval')}>See all</Btn>}>
        {o.ready.length ? <div className="readyrow">{o.ready.map((p: Any) => <button key={p.id} className="vcard" onClick={() => go(`approval/${p.id}`)}><Thumb id={p.version_id} dur={p.duration_s} /><b className="two">{p.title}</b><BrandTag name={p.brand_name} color={p.brand_color} /></button>)}</div>
          : <Empty small title="No videos to review">Clipflow lets you know as soon as the next one is ready.</Empty>}</Panel>
      <Panel flush title="Next posts" right={<Btn small icon={CalendarDays} onClick={() => go('calendar')}>Calendar</Btn>}>
        {o.upcoming.length ? <div className="list first">{o.upcoming.map((q: Any) => <button key={q.id} onClick={() => go(`library/${q.project_id}`)}><Thumb id={q.version_id} className="s" /><span className="grow"><b className="cut-t" style={{ display: 'block' }}>{q.title}</b><span className="muted smallt">{when(q.scheduled_at)}</span></span><PIcon p={q.platform} />{q.project_status === 'review' ? <Status s="review" /> : null}</button>)}</div>
          : <Empty small title="Nothing scheduled" action={o.approved_unscheduled > 0 && <Btn small onClick={() => go('calendar')}>Schedule {plural(o.approved_unscheduled, 'approved video')}</Btn>}>Approved videos appear here with their posting time.</Empty>}</Panel>
    </div>
    {!sel && brands.length > 1 && <Panel flush title="Your brands"><div className="tablewrap"><table><thead><tr><th>Brand</th><th className="num">Needs review</th><th className="num">Scheduled</th><th className="num">Published</th><th>Next post</th></tr></thead><tbody>{brands.map((b) => <tr key={b.id} onClick={() => go(`brands/${b.id}`)} style={{ cursor: 'pointer' }}><td><BrandTag name={b.name} color={b.color} /></td><td className="num">{b.waiting}</td><td className="num">{b.upcoming}</td><td className="num">{b.published}</td><td className="muted">{b.next_post_at ? when(b.next_post_at) : 'Nothing scheduled'}</td></tr>)}</tbody></table></div></Panel>}
  </div>;
}
