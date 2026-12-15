PRAGMA foreign_keys=ON;
PRAGMA journal_mode=WAL;
PRAGMA secure_delete=ON;
CREATE TABLE IF NOT EXISTS entries(
  id TEXT PRIMARY KEY, source TEXT NOT NULL, kind TEXT NOT NULL,
  started INTEGER NOT NULL, ms INTEGER NOT NULL,
  body TEXT NOT NULL, raw TEXT NOT NULL DEFAULT '', draft TEXT NOT NULL DEFAULT '',
  has_audio INTEGER NOT NULL, approved_id TEXT REFERENCES entries(id) ON DELETE SET NULL,
  meta_json TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS timeline ON entries(started DESC,id DESC);
CREATE INDEX IF NOT EXISTS by_source ON entries(source,started);
CREATE TABLE IF NOT EXISTS omitted(id TEXT PRIMARY KEY);
CREATE TABLE IF NOT EXISTS origin(account TEXT PRIMARY KEY);
-- Both endpoints must have exactly one candidate. Do not guess between adjacent utterances.
-- 两边按键起止差会随时长变大（89 秒的一段实测起点差 2.9 秒），容差 2.5 秒 + 时长的 2%。
-- 改了这个视图就把 history.rs 的 PAIRS_VERSION 加一，旧库才会重建。
CREATE VIEW IF NOT EXISTS pairs AS
SELECT v,t FROM (
  SELECT a.id v,b.id t,count(*) OVER(PARTITION BY a.id) vc,count(*) OVER(PARTITION BY b.id) tc
  FROM entries a JOIN entries b ON b.source='typeless'
    AND abs(b.started-a.started)<=2500+min(a.ms,b.ms)/50
  WHERE a.source='valley' AND b.kind='voice_transcript' AND b.body<>''
    AND a.ms>0 AND b.ms>0 AND abs(a.ms-b.ms)<=min(2300,500+min(a.ms,b.ms)/10)
    AND abs((a.started+a.ms)-(b.started+b.ms))<=2500+min(a.ms,b.ms)/50
) WHERE vc=1 AND tc=1;
