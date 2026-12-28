CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE secrets (id TEXT PRIMARY KEY, blob BLOB NOT NULL, last4 TEXT, updated_at INTEGER NOT NULL);

CREATE TABLE brands (
  id TEXT PRIMARY KEY, name TEXT NOT NULL, handle TEXT, image_path TEXT, color TEXT NOT NULL,
  niche TEXT NOT NULL DEFAULT '', audience TEXT NOT NULL DEFAULT '', personality TEXT NOT NULL DEFAULT '',
  instructions TEXT NOT NULL DEFAULT '',
  mode TEXT NOT NULL DEFAULT 'manual' CHECK (mode IN ('manual','scheduled','automatic')),
  auto_permission INTEGER NOT NULL DEFAULT 0, auto_daily_limit INTEGER NOT NULL DEFAULT 1,
  autopilot INTEGER NOT NULL DEFAULT 1, min_score INTEGER NOT NULL DEFAULT 70, daily_production INTEGER NOT NULL DEFAULT 2,
  timezone TEXT NOT NULL, slots_json TEXT NOT NULL DEFAULT '[]', edit_json TEXT NOT NULL DEFAULT '{}',
  platforms_json TEXT NOT NULL DEFAULT '[]',
  archived INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);

CREATE TABLE accounts (
  id TEXT PRIMARY KEY, brand_id TEXT REFERENCES brands(id) ON DELETE SET NULL,
  platform TEXT NOT NULL, external_id TEXT NOT NULL, name TEXT NOT NULL, handle TEXT, avatar_url TEXT,
  status TEXT NOT NULL DEFAULT 'connected', status_reason TEXT, expires_at INTEGER,
  meta_json TEXT NOT NULL DEFAULT '{}', created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL,
  UNIQUE(platform, external_id));

CREATE TABLE sources (
  id TEXT PRIMARY KEY, brand_id TEXT NOT NULL REFERENCES brands(id) ON DELETE CASCADE,
  kind TEXT NOT NULL, name TEXT NOT NULL, url TEXT NOT NULL, external_id TEXT, folder TEXT NOT NULL DEFAULT '',
  enabled INTEGER NOT NULL DEFAULT 1, rights TEXT NOT NULL DEFAULT 'unknown', rights_note TEXT NOT NULL DEFAULT '',
  interval_min INTEGER NOT NULL DEFAULT 180, last_checked_at INTEGER, next_check_at INTEGER,
  last_status TEXT, last_error TEXT, last_hint TEXT, last_new INTEGER NOT NULL DEFAULT 0,
  etag TEXT, last_modified TEXT, meta_json TEXT NOT NULL DEFAULT '{}', created_at INTEGER NOT NULL,
  UNIQUE(brand_id, url));

CREATE TABLE items (
  id TEXT PRIMARY KEY, brand_id TEXT NOT NULL REFERENCES brands(id) ON DELETE CASCADE,
  source_id TEXT REFERENCES sources(id) ON DELETE SET NULL,
  kind TEXT NOT NULL, title TEXT NOT NULL, url TEXT NOT NULL, dedupe_key TEXT NOT NULL, fingerprint TEXT NOT NULL,
  author TEXT, published_at INTEGER, duration_s REAL, description TEXT NOT NULL DEFAULT '', thumbnail_url TEXT,
  rights TEXT NOT NULL DEFAULT 'unknown', rights_note TEXT NOT NULL DEFAULT '',
  status TEXT NOT NULL DEFAULT 'new', score INTEGER, reason TEXT, angle TEXT, category TEXT,
  meta_json TEXT NOT NULL DEFAULT '{}', discovered_at INTEGER NOT NULL, updated_at INTEGER NOT NULL,
  UNIQUE(brand_id, dedupe_key));
CREATE INDEX items_fp ON items(brand_id, fingerprint);
CREATE INDEX items_status ON items(brand_id, status, discovered_at);

