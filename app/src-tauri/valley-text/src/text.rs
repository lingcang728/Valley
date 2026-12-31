//! 本地规则规范化：确定性的改写，不靠模型。
//! 顺序：口头语 → 口吃式重复（含跨逗号重起句）→ 口述的文件名 → 中文旁边的半角标点。

use std::sync::OnceLock;

use regex::Regex;

fn re(cell: &'static OnceLock<Regex>, pat: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pat).expect("text regex"))
}

/// 清理明确无信息量的口语垫词（如句首「嗯，…」「呃，…」、句末「，嗯。」、句中卡壳「嗯/呃」），
/// 同时保护孤立应答（「嗯？」「嗯。」）和实义/引用语境（「一个嗯字」「嗯了一声」「“嗯”」「打呃」「呃逆」）。
pub(crate) fn drop_fillers(s: &str) -> String {
    static LEAD: OnceLock<Regex> = OnceLock::new();
    static TRAIL: OnceLock<Regex> = OnceLock::new();
    static DANGLE: OnceLock<Regex> = OnceLock::new();
    static HEAD: OnceLock<Regex> = OnceLock::new();
    // 1. 句首/分句开头带分隔符的独立语气垫词：「嗯，还有一些」「好的，呃，我们开始」
    let t = re(&LEAD, r"(^|[，。！？、；：,.!?;:\s])[嗯呃唔]+[，、,\s]+").replace_all(s, "$1");
    // 2. 句尾逗号后的独立语气垫词：「好的，嗯。」→「好的。」
    let t = re(&TRAIL, r"[，、,\s]+[嗯呃唔]+([。！？.!?]|$)").replace_all(&t, "$1");
    // 3. 句中卡壳「呃/嗯」（Cohere 常把句中停顿转成无逗号的「都是嗯浅色的」「所以嗯可能」）：
    //    跳过实义或引用语境（「一个嗯字」「嗯了一声」「说嗯」「“嗯”」「打呃」「呃逆」）。
    let chars: Vec<char> = t.chars().collect();
    let mut cleaned = String::with_capacity(t.len());
    for (idx, &ch) in chars.iter().enumerate() {
        let prev = idx.checked_sub(1).and_then(|j| chars.get(j).copied());
        let next = chars.get(idx + 1).copied();
        if ch == '呃' && prev != Some('打') && next != Some('逆') {
            continue;
        }
        if ch == '嗯' {
            let keep_en = prev.is_some_and(|p| matches!(p, '「' | '“' | '"' | '\'' | '说' | '回' | '个' | '一'))
                || next.is_some_and(|n| matches!(n, '字' | '声' | '了' | '着' | '」' | '”' | '"' | '\''));
            if !keep_en {
                continue;
            }
        }
        cleaned.push(ch);
    }
    let t = re(&DANGLE, r"[，、,]+([。！？.!?])").replace_all(&cleaned, "$1");
    let t = re(&HEAD, r"^[，、,。\s]+").replace(&t, "");
    // 若清理后不剩任何有效字/字母数字（例如「嗯？」「嗯。」），原样保留。
    if !t.chars().any(|c| c.is_alphanumeric()) {
        s.to_string()
    } else {
        t.into_owned()
    }
}

fn is_han(c: char) -> bool {
    matches!(c as u32, 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF)
}

/// 两个字的重复只在这些字打头时才算口吃（「我很我很」「就是就是」「这个这个」）；
/// 「研究研究」「讨论讨论」「谢谢谢谢」这类正常叠用不动。
const STUTTER_HEAD: &str = "我你他她它这那就是在要很也都还把给跟和对";
/// 单字连说（「在在在」「我我」）只收这些虚字，「哈哈」「看看」「谢谢」不动。
const STUTTER_ONE: &str = "我你他她它在这那就把给跟";

