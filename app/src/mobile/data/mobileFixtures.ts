import starterDict from '../../data/starter-dictionary.json'
import seedAliases from '../../data/seed-aliases.json'
import type { AliasEntry } from '../../lib/alias'
import { triage } from '../../lib/triage'
import type { EffectiveDictionarySnapshot } from '../engine/textPipeline'

export interface MobileHistoryEntry {
  id: string
  text: string
  rawText?: string
  timeLabel: string
  mode: 'faithful' | 'deep'
  source: 'local' | 'desktop_sync'
  targetApp?: string
  delivery: 'committed_once' | 'manual_copy_fallback' | 'synced_readonly'
  guardNote?: string
}

export interface FakeTextSample {
  id: string
  label: string
  chunks: Array<{ raw: string; overlapped: boolean }>
  focus: string
}

export const PHASE1_FAKE_SAMPLES: FakeTextSample[] = [
  {
    id: 'sample-github',
    label: '改口与专名 + 否定',
    focus: '保留 GitHub、plan.md、周五、先别合并',
    chunks: [
      { raw: '嗯，帮我把 git hub 上的 plan点md 改一下', overlapped: false },
      { raw: 'plan点md 改一下，周四发，哦不，周五发，先别合并。', overlapped: true },
    ],
  },
  {
    id: 'sample-overlap',
    label: '1.2s 重叠切段 + 数字',
    focus: '测试 1.2s 重叠去重、TypeScript/Markdown 别名与数字保留',
    chunks: [
      { raw: '打开 type script 和 mark down 对照一下，一共三点五秒', overlapped: false },
      { raw: '一共三点五秒，在在在修改的时候不需要重跑，保留 2026 年基线。', overlapped: true },
    ],
  },
  {
    id: 'sample-notes',
    label: '轻声口吃与短句',
    focus: '去口头语「嗯/呃」、保留正常叠词「研究研究」',
    chunks: [
      { raw: '呃，我们研究研究再说，测试一下只上屏一次，不改剪贴板。', overlapped: false },
    ],
  },
]

export function buildInitialEffectiveDictionary(): EffectiveDictionarySnapshot {
  const triaged = triage(starterDict.entries.map((e) => e.term))
  const byKey = new Map<string, AliasEntry>()
  for (const item of triaged.items) {
    if (item.pile === 'review') continue
    byKey.set(item.id, { canonical: item.canonical, aliases: [...item.aliases] })
  }
  for (const s of seedAliases.entries) {
    const key = s.canonical.toLowerCase().replace(/[\s\-_]+/g, '')
    const existing = byKey.get(key)
    if (!existing) {
      byKey.set(key, { canonical: s.canonical, aliases: [...s.aliases] })
    } else {
      for (const a of s.aliases) {
        if (!existing.aliases.includes(a)) existing.aliases.push(a)
      }
    }
  }
  // 补充一条合成演示词条，便于「试一句」立即可见命中
  byKey.set('zeppbridge', { canonical: 'ZeppBridge', aliases: ['zap bridge', 'zepp bridge'] })
  byKey.set('valley', { canonical: 'Valley', aliases: ['山谷语音'] })

  return {
    version: 3,
    updatedAt: '今天 14:05',
    sourceLabel: '桌面端签名下发（手机只读消费）',
    entries: Array.from(byKey.values()),
  }
}

export const INITIAL_MOBILE_HISTORY: MobileHistoryEntry[] = [
  {
    id: 'hist-local-1',
    text: '帮我把 GitHub 上的 plan.md 改一下，周五发，先别合并。',
    timeLabel: '今天 14:28',
    mode: 'deep',
    source: 'local',
    targetApp: '微信聊天',
    delivery: 'committed_once',
  },
  {
    id: 'hist-local-2',
    text: '打开 TypeScript 和 Markdown 对照一下，不需要重跑。',
    timeLabel: '今天 13:52',
    mode: 'faithful',
    source: 'local',
    targetApp: '备忘录',
    delivery: 'manual_copy_fallback',
    guardNote: '小布输入法存在候选词，已改为手动复制',
  },
  {
    id: 'hist-sync-1',
    text: '阶段 5 先在正式版快捷方式验完焦点复核，再在 Find X9 上跑离线闭环。',
    timeLabel: '昨天 21:14',
    mode: 'faithful',
    source: 'desktop_sync',
    delivery: 'synced_readonly',
  },
]

