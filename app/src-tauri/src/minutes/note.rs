//! 模型写的纪要是一条纯文字流，以 `@@` 开头的行说明下面是什么（格式见 prompts/minutes/note-format.md，来自 Taplog）。
//! 这里只管读懂它；画出来在前端 `src/intelligent-ui/`。
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Source {
    pub s: [u32; 2],
    pub kind: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Plain {
    pub text: String,
    #[serde(default)]
    pub s: Option<[u32; 2]>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Block {
    pub id: u32,
    /// 属于哪一部分，空是跟着前一块。
    #[serde(default)]
    pub section: String,
    pub title: String,
    #[serde(default)]
    pub topic: String,
    pub sources: Vec<Source>,
    /// Intelligent UI 源码。
    pub ui: String,
    /// 同样意思的纯文字，画不出来时和复制时用它。
    pub plain: Vec<Plain>,
}

fn ranges(field: &str) -> Option<Vec<Source>> {
    let mut out = Vec::new();
    for part in field.split([',', '，', ';', '；']).map(str::trim).filter(|p| !p.is_empty()) {
        let mut kind = "main";
        let mut nums = Vec::new();
        for w in part.split(|c: char| c.is_whitespace() || matches!(c, '-' | '–' | '—' | '~' | '#' | '[' | ']')).filter(|w| !w.is_empty()) {
            match w.parse::<u32>() {
                Ok(n) => nums.push(n),
                Err(_) if matches!(w, "main" | "again" | "caveat" | "example") => kind = w,
                Err(_) => return None,
            }
        }
        let (a, b) = (*nums.first()?, *nums.last()?);
        out.push(Source { s: [a.min(b), a.max(b)], kind: kind.into() });
    }
    (!out.is_empty()).then_some(out)
}

/// 把模型这次写的接到已有的块后面。[shown] 是这次给它看的句子编号范围，别的编号不认。
/// 返回加了或改了几块。
pub fn absorb(blocks: &mut Vec<Block>, text: &str, shown: [u32; 2]) -> usize {
    enum At {
        None,
        Ui,
        Plain,
    }
    let clip = |list: Vec<Source>| -> Vec<Source> {
        let kept: Vec<Source> = list.into_iter().filter(|s| s.s[0] >= shown[0] && s.s[1] <= shown[1]).collect();
        if kept.is_empty() { vec![Source { s: shown, kind: "main".into() }] } else { kept }
    };
    let mut at = At::None;
    let mut section = String::new();
    let mut changed = 0usize;
    for line in text.lines() {
        let t = line.trim();
        if let Some(head) = t.strip_prefix("@@") {
            let head = head.trim();
            let (op, rest) = head.split_once(|c: char| c.is_whitespace() || c == ':' || c == '：').unwrap_or((head, ""));
            let rest = rest.trim();
            at = At::None;
            match op.to_ascii_lowercase().as_str() {
                "section" => section = rest.to_string(),
                "plain" if changed > 0 => at = At::Plain,
                "block" => {
                    let fields: Vec<&str> = rest.split('|').map(str::trim).collect();
                    let found = fields.iter().enumerate().skip(1).find_map(|(i, f)| ranges(f).map(|r| (i, r)));
                    let words = &fields[..found.as_ref().map_or(fields.len(), |f| f.0)];
                    if words[0].is_empty() {
                        continue;
                    }
                    blocks.push(Block {
                        id: blocks.last().map_or(1, |b| b.id + 1),
                        section: std::mem::take(&mut section),
                        title: words[0].to_string(),
                        topic: words.get(1).unwrap_or(&"").to_string(),
                        sources: clip(found.map(|f| f.1).unwrap_or_default()),
                        ui: String::new(),
                        plain: Vec::new(),
                    });
                    changed += 1;
                    at = At::Ui;
                }
                "more" => {
                    if let Some(b) = blocks.last_mut() {
                        b.sources.extend(clip(ranges(rest).unwrap_or_default()));
                        b.ui.push('\n');
                        changed += 1;
                        at = At::Ui;
                    }
                }
                _ => {}
            }
            continue;
        }
        let Some(b) = blocks.last_mut() else { continue };
        match at {
            At::Ui if !t.starts_with("```") => {
                b.ui.push_str(line);
                b.ui.push('\n');
            }
            At::Plain if !t.is_empty() && !t.starts_with("```") => {
                let body = t.trim_start_matches(['-', '*', '•']).trim();
                let (s, words) = match body.strip_prefix('[').and_then(|r| r.split_once(']')) {
                    Some((n, rest)) if ranges(n).is_some() => (ranges(n).map(|r| r[0].s), rest.trim()),
                    _ => (None, body),
                };
                let s = s.filter(|s| s[0] >= shown[0] && s[1] <= shown[1]);
                if !words.is_empty() {
                    b.plain.push(Plain { text: words.to_string(), s });
                }
            }
            _ => {}
        }
    }
    // 只有标题、什么都没写出来的不要。
    let before = blocks.len();
    blocks.retain(|b| !b.ui.trim().is_empty() || !b.plain.is_empty());
    changed.saturating_sub(before - blocks.len())
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Item {
    pub text: String,
    pub who: String,
    pub due: String,
    pub s: Option<[u32; 2]>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Summary {
    pub title: String,
    pub brief: String,
    pub points: Vec<Item>,
    pub decisions: Vec<Item>,
    pub todos: Vec<Item>,
    pub questions: Vec<Item>,
}

/// 编号不对的出处去掉，内容留着。
pub fn summary(text: &str, last: u32) -> Result<Summary, String> {
    let from = text.find('{').ok_or("总结的格式不对")?;
    let to = text.rfind('}').ok_or("总结的格式不对")?;
    let v: serde_json::Value = serde_json::from_str(text.get(from..=to).ok_or("总结的格式不对")?).map_err(|_| "总结的格式不对")?;
    let word = |v: &serde_json::Value, k: &str| v[k].as_str().unwrap_or_default().trim().to_string();
    let list = |k: &str| -> Vec<Item> {
        v[k].as_array()
            .into_iter()
            .flatten()
            .map(|i| {
                let n = |j: usize| i["s"][j].as_u64().map(|n| n as u32);
                let s = n(0).map(|a| [a, n(1).unwrap_or(a)]).filter(|s| s[0] >= 1 && s[0] <= s[1] && s[1] <= last);
                Item { text: word(i, "text"), who: word(i, "who"), due: word(i, "due"), s }
            })
            .filter(|i| !i.text.is_empty())
            .collect()
    };
    let out = Summary { title: word(&v, "title"), brief: word(&v, "brief"), points: list("points"), decisions: list("decisions"), todos: list("todos"), questions: list("questions") };
    if out.brief.is_empty() && out.points.is_empty() { Err("总结是空的".into()) } else { Ok(out) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_blocks_more_and_plain_and_refuses_unknown_numbers() {
        let mut b = Vec::new();
        let n = absorb(&mut b, "@@section 开场\n@@idea 画一张表\n@@block 先定价格再定渠道 | 定价 | 3-6, 8 caveat\n<Text s=\"3-6\">先定价格。</Text>\n@@plain\n- [3-6] 先定价格\n- [99-100] 编的出处\n@@block 只有标题 | x | 7\n", [1, 10]);
        assert_eq!((n, b.len()), (1, 1));
        assert_eq!((b[0].section.as_str(), b[0].topic.as_str()), ("开场", "定价"));
        assert_eq!(b[0].sources[1], Source { s: [8, 8], kind: "caveat".into() });
        assert_eq!(b[0].plain[1].s, None);
        absorb(&mut b, "```\n@@more 12-14\n<Text>再补一句</Text>\n@@plain\n- [12] 再补一句\n```", [11, 15]);
        assert_eq!(b.len(), 1);
        assert!(b[0].ui.contains("先定价格") && b[0].ui.contains("再补一句"));
        assert_eq!(absorb(&mut b, "@@wait", [16, 20]), 0);
    }

    #[test]
    fn summary_keeps_text_but_drops_bad_references() {
        let s = summary("好的：{\"title\":\"周会\",\"brief\":\"定了价格。\",\"todos\":[{\"text\":\"小王发报价\",\"who\":\"小王\",\"due\":null,\"s\":[4,90]}]}", 10).unwrap();
        assert_eq!((s.todos[0].who.as_str(), s.todos[0].s), ("小王", None));
        assert!(summary("抱歉", 3).is_err());
    }
}