/// 口吃式的重复：
/// - 紧挨着说了两遍的 2..=8 字中文只留一遍，以「一」打头的除外（「一个一个」「一步一步」）；
/// - 隔着一个逗号/顿号/空格紧挨着说了两遍的 3..=8 字重起句（如「我希望你能，我希望你能」）也收成一遍。
fn drop_stutter(s: &str) -> String {
    let c: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    'outer: while i < c.len() {
        // 1. 紧挨着重复（2..=8 字）
        for len in (2..=8).rev() {
            if i + 2 * len > c.len() {
                continue;
            }
            let (a, b) = (&c[i..i + len], &c[i + len..i + 2 * len]);
            if a != b || !a.iter().all(|&ch| is_han(ch)) || a[0] == '一' {
                continue;
            }
            if len == 2 && (!STUTTER_HEAD.contains(a[0]) || a == ['是', '是']) {
                continue;
            }
            i += len;
            continue 'outer;
        }
        // 2. 隔一个逗号/顿号/空格的 3..=8 字重起句重复
        for len in (3..=8).rev() {
            if i + 2 * len + 1 > c.len() {
                continue;
            }
            let sep = c[i + len];
            if !matches!(sep, '，' | ',' | '、' | ' ') {
                continue;
            }
            let (a, b) = (&c[i..i + len], &c[i + len + 1..i + 2 * len + 1]);
            if a != b || !a.iter().all(|&ch| is_han(ch)) || a[0] == '一' {
                continue;
            }
            i += len + 1;
            continue 'outer;
        }
        // 3. 单字虚字口吃：仅折叠 3 连字（「在在在你…」）或句首/分句首 2 连字（「我我觉得…」），
        // 绝不误杀句中正常同字相连（「我现在在家」「我现在在上海」「放在在线文档里」「早就就位」「成就就是」）。
        if STUTTER_ONE.contains(c[i]) {
            let mut run = 1usize;
            while i + run < c.len() && c[i + run] == c[i] {
                run += 1;
            }
            let at_clause_start = i == 0 || !is_han(c[i - 1]);
            if run >= 3 || (run == 2 && at_clause_start) {
                out.push(c[i]);
                i += run;
                continue;
            }
        }
        out.push(c[i]);
        i += 1;
    }
    out
}

fn spoken_alnum_codes(s:&str) -> String {
    static CODE: OnceLock<Regex> = OnceLock::new();
    let rx = re(&CODE,r"[A-Za-z]+(?: *[零〇一二三四五六七八九]+(?:点[零〇一二三四五六七八九]+)?(?: *[A-Z]+)?)+");
    rx.replace_all(s,|cap:&regex::Captures| {
        let m=cap.get(0).unwrap();
        let raw=m.as_str();
        let prefix=raw.split(|c:char| !c.is_ascii_alphabetic()).next().unwrap();
        let rest=s[m.end()..].trim_start();
        let version=prefix=="Python" && raw.contains('点');
        if (!version && prefix!="v" && !prefix.bytes().all(|b|b.is_ascii_uppercase()))
            || matches!(prefix,"IF"|"AND"|"OR"|"THE"|"IN"|"TO")
            || s[..m.start()].ends_with(|c:char|c.is_ascii_alphanumeric())
            || rest.starts_with(|c:char|"下个次遍条块点样边会十百千万年月日天时分秒种台份张只位本件步行".contains(c)) {
            return raw.to_owned()
        }
        let mut out=prefix.to_owned();
        if version {out.push(' ');}
        for c in raw[prefix.len()..].chars().filter(|c| *c!=' ') {
            out.push(match c {
                '点'=>'.','〇'=>'0',
                _=>"零一二三四五六七八九".chars().position(|x| x==c).map_or(c,|n|(b'0'+n as u8) as char),
            });
        }
        out
    }).into_owned()
}

#[test]
#[ignore = "requires 200 private local dictations supplied via VALLEY_ITN_CASES"]
fn spoken_codes_local_history() {
    let path=std::env::var("VALLEY_ITN_CASES").unwrap();
    let rows:Vec<String>=serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(rows.len(),200);
    for (idx,row) in rows.iter().enumerate(){
        let input=spoken_dots(&drop_stutter(&drop_fillers(row)));
        let expected=input.replace("GPS五八点九二","GPS58.92").replace("M六","M6").replace("OPS四点六","OPS4.6");
        assert!(spoken_alnum_codes(&input)==expected,"review local history case {idx}");
    }
}

#[test]
fn spoken_codes() {
    for (s,want) in [("T 九 S 三","T9S3"),("GPS 五八","GPS58"),("GPS五八点九二公里","GPS58.92 公里"),("M六的Mac","M6 的 Mac"),("OPS四点六了吧","OPS4.6 了吧"),("OPS 四","OPS4"),("Q 四 K","Q4K"),("v 二点一","v2.1"),("Python 三点一二","Python 3.12")] {
        assert_eq!(normalize(s),want);
    }
    for s in ["If 十五","review 一下","iPad 一个","GPS 一次","GPS 三点钟"] {assert_eq!(normalize(s),s);}
}