export interface ChecklistItem {
  id: string
  group: 'safe-commit' | 'coloros-matrix' | 'nano-arm64' | 'sync-privacy'
  title: string
  detail: string
  defaultDone?: boolean
}

export const CHECKLIST_GROUPS: Record<ChecklistItem['group'], string> = {
  'safe-commit': '一、假文本安全上屏与启麦',
  'coloros-matrix': '二、ColorOS 与四大应用边界矩阵',
  'nano-arm64': '三、Cohere Nano ARM64 基线（天玑 9500）',
  'sync-privacy': '四、端到端加密同步与隐私边界',
}

export const FIND_X9_CHECKLIST: ChecklistItem[] = [
  {
    id: 'chk-overlay',
    group: 'safe-commit',
    title: '无障碍悬浮层不抢焦点、保留小布键盘',
    detail: 'TYPE_ACCESSIBILITY_OVERLAY + FLAG_NOT_FOCUSABLE 贴边避让小布键盘，不另做山谷键盘。',
  },
  {
    id: 'chk-commit-once',
    group: 'safe-commit',
    title: 'API 33+ FLAG_INPUT_METHOD_EDITOR 单次 commitText',
    detail: '仅在开始/停录/交付前三阶段锚点一致时调用一次 commitText(text, 1, null)，不把 void 当回执。',
  },
  {
    id: 'chk-no-legacy-fallback',
    group: 'safe-commit',
    title: '彻底移除 ACTION_PASTE → ACTION_SET_TEXT 回退',
    detail: '有小布候选、切聊天、失焦、选区改变或不可写时，只出手动复制卡，不触碰剪贴板、不重试、不点发送。',
  },
  {
    id: 'chk-pcm-health',
    group: 'safe-commit',
    title: 'Android 14/15 麦克风前台服务与有效非静音 PCM 核验',
    detail: '不只看服务启动，须在 ColorOS 下验证实采到非静音波形，且无声/被静音时安全中止。',
  },
  {
    id: 'chk-apps',
    group: 'coloros-matrix',
    title: '微信 / QQ / 浏览器 / 备忘录实机逐项回归',
    detail: '覆盖锁屏、撤权、切应用/聊天、改选区、小布候选、取消、回后台、无网与后台保活。',
  },
  {
    id: 'chk-sensitive',
    group: 'coloros-matrix',
    title: '密码、验证码、支付框直接禁用自动上屏',
    detail: '敏感输入框不得自动写入，也不得触发读屏或上传任何上下文。',
  },
  {
    id: 'chk-nano-hash',
    group: 'nano-arm64',
    title: '锁定 Cohere Nano Q8_0 哈希、tokenizer 与 ARM64 运行时',
    detail: '以天玑 9500 ARM64 CPU 建基线，核验 CrispASR / GGUF / ONNX 许可与离线可用性，不套骁龙结论。',
  },
  {
    id: 'chk-perf-report',
    group: 'nano-arm64',
    title: '记录松手到可用 P50/P95、冷启动、峰值内存与持续发热降速',
    detail: '使用非敏感实录或合规公开音频，bench_ls200 个人 OGG 留在电脑。',
  },
  {
    id: 'chk-e2ee-cursor',
    group: 'sync-privacy',
    title: '独立 pull_cursor、幂等 op_id、墓碑不复活双端合成数据验证',
    detail: '验证 PC=40 / 手机写41 / PC推42 后 PC 仍拉 41；D1、网络、日志与备份均无明文。',
  },
  {
    id: 'chk-keystore-dict',
    group: 'sync-privacy',
    title: 'Android Keystore 凭据隔离 + 版本化有效词表只读消费',
    detail: '排除设备备份；电脑接受/忽略/移除词条后，手机重启前后下一次忠实听写按预期生效。',
  },
]

