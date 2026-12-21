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
-- 删掉的山谷记录只留编号、删除时间和来源（同步时告诉另一台设备），正文不留。
CREATE TABLE IF NOT EXISTS tombstones(id TEXT PRIMARY KEY, updated INTEGER NOT NULL, owner TEXT NOT NULL, device TEXT NOT NULL);
-- Both endpoints must have exactly one candidate. Do not guess between adjacent utterances.
-- 两边按键起止差会随时长变大（89 秒的一段实测起点差 2.9 秒）；2026-12-15 起 Typeless 记的时间整体晚 1.0～3.4 秒，
-- 容差放到 5 秒 + 时长的 2%，时长差 min(3.5 秒, 1 秒 + 20%)。容差宽了相邻两段会同时落进来，所以两边都取起点最近的，
-- 且最近的要比第二近的至少近 1.5 秒才配（MARGIN），不在相邻两段之间猜。
-- 改了这个视图就把 history.rs 的 PAIRS_VERSION 加一，旧库才会重建。
CREATE VIEW IF NOT EXISTS pairs AS
SELECT v,t FROM (
  SELECT v,t,gap,
    row_number() OVER(PARTITION BY v ORDER BY gap,t) rv, lead(gap) OVER(PARTITION BY v ORDER BY gap,t) nv,
    row_number() OVER(PARTITION BY t ORDER BY gap,v) rt, lead(gap) OVER(PARTITION BY t ORDER BY gap,v) nt
  FROM (
    SELECT a.id v,b.id t,abs(b.started-a.started) gap
    FROM entries a JOIN entries b ON b.source='typeless'
      AND b.started>=a.started-(5000+a.ms/50)
      AND b.started<=a.started+(5000+a.ms/50)
      AND abs(b.started-a.started)<=5000+min(a.ms,b.ms)/50
    WHERE a.source='valley' AND b.kind='voice_transcript' AND b.body<>''
      AND a.ms>0 AND b.ms>0 AND abs(a.ms-b.ms)<=min(3500,1000+min(a.ms,b.ms)/5)
      AND abs((a.started+a.ms)-(b.started+b.ms))<=5000+min(a.ms,b.ms)/50
  )
) WHERE rv=1 AND rt=1 AND coalesce(nv,gap+1500)>=gap+1500 AND coalesce(nt,gap+1500)>=gap+1500;