/// 口述的文件名和网址：「plan点md」「agents 点 md」「github点com」→ plan.md、agents.md、github.com。
/// 只认前面紧挨着英文或数字、后面是常见扩展名的「点」，「一点五」「三点开会」不会碰到。
fn spoken_dots(s: &str) -> String {
    static DOT: OnceLock<Regex> = OnceLock::new();
    re(
        &DOT,
        r"(?i)([A-Za-z0-9_\-]+)\s*点\s*(md|jsonl|json|js|ts|tsx|jsx|py|rs|go|cpp|exe|txt|html|css|toml|yaml|yml|png|jpg|svg|pdf|docx|xlsx|csv|zip|com|cn|io|ai|dev|org|net|app|sh|ps1|bat|dll|lnk)([^A-Za-z0-9]|$)",
    )
    .replace_all(s, "$1.$2$3")
    .into_owned()
}

fn is_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x3000..=0x303F | 0xFF00..=0xFFEF
    )
}

/// 仅做中英标点规范化（供云端整理返回后调用，不再二次执行删语气词/去口吃，避免误删模型保住的正文）。
/// 紧挨着中文的 , ? ! : ; 改成全角，并去掉它后面多余的空格；英文和数字之间的不动（「3,000」「v2.1」「Hello, world」）。
/// 最后统一补齐汉字与英文/数字之间的半角空格（见 `normalize_spacing`）。
pub fn normalize_punct(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let prev = out.chars().last();
        let next = chars[i + 1..].iter().copied().find(|c| !c.is_whitespace());
        let near_cjk =
            prev.is_some_and(is_cjk) || (next.is_some_and(is_cjk) && !prev.is_some_and(|p| p.is_ascii_alphanumeric()));
        let full = match c {
            ',' => Some('，'),
            '?' => Some('？'),
            '!' => Some('！'),
            ':' => Some('：'),
            ';' => Some('；'),
            _ => None,
        };
        match full {
            Some(f) if near_cjk => {
                out.push(f);
                while i + 1 < chars.len() && chars[i + 1] == ' ' {
                    i += 1;
                }
            }
            _ => out.push(c),
        }
        i += 1;
    }
    normalize_spacing(&out)
}

/// 确定性补齐「汉字 ↔ ASCII 字母/数字」之间的单个半角空格（0ms、0 token、100% 不漏）：
/// - 汉字紧邻 ASCII 字母或数字、或反过来，插一个空格（「山谷Valley」→「山谷 Valley」「2万行」→「2 万行」）；
/// - 数字后的 `%` / `‰` / `°C` 紧邻汉字时，单位与汉字之间插空格（「50%左右」→「50% 左右」，「50%」内部不动）；
/// - 全角中文标点与英文/数字之间不加空格；ASCII 与 ASCII 之间绝不动（`Qwen3-ASR`、`v2.1`、`3,000`）；
/// - 同一非空白 token 含 `/` 或 `\\`（路径、URL）时整段跳过，绝不拆开中文路径与网址。
pub fn normalize_spacing(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    let mut token = String::new();
    let flush = |token: &mut String, out: &mut String| {
        if token.is_empty() {
            return;
        }
        if token.contains('/') || token.contains('\\') {
            out.push_str(token);
        } else {
            let chars: Vec<char> = token.chars().collect();
            for (i, &c) in chars.iter().enumerate() {
                out.push(c);
                let Some(&next) = chars.get(i + 1) else { continue };
                let prev = if i > 0 { chars.get(i - 1).copied() } else { None };
                let han_ascii = (is_han(c) && next.is_ascii_alphanumeric())
                    || (c.is_ascii_alphanumeric() && is_han(next));
                let unit_han = matches!(c, '%' | '‰') && is_han(next)
                    || (c == 'C' && prev == Some('°') && is_han(next));
                if han_ascii || unit_han {
                    out.push(' ');
                }
            }
        }
        token.clear();
    };
    for ch in s.chars() {
        if ch.is_whitespace() {
            flush(&mut token, &mut out);
            out.push(ch);
        } else {
            token.push(ch);
        }
    }
    flush(&mut token, &mut out);
    out
}