export const ANDROID_PROJECT_FILES = [
  { path: 'android/app/build.gradle.kts', role: 'Gradle KTS (minSdk 33 / targetSdk 35 / arm64-v8a)' },
  { path: 'android/app/src/main/AndroidManifest.xml', role: '无障碍 IME、麦克风前台服务、排除系统备份' },
  { path: 'android/app/src/main/java/local/valley/voice/safety/CommitGuard.kt', role: '三阶段焦点锚点与敏感框/小布候选拦截' },
  { path: 'android/app/src/main/java/local/valley/voice/service/FloatingCapsuleOverlay.kt', role: '独立 × 取消 + ✓ 完成无障碍悬浮层与手动复制卡' },
  { path: 'android/app/src/main/java/local/valley/voice/service/ValleyAccessibilityService.kt', role: 'FLAG_INPUT_METHOD_EDITOR 单次 commitText 与全会话调度' },
  { path: 'android/app/src/main/java/local/valley/voice/service/ValleyMicForegroundService.kt', role: 'Android 14/15 麦克风前台服务与 PCM 采样总线' },
  { path: 'android/app/src/main/java/local/valley/voice/audio/AudioChunkPipeline.kt', role: '1.2s 重叠分段、失败不推进游标与静音检测' },
  { path: 'android/app/src/main/cpp/CMakeLists.txt', role: 'ARM64 NDK CMake 构建脚本 (-O3 arm64-v8a)' },
  { path: 'android/app/src/main/cpp/valley_nano_jni.cpp', role: 'Cohere Nano ARM64 C++ JNI 桥接与 VmHWM 内存采集' },
  { path: 'android/app/src/main/java/local/valley/voice/asr/AsrEngine.kt', role: '阶段 1 固定假文本桩与手动切换模式契约' },
  { path: 'android/app/src/main/java/local/valley/voice/asr/NativeNanoAsrEngine.kt', role: 'SHA-256 校验门控的 ARM64 JNI 离线识别引擎' },
  { path: 'android/app/src/main/java/local/valley/voice/asr/DimensityBenchmarkRunner.kt', role: '天玑 9500 连续 10 次冷启动/P50/P95/内存/发热降速压测器' },
  { path: 'android/app/src/main/java/local/valley/voice/asr/ModelArtifactDownloader.kt', role: 'Cohere Nano 模型原子下载与 SHA-256 校验器' },
  { path: 'android/app/src/main/java/local/valley/voice/polish/DeepSeekPolishClient.kt', role: '直连 deepseek-flash 与离线/无 Key 静默回退忠实稿' },
  { path: 'android/app/src/main/java/local/valley/voice/text/ValleyTextBridge.kt', role: '规范化、重叠去重与版本化有效词表匹配' },
  { path: 'android/app/src/main/java/local/valley/voice/sync/SyncContract.kt', role: '端到端加密载荷、独立 pullCursor 与墓碑契约' },
  { path: 'android/app/src/main/java/local/valley/voice/sync/AndroidKeystoreVault.kt', role: 'Android Keystore 硬件密钥库与 AES-256-GCM 加解密' },
  { path: 'android/app/src/main/java/local/valley/voice/sync/PairingCrypto.kt', role: '原生 P-256 ECDH + HKDF-SHA256 + AES-256-GCM 配对密钥封装' },
  { path: 'android/app/src/main/java/local/valley/voice/sync/ValleySyncDatabase.kt', role: '本地 SQLite 持久化（历史、墓碑、词表、Outbox，排除备份）' },
  { path: 'android/app/src/main/java/local/valley/voice/sync/SyncWorkerClient.kt', role: '扫码/手动配对码认领与 E2EE 密文推拉客户端' },
  { path: 'android/app/src/main/java/local/valley/voice/sync/SyncCoordinator.kt', role: '听写完成、删记录墓碑与回前台单飞自动推拉协调器' },
  { path: 'android/app/src/main/java/local/valley/voice/sync/ValleyMobileRepository.kt', role: 'SQLite 驱动的历史记录、墓碑与有效词表同步仓库' },
  { path: 'android/app/src/main/java/local/valley/voice/ui/ValleyMobileApp.kt', role: 'Compose 底栏、Keystore 掩码输入与扫码/配对码弹窗' },
  { path: 'android/app/src/test/java/local/valley/voice/CommitGuardAndSyncTest.kt', role: 'JUnit 安全交付、SHA-256 校验、静默回退与密文单测' },
  { path: 'sync-worker/migrations/0001_init.sql', role: 'Cloudflare D1 零明文表结构（设备、配对、密文信封）' },
  { path: 'sync-worker/src/syncCore.ts', role: 'Cloudflare Worker 路由（双通道配对、幂等推、独立游标拉）' },
  { path: 'sync-worker/src/d1Storage.ts', role: 'Cloudflare D1 生产存储适配器' },
  { path: 'sync-worker/src/syncCore.test.ts', role: 'Worker 全流程集成测试（明文拒收、游标不漏、吊销）' },
]
