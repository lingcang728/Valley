// node scripts/quality-eval.mjs [path/to/local-corpus.json]
// Emits aggregate JSON only. Inputs and installed user data never enter the output.
import { spawnSync } from 'node:child_process'
import { resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const args = process.argv.slice(2)
if (args.length > 1 || args[0]?.startsWith('-')) {
  console.error('Usage: node scripts/quality-eval.mjs [local-corpus.json]')
  process.exit(2)
}
const env = { ...process.env }
delete env.VALLEY_QUALITY_FIXTURE
if (args.length) env.VALLEY_QUALITY_FIXTURE = resolve(args[0])
const run = spawnSync('cargo', [
  'test', '--locked', '--release', '--lib', 'quality_eval::synthetic', '--',
  '--exact', '--nocapture', '--test-threads=1',
], {
  cwd: fileURLToPath(new URL('../app/src-tauri/', import.meta.url)),
  env,
  encoding: 'utf8',
  stdio: ['ignore', 'pipe', 'inherit'],
})
if (run.error) throw run.error
const report = run.stdout?.match(/VALLEY_QUALITY (\{[^\n]+\})/)?.[1]
if (report) console.log(JSON.stringify(JSON.parse(report), null, 2))
else console.error('No quality report. Check the corpus and the Rust test output.')
process.exitCode = run.status || (report ? 0 : 1)