/// 识别原文的确定性规范化：口头语 → 口吃式重复 → 口述文件名 → 中文旁半角标点转全角 → 中英/数字补空格。
pub fn normalize(s: &str) -> String {
    let s = spoken_alnum_codes(&spoken_dots(&drop_stutter(&drop_fillers(s))));
    normalize_punct(&s)
}

#[cfg(test)]
mod tests {
    use super::normalize;

    #[test]
    fn cases() {
        assert_eq!(normalize("所以提到教育,教育大家都很焦虑,这个"), "所以提到教育，教育大家都很焦虑，这个");
        assert_eq!(normalize("门事是什么意思?"), "门事是什么意思？");
        assert_eq!(normalize("大约 3,000 人"), "大约 3,000 人");
        assert_eq!(normalize("版本 v2.1, 下周发"), "版本 v2.1, 下周发");
        assert_eq!(normalize("Hello, world"), "Hello, world");
        assert_eq!(normalize("好的, 我们开始"), "好的，我们开始");
        assert_eq!(normalize("注意: 别删"), "注意：别删");
    }

    #[test]
    fn spoken() {
        assert_eq!(normalize("嗯，还有一些就参照的地方"), "还有一些就参照的地方");
        assert_eq!(normalize("我们把这个呃这个条给去掉"), "我们把这个条给去掉");
        assert_eq!(normalize("好的，嗯。"), "好的。");
        assert_eq!(normalize("嗯"), "嗯");
        assert_eq!(normalize("你一定要你一定要帮我写"), "你一定要帮我写");
        assert_eq!(normalize("所以我很我很气愤"), "所以我很气愤");
        assert_eq!(normalize("在在在你修改的时候"), "在你修改的时候");
        assert_eq!(normalize("我们研究研究再说，谢谢谢谢"), "我们研究研究再说，谢谢谢谢");
        assert_eq!(normalize("一个一个来，一步一步走"), "一个一个来，一步一步走");
        assert_eq!(normalize("是是是，看看哈哈"), "是是是，看看哈哈");
        assert_eq!(normalize("帮我完成这个plan点md里未完成的内容"), "帮我完成这个 plan.md 里未完成的内容");
        assert_eq!(normalize("补一个 agents 点 md，打开github点com"), "补一个 agents.md，打开 github.com");
        assert_eq!(normalize("一点五倍，三点开会"), "一点五倍，三点开会");
        assert_eq!(normalize("我希望你能，我希望你能帮我优化"), "我希望你能帮我优化");
        // 回归锁死：绝不误删合法短句、实义「嗯」与正常同字相连。
        assert_eq!(normalize("嗯？"), "嗯？");
        assert_eq!(normalize("嗯!"), "嗯！");
        assert_eq!(normalize("你只回一个嗯字。"), "你只回一个嗯字。");
        assert_eq!(normalize("我嗯了一声。"), "我嗯了一声。");
        assert_eq!(normalize("里面都是嗯浅色的，所以嗯可能不行。"), "里面都是浅色的，所以可能不行。");
        assert_eq!(normalize("我现在在家。"), "我现在在家。");
        assert_eq!(normalize("我现在在上海。"), "我现在在上海。");
        assert_eq!(normalize("放在在线文档里。"), "放在在线文档里。");
        assert_eq!(normalize("早就就位，成就就是这样，其他他人不管。"), "早就就位，成就就是这样，其他他人不管。");
        assert_eq!(normalize("我我觉得没问题"), "我觉得没问题");
        assert_eq!(super::normalize_punct("嗯, 我现在在家?"), "嗯，我现在在家？");
    }

    #[test]
    fn spacing_between_han_and_ascii() {
        let n = super::normalize_spacing;
        assert_eq!(n("我这个山谷Valley移动端的所有错误"), "我这个山谷 Valley 移动端的所有错误");
        assert_eq!(n("如果不分层，就是一个英伟达模型厂和usage的关系。"), "如果不分层，就是一个英伟达模型厂和 usage 的关系。");
        assert_eq!(n("我的prompt有62 tokens，PR我看过了（SGLang）。"), "我的 prompt 有 62 tokens，PR 我看过了（SGLang）。");
        assert_eq!(n("用Qwen3-ASR的识别，吞吐提升了50%左右，2万行代码。"), "用 Qwen3-ASR 的识别，吞吐提升了 50% 左右，2 万行代码。");
        assert_eq!(n("打开 C:\\Users\\15pro\\MyProject\\山谷Valley\\app 看看 plan.md 的内容"), "打开 C:\\Users\\15pro\\MyProject\\山谷Valley\\app 看看 plan.md 的内容");
        assert_eq!(n("访问 file:///c:/Users/15pro/山谷Valley 看看"), "访问 file:///c:/Users/15pro/山谷Valley 看看");
        assert_eq!(n("Valley移动端 usage的 2万行 5月8号 2K屏"), "Valley 移动端 usage 的 2 万行 5 月 8 号 2K 屏");
        assert_eq!(n("温度30°C左右，占比50‰以上"), "温度 30°C 左右，占比 50‰ 以上");
        assert_eq!(n("版本 v2.1、3,000 人、run.sh、KV Cache 原样保留"), "版本 v2.1、3,000 人、run.sh、KV Cache 原样保留");
        assert_eq!(super::normalize("我这个山谷Valley移动端"), "我这个山谷 Valley 移动端");
    }
}