CREATE TABLE projects (
  id TEXT PRIMARY KEY, brand_id TEXT NOT NULL REFERENCES brands(id) ON DELETE CASCADE,
  item_id TEXT REFERENCES items(id) ON DELETE SET NULL,
  title TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'processing',
  rights TEXT NOT NULL DEFAULT 'unknown', rights_note TEXT NOT NULL DEFAULT '', rights_confirmed_at INTEGER,
  flags_json TEXT NOT NULL DEFAULT '[]', source_json TEXT NOT NULL DEFAULT '{}',
  clip_start REAL NOT NULL DEFAULT 0, clip_end REAL NOT NULL DEFAULT 0,
  current_version_id TEXT, media_path TEXT, media_offset REAL NOT NULL DEFAULT 0,
  meta_json TEXT NOT NULL DEFAULT '{}', created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
CREATE INDEX projects_status ON projects(brand_id, status);

CREATE TABLE versions (
  id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  number INTEGER NOT NULL, change TEXT NOT NULL, actor TEXT NOT NULL DEFAULT 'owner',
  plan_json TEXT NOT NULL, captions_json TEXT NOT NULL DEFAULT '[]', copy_json TEXT NOT NULL DEFAULT '{}',
  ai_json TEXT NOT NULL DEFAULT '{}',
  video_path TEXT, thumb_path TEXT, srt_path TEXT, duration_s REAL, width INTEGER, height INTEGER,
  profile TEXT, video_hash TEXT, content_hash TEXT, created_at INTEGER NOT NULL,
  UNIQUE(project_id, number));

CREATE TABLE approvals (
  id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  version_id TEXT, version_number INTEGER, decision TEXT NOT NULL, note TEXT NOT NULL DEFAULT '',
  actor TEXT NOT NULL, content_hash TEXT, created_at INTEGER NOT NULL);

CREATE TABLE posts (
  id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  brand_id TEXT NOT NULL, account_id TEXT REFERENCES accounts(id) ON DELETE SET NULL,
  platform TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'scheduled',
  scheduled_at INTEGER NOT NULL, visibility TEXT NOT NULL DEFAULT 'public',
  remote_id TEXT, remote_url TEXT, session_json TEXT NOT NULL DEFAULT '{}',
  content_hash TEXT, attempts INTEGER NOT NULL DEFAULT 0, last_error TEXT, last_hint TEXT,
  published_at INTEGER, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
CREATE INDEX posts_when ON posts(status, scheduled_at);
CREATE UNIQUE INDEX posts_once ON posts(project_id, account_id) WHERE status <> 'cancelled';

CREATE TABLE jobs (
  id TEXT PRIMARY KEY, kind TEXT NOT NULL, title TEXT NOT NULL, brand_id TEXT, project_id TEXT, item_id TEXT,
  source_id TEXT, post_id TEXT, dedupe TEXT,
  state TEXT NOT NULL DEFAULT 'queued', stage TEXT NOT NULL DEFAULT '', progress REAL, message TEXT,
  priority INTEGER NOT NULL DEFAULT 0, attempts INTEGER NOT NULL DEFAULT 0, max_attempts INTEGER NOT NULL DEFAULT 4,
  run_after INTEGER NOT NULL DEFAULT 0, wait_reason TEXT, payload_json TEXT NOT NULL DEFAULT '{}',
  checkpoint_json TEXT NOT NULL DEFAULT '{}', error TEXT, error_code TEXT, hint TEXT, detail TEXT,
  created_at INTEGER NOT NULL, started_at INTEGER, finished_at INTEGER);
CREATE INDEX jobs_state ON jobs(state, run_after, priority);
CREATE UNIQUE INDEX jobs_dedupe ON jobs(dedupe) WHERE dedupe IS NOT NULL AND state IN ('queued','running','waiting','paused','failed');

CREATE TABLE activity (
  id INTEGER PRIMARY KEY AUTOINCREMENT, ts INTEGER NOT NULL, level TEXT NOT NULL,
  brand_id TEXT, project_id TEXT, job_id TEXT, stage TEXT, message TEXT NOT NULL, detail TEXT);
CREATE INDEX activity_ts ON activity(ts);

CREATE TABLE notifications (
  id INTEGER PRIMARY KEY AUTOINCREMENT, ts INTEGER NOT NULL, level TEXT NOT NULL, title TEXT NOT NULL,
  body TEXT NOT NULL DEFAULT '', link TEXT, read INTEGER NOT NULL DEFAULT 0);

CREATE TABLE providers (
  id TEXT PRIMARY KEY, kind TEXT NOT NULL, name TEXT NOT NULL, base_url TEXT NOT NULL, enabled INTEGER NOT NULL DEFAULT 1,
  models_json TEXT NOT NULL DEFAULT '[]', status TEXT NOT NULL DEFAULT 'untested', last_error TEXT, last_hint TEXT,
  blocked_until INTEGER, last_ok_at INTEGER, created_at INTEGER NOT NULL);
CREATE TABLE routes (task TEXT PRIMARY KEY, chain_json TEXT NOT NULL DEFAULT '[]');
CREATE TABLE prices (model TEXT PRIMARY KEY, input REAL, output REAL, minute REAL);
CREATE TABLE usage (
  id INTEGER PRIMARY KEY AUTOINCREMENT, ts INTEGER NOT NULL, provider_id TEXT, provider_name TEXT, model TEXT NOT NULL, task TEXT NOT NULL,
  brand_id TEXT, project_id TEXT, input_tokens INTEGER NOT NULL DEFAULT 0, output_tokens INTEGER NOT NULL DEFAULT 0,
  audio_s REAL NOT NULL DEFAULT 0, cost REAL, ok INTEGER NOT NULL, error TEXT);
CREATE INDEX usage_ts ON usage(ts);

CREATE TABLE metrics (
  id INTEGER PRIMARY KEY AUTOINCREMENT, ts INTEGER NOT NULL, day TEXT NOT NULL, account_id TEXT NOT NULL, brand_id TEXT, post_id TEXT,
  platform TEXT NOT NULL, views INTEGER, likes INTEGER, comments INTEGER, shares INTEGER, saves INTEGER, reach INTEGER,
  followers INTEGER);
CREATE UNIQUE INDEX metrics_day ON metrics(account_id, ifnull(post_id,''), day);

CREATE TABLE sponsors (
  id TEXT PRIMARY KEY, company TEXT NOT NULL, contact TEXT NOT NULL DEFAULT '', email TEXT NOT NULL DEFAULT '',
  phone TEXT NOT NULL DEFAULT '', website TEXT NOT NULL DEFAULT '', status TEXT NOT NULL DEFAULT 'potential',
  notes TEXT NOT NULL DEFAULT '', created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
CREATE TABLE deals (
  id TEXT PRIMARY KEY, sponsor_id TEXT NOT NULL REFERENCES sponsors(id) ON DELETE CASCADE,
  brand_id TEXT REFERENCES brands(id) ON DELETE SET NULL, title TEXT NOT NULL, stage TEXT NOT NULL DEFAULT 'lead',
  details TEXT NOT NULL DEFAULT '', amount REAL, currency TEXT NOT NULL, payment_status TEXT NOT NULL DEFAULT 'none',
  paid REAL NOT NULL DEFAULT 0, starts_on TEXT, due_on TEXT, project_id TEXT REFERENCES projects(id) ON DELETE SET NULL,
  created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
CREATE TABLE deal_events (
  id INTEGER PRIMARY KEY AUTOINCREMENT, deal_id TEXT NOT NULL REFERENCES deals(id) ON DELETE CASCADE,
  ts INTEGER NOT NULL, message TEXT NOT NULL);
CREATE TABLE ledger (
  id TEXT PRIMARY KEY, brand_id TEXT REFERENCES brands(id) ON DELETE SET NULL, deal_id TEXT REFERENCES deals(id) ON DELETE SET NULL,
  type TEXT NOT NULL CHECK (type IN ('income','expense')), category TEXT NOT NULL, description TEXT NOT NULL DEFAULT '',
  amount REAL NOT NULL CHECK (amount > 0), currency TEXT NOT NULL, date TEXT NOT NULL, created_at INTEGER NOT NULL);
