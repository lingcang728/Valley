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
-- 删掉的山谷记录（电脑 valley / 手机 phone）只留编号、删除时间和来源，正文不留。
CREATE TABLE IF NOT EXISTS tombstones(id TEXT PRIMARY KEY, updated INTEGER NOT NULL, owner TEXT NOT NULL, device TEXT NOT NULL);
-- 跨设备云同步待上传队列与状态元信息（tbl: history / word / context / suggestion）。
CREATE TABLE IF NOT EXISTS sync_outbox(
  tbl TEXT NOT NULL,
  id TEXT NOT NULL,
  updated INTEGER NOT NULL,
  PRIMARY KEY (tbl, id)
);
CREATE TABLE IF NOT EXISTS sync_meta(
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
-- 桌面端双录配对视图：仅配对 source='valley'（电脑记录）与 source='typeless'，不混入 source='phone'。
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