pub fn join_parts(parts: &[String]) -> String {
    let mut result = String::new();
    for part in parts {
        if result.ends_with(|c: char| c.is_ascii_alphanumeric())
            && part.starts_with(|c: char| c.is_ascii_alphanumeric()) {
            result.push(' ');
        }
        result.push_str(part);
    }
    result
}

/// 后一段开头多识别了前一段末尾约 1.2 秒（见 `audio::OVERLAP_FRAMES`），去掉这段重复。
/// 只看字母数字：在前一段最后 10 个字里、后一段前 6 个字起，找至少 3 个字的公共片段，
/// 删到后一段里这个片段的末尾。找不到就原样保留，宁可多一点重复（整理会折叠），也不误删。
pub fn drop_overlap<'a>(prev: &str, next: &'a str) -> &'a str {
    const TAIL: usize = 10;
    const HEAD_START: usize = 6;
    const HEAD: usize = 40;
    const MIN_RUN: usize = 3;
    // 同一个音两遍可能写成不同的字，「注册上他 / 注册上它」不认成一样就会剩下半个字。
    let key = |c: char| {
        c.is_alphanumeric().then(|| match c {
            '她' | '它' => '他',
            '地' | '得' => '的',
            _ => c.to_lowercase().next().unwrap_or(c),
        })
    };
    let tail: Vec<char> = prev.chars().filter_map(key).collect();
    let tail = &tail[tail.len().saturating_sub(TAIL + HEAD)..];
    let head: Vec<(usize, char)> = next
        .char_indices()
        .filter_map(|(i, c)| key(c).map(|k| (i + c.len_utf8(), k)))
        .take(HEAD)
        .collect();
    let mut best: Option<(usize, usize)> = None; // (长度, 后一段里片段末尾的序号)
    for start in 0..head.len().min(HEAD_START) {
        for t0 in 0..tail.len() {
            let run = (0..)
                .take_while(|&k| start + k < head.len() && t0 + k < tail.len() && head[start + k].1 == tail[t0 + k])
                .count();
            let ends_near_tail = t0 + run + TAIL >= tail.len();
            if run >= MIN_RUN && ends_near_tail && best.is_none_or(|(len, _)| run > len) {
                best = Some((run, start + run - 1));
            }
        }
    }
    let Some((_, last)) = best else { return next };
    next[head[last].0..].trim_start_matches(|c: char| !c.is_alphanumeric())
}

#[cfg(test)]
mod overlap_tests {
    use super::drop_overlap;

    #[test]
    fn drops_only_clear_overlap() {
        assert_eq!(drop_overlap("我们要用最快的思", "最快的思维，去说出来。"), "维，去说出来。");
        assert_eq!(drop_overlap("不是读。技术", "不是读出来，而是用最快的思维"), "出来，而是用最快的思维");
        assert_eq!(drop_overlap("然后打开 Typeless 看", "Typeless 看一下效果"), "一下效果");
        assert_eq!(drop_overlap("我怎么可能注册上他?", "我们现在注册上它,然后这边"), "然后这边");
        // 没有公共片段：原样保留。
        assert_eq!(drop_overlap("今天天气很好。", "我们出去走走吧"), "我们出去走走吧");
        // 公共片段不在前一段末尾：不是重叠，保留。
        assert_eq!(drop_overlap("最快的思维很重要，然后我们继续往下说别的事情了", "最快的思维要练"), "最快的思维要练");
        assert_eq!(drop_overlap("", "你好世界"), "你好世界");
    }
}
