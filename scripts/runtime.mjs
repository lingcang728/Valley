// Run from the source checkout with Node.js 24 on Windows x64.
// Downloads are opt-in. Extract only after verifying the entire archive.
import { createHash } from 'node:crypto'
import { createReadStream, existsSync, mkdirSync, readdirSync, copyFileSync, constants, mkdtempSync, rmSync, renameSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { basename, dirname, join, resolve } from 'node:path'
import { execFileSync } from 'node:child_process'

const asrDir = 'transcribe.cpp/transcribe-native-windows-x86_64-cuda'
const llamaDir = 'llama.cpp/bin'
const llamaRelease = 'https://github.com/ggml-org/llama.cpp/releases/download/b13171/'
const base = [
  {
    url: 'https://github.com/handy-computer/transcribe.cpp/releases/download/v0.6.0/transcribe-native-0.6.0-windows-x86_64-cuda.tar.gz',
    sha: '6478edc9fba3c0be3b7c8b53a657624175b61a10acbc3680ec4507f70f855246',
    dir: asrDir, files: ['transcribe.dll', 'ggml.dll', 'ggml-cuda.dll'],
  },
  {
    url: 'https://files.pythonhosted.org/packages/30/a5/a515b7600ad361ea14bfa13fb4d6687abf500adc270f19e89849c0590492/nvidia_cuda_runtime_cu12-12.8.90-py3-none-win_amd64.whl',
    sha: 'c0c6027f01505bfed6c3b21ec546f69c687689aad5f1a377554bc6ca4aa993a8',
    dir: asrDir, files: ['cudart64_12.dll'],
  },
  {
    url: 'https://files.pythonhosted.org/packages/70/61/7d7b3c70186fb651d0fbd35b01dbfc8e755f69fd58f817f3d0f642df20c3/nvidia_cublas_cu12-12.8.4.1-py3-none-win_amd64.whl',
    sha: '47e9b82132fa8d2b4944e708049229601448aaad7e6f296f630f2d1a32de35af',
    dir: asrDir, files: ['cublas64_12.dll', 'cublasLt64_12.dll'],
  },
  {
    url: 'https://huggingface.co/devopsfortunato/cohere-transcribe-2.0-GGUF/resolve/6116912e38eeb11eca8382fa44f57417b4bddfa2/cohere-transcribe-2.0-Q8_0-FFN-Q4_K.gguf',
    sha: '9b35f7df94743346619d7af2b80ef3475e0b446ba600a197f3c3ec48564a59b3',
    dir: 'transcribe.cpp/models',
  },
]
const polish = [
  {
    url: llamaRelease + 'llama-b13171-bin-win-cuda-12.4-x64.zip',
    sha: 'eeb76673d161f9711eccc069628d922ed2e21447f9204908a8b51c48bf07207b',
    dir: llamaDir, files: ['llama-server.exe', 'llama.dll', 'ggml-cuda.dll'],
  },
  {
    url: llamaRelease + 'cudart-llama-bin-win-cuda-12.4-x64.zip',
    sha: '8c79a9b226de4b3cacfd1f83d24f962d0773be79f1e7b75c6af4ded7e32ae1d6',
    dir: llamaDir, files: ['cudart64_12.dll', 'cublas64_12.dll', 'cublasLt64_12.dll'],
  },
  {
    url: 'https://huggingface.co/unsloth/Qwen3.5-4B-GGUF/resolve/e87f176479d0855a907a41277aca2f8ee7a09523/Qwen3.5-4B-Q4_K_M.gguf',
    sha: '00fe7986ff5f6b463e62455821146049db6f9313603938a70800d1fb69ef11a4',
    dir: 'polish',
  },
]

async function digest(path) {
  const hash = createHash('sha256')
  for await (const chunk of createReadStream(path)) hash.update(chunk)
  return hash.digest('hex')
}

function extract(archive, dest, files, temp) {
  const unpack = join(temp, 'unpacked')
  mkdirSync(unpack)
  execFileSync('tar.exe', ['-xf', archive, '-C', unpack], { stdio: 'inherit' })
  const paths = readdirSync(unpack, { recursive: true, withFileTypes: true })
    .filter(entry => entry.isFile()).map(entry => join(entry.parentPath, entry.name))
  const selected = paths.filter(path => /\.(dll|exe)$/i.test(path))
  for (const name of files) {
    if (!selected.some(path => basename(path) === name)) throw Error('Archive missing ' + name)
  }
  for (const path of paths) {
    const name = basename(path)
    const license = /^(license|copying|notice)/i.test(name)
    if (!license && !selected.includes(path)) continue
    const out = license ? join(dest, 'licenses', basename(archive), name) : join(dest, name)
    mkdirSync(dirname(out), { recursive: true })
    if (!existsSync(out)) copyFileSync(path, out, constants.COPYFILE_EXCL)
  }
}

async function prepare(item, root, download) {
  const name = basename(item.url)
  const dir = join(root, item.dir)
  const target = join(dir, name)
  const required = item.files ?? [name]
  const missing = required.filter(file => !existsSync(join(dir, file)))
  if (!missing.length) {
    if (!item.files && await digest(target) !== item.sha) throw Error('Unexpected model hash: ' + target)
    console.log('Present', name)
    return
  }
  if (!download) throw Error('Missing ' + join(dir, missing[0]))
  mkdirSync(dir, { recursive: true })
  const temp = mkdtempSync(join(root, '.setup-'))
  try {
    const archive = join(temp, name)
    console.log('Downloading', name)
    execFileSync('curl.exe', ['--fail', '--location', '--proto', '=https', '--retry', '3',
      '--output', archive, item.url], { stdio: 'inherit' })
    if (await digest(archive) !== item.sha) throw Error('SHA-256 mismatch: ' + name)
    if (item.files) extract(archive, dir, required, temp)
    else if (!existsSync(target)) renameSync(archive, target)
    console.log('Installed', name)
  } finally {
    rmSync(temp, { recursive: true, force: true })
  }
}

const args = process.argv.slice(2)
const options = ['--list', '--check', '--download']
if (args.some(arg => !options.includes(arg) && arg !== '--polish') ||
    args.filter(arg => options.includes(arg)).length !== 1) {
  console.error('Usage: node scripts/runtime.mjs (--list | --check | --download) [--polish]')
  process.exitCode = 2
} else {
  const root = resolve(fileURLToPath(new URL('../runtime/', import.meta.url)))
  for (const item of args.includes('--polish') ? [...base, ...polish] : base) {
    if (args.includes('--list')) console.log(item.sha, item.url)
    else {
      try { await prepare(item, root, args.includes('--download')) }
      catch (error) { console.error(error.message); process.exitCode = 1; break }
    }
  }
}
