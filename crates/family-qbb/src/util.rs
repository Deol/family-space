//! 输入解析的公共约定：字段别名、标量保真、相对路径、脱敏、时间精度、缺口。
//!
//! 这里的原则是「白名单取值」：只有明确认识的键与列才进入清单，其余的一律
//! 记为缺口或错误，绝不把整份原始对象（可能含凭据、签名地址）复制进 `metadata`。

use anyhow::{bail, Context, Result};
use chrono::{DateTime, NaiveDate, NaiveDateTime};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

/// 缺口去重并排序，保证同一输入重复运行得到完全一致的清单。
#[derive(Default)]
pub struct Gaps {
    items: BTreeMap<(String, String, String), String>,
}

impl Gaps {
    pub fn add(&mut self, code: &str, entity: &str, key: &str, detail: impl Into<String>) {
        self.items
            .entry((code.to_string(), entity.to_string(), key.to_string()))
            .or_insert_with(|| detail.into());
    }

    pub fn into_vec(self) -> Vec<family_core::Gap> {
        self.items
            .into_iter()
            .map(|((code, entity, key), detail)| family_core::Gap {
                code,
                entity,
                key,
                detail,
            })
            .collect()
    }
}

/// 大小写不敏感的别名查找。值一律原样保留；同一对象里出现仅大小写不同的同义键
/// 视为歧义并报错，避免悄悄选错一个。
pub fn field<'a>(obj: &'a Map<String, Value>, aliases: &[&str]) -> Result<Option<&'a Value>> {
    // 别名按优先级精确匹配；同一别名出现仅大小写不同的另一个键才算歧义。
    for alias in aliases {
        if let Some(value) = obj.get(*alias) {
            if let Some(other) = obj
                .keys()
                .find(|k| k.as_str() != *alias && k.eq_ignore_ascii_case(alias))
            {
                bail!("字段大小写歧义：{alias} 与 {other}");
            }
            return Ok(if matches!(value, Value::Null) {
                None
            } else {
                Some(value)
            });
        }
    }
    // 再按别名的大小写不敏感形式匹配一次。
    for alias in aliases {
        let mut hits = obj
            .iter()
            .filter(|(key, _)| key.eq_ignore_ascii_case(alias));
        let Some((key, value)) = hits.next() else {
            continue;
        };
        if let Some((other, _)) = hits.next() {
            bail!("字段大小写歧义：{key} 与 {other}");
        }
        return Ok(if matches!(value, Value::Null) {
            None
        } else {
            Some(value)
        });
    }
    Ok(None)
}

/// 返回未被认识的键名（只返回键名，不返回取值），供 `unknown_json_field` 缺口使用。
pub fn unknown_keys(obj: &Map<String, Value>, recognized: &[&str]) -> Vec<String> {
    obj.keys()
        .filter(|k| {
            !recognized
                .iter()
                .any(|a| a.eq_ignore_ascii_case(k.as_str()))
        })
        .cloned()
        .collect()
}

/// 标量转字符串：数字走 `Number::to_string()`，借助 serde_json 的
/// `arbitrary_precision` 保留原始十进制字面量，绝不经过 f64。
pub fn scalar(value: &Value) -> Result<Option<String>> {
    match value {
        Value::Null => Ok(None),
        Value::String(s) => Ok(Some(s.clone())),
        Value::Number(n) => Ok(Some(n.to_string())),
        Value::Bool(_) | Value::Array(_) | Value::Object(_) => {
            bail!("字段应为字符串或数字，实际为复合/布尔类型")
        }
    }
}

pub fn opt_str(obj: &Map<String, Value>, aliases: &[&str]) -> Result<Option<String>> {
    match field(obj, aliases)? {
        None => Ok(None),
        Some(v) => scalar(v),
    }
}

pub fn req_str(obj: &Map<String, Value>, aliases: &[&str], what: &str) -> Result<String> {
    match opt_str(obj, aliases)? {
        Some(s) if !s.trim().is_empty() => Ok(s),
        _ => bail!("缺少必需字段 {what}"),
    }
}

/// 整数解析同样只走字符串，避免把超大数值 ID 或毫秒时间戳读成 f64。
pub fn opt_int<T: std::str::FromStr>(
    obj: &Map<String, Value>,
    aliases: &[&str],
) -> Result<Option<T>> {
    match opt_str(obj, aliases)? {
        None => Ok(None),
        Some(s) => s
            .trim()
            .parse::<T>()
            .map(Some)
            .map_err(|_| anyhow::anyhow!("整数字段不是合法十进制数（长度 {}）", s.len())),
    }
}

/// 只接受普通相对路径：拒绝绝对路径、`..`、`.` 显式分量、反斜杠、控制字符和空串。
pub fn safe_rel(raw: &str) -> Result<PathBuf> {
    if raw.is_empty() || raw.chars().any(|c| c.is_control()) || raw.contains('\\') {
        bail!("相对路径为空、含控制字符或反斜杠");
    }
    let mut out = PathBuf::new();
    for component in Path::new(raw).components() {
        match component {
            Component::Normal(name) => out.push(name),
            _ => bail!("路径越界或含非普通分量"),
        }
    }
    if out.as_os_str().is_empty() {
        bail!("空相对路径");
    }
    Ok(out)
}

/// 逐段检查符号链接后给出 root 内的绝对路径；仅用于读取，不写任何文件。
pub fn resolve_in(root: &Path, rel: &Path) -> Result<PathBuf> {
    let mut path = root.to_path_buf();
    for component in rel.components() {
        let Component::Normal(name) = component else {
            bail!("路径越界");
        };
        path.push(name);
        let meta = path
            .symlink_metadata()
            .with_context(|| format!("无法读取路径分量 {}", name.to_string_lossy()))?;
        if meta.file_type().is_symlink() {
            bail!("符号链接不接受：{}", rel.display());
        }
    }
    Ok(path)
}

/// 疑似凭据或签名地址的标记。命中后只替换该片段，不删除整段正文。
const CREDENTIAL_MARKERS: &[&str] = &[
    "signature=",
    "x-amz-",
    "q-signature",
    "q-sign-",
    "ossaccesskeyid",
    "x-cos-security-token",
    "token=",
    "access_key",
    "secret_key",
    "api_key=",
    "apikey=",
    "password=",
    "passwd=",
    "private_key",
    "authorization:",
    "bearer ",
    "cookie:",
    "set-cookie",
    "session_id=",
    "sessionid=",
];

const URL_SENSITIVE: &[&str] = &[
    "signature",
    "sign=",
    "token",
    "key=",
    "expires",
    "credential",
    "q-sign",
    "x-amz",
    "x-cos",
];

fn token_end(lower: &[u8], start: usize) -> usize {
    let mut end = start;
    while end < lower.len()
        && !matches!(
            lower[end],
            b' ' | b'\t'
                | b'\n'
                | b'\r'
                | b'"'
                | b'\''
                | b'<'
                | b'>'
                | b','
                | b';'
                | b'&'
                | b')'
                | b']'
        )
    {
        end += 1;
    }
    end
}

/// 脱敏：把疑似 URL 查询签名、令牌、Cookie、密钥等片段换成 `[redacted]`。
/// 返回 (结果, 是否发生替换)。UTF-8 字节边界由 ASCII 标记位置保证。
pub fn redact(text: &str) -> (String, bool) {
    let lower = text.as_bytes().to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    let mut changed = false;
    for _ in 0..64 {
        let mut found: Option<(usize, usize)> = None;
        for marker in ["https://", "http://"]
            .iter()
            .chain(CREDENTIAL_MARKERS.iter())
        {
            let mut from = cursor;
            while from + marker.len() <= lower.len() {
                let Some(pos) = lower[from..]
                    .windows(marker.len())
                    .position(|w| w == marker.as_bytes())
                else {
                    break;
                };
                let at = from + pos;
                let mut scan_from = if marker.ends_with(':') || marker.ends_with(' ') {
                    at + marker.len()
                } else {
                    at
                };
                while scan_from < lower.len() && lower[scan_from].is_ascii_whitespace() {
                    scan_from += 1;
                }
                let end = token_end(&lower, scan_from).max(at + marker.len());
                if *marker == "https://" || *marker == "http://" {
                    let url = &lower[at..end];
                    let risky = url.contains(&b'?')
                        || url.contains(&b'#')
                        || url.contains(&b'@')
                        || URL_SENSITIVE
                            .iter()
                            .any(|m| url.windows(m.len()).any(|w| w == m.as_bytes()));
                    if !risky {
                        from = at + marker.len();
                        continue;
                    }
                }
                if found.map(|(f, _)| at < f).unwrap_or(true) {
                    found = Some((at, end));
                }
                break;
            }
        }
        let Some((at, end)) = found else { break };
        out.push_str(&text[cursor..at]);
        out.push_str("[redacted]");
        changed = true;
        cursor = end.max(at + 1);
    }
    out.push_str(&text[cursor..]);
    (out, changed)
}

pub fn has_sensitive(text: &str) -> bool {
    redact(text).1
}

/// 时间原文必须逐字保留，因此出现可疑内容时报错而不是脱敏后改写。
pub fn checked_time(raw: Option<String>, entity: &str, key: &str) -> Result<Option<String>> {
    if let Some(value) = &raw {
        if has_sensitive(value) {
            bail!("{entity} 的时间原文含疑似凭据或签名地址，拒绝写入清单（{key}）");
        }
    }
    Ok(raw)
}

/// 表情短码只标记、不推断语义；emoji 原文（含 ZWJ、肤色、变体选择符）原样保留。
pub fn looks_like_emoji_shortcode(text: &str) -> bool {
    let mut rest = text;
    while let Some(start) = rest.find('[') {
        let after = &rest[start + 1..];
        let Some(end) = after.find(']') else { break };
        let code = &after[..end];
        let plausible = !code.is_empty()
            && code.chars().count() <= 16
            && !code.chars().any(char::is_whitespace)
            && (code
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || ":_+-".contains(c))
                || !code.is_ascii());
        if plausible {
            return true;
        }
        rest = &after[end + 1..];
    }
    text.starts_with('/')
        && text
            .chars()
            .nth(1)
            .is_some_and(|c| !c.is_ascii() && !c.is_whitespace())
}

/// 时间只做精度分类，不做时区归一化、不用导入时间补值，原文另存于清单字段。
pub struct TimeInfo {
    pub precision: &'static str,
    pub unit: &'static str,
    pub timezone: &'static str,
    pub unix_ms: Option<String>,
    pub unix_s: Option<String>,
    pub remainder_ms: Option<u32>,
    /// (缺口码, 说明)
    pub gaps: Vec<(&'static str, &'static str)>,
}

impl TimeInfo {
    pub fn to_value(&self) -> Value {
        let mut map = Map::new();
        map.insert("precision".into(), Value::String(self.precision.into()));
        map.insert("unit".into(), Value::String(self.unit.into()));
        map.insert("timezone".into(), Value::String(self.timezone.into()));
        if let Some(v) = &self.unix_ms {
            map.insert("unix_ms".into(), Value::String(v.clone()));
        }
        if let Some(v) = &self.unix_s {
            map.insert("unix_s".into(), Value::String(v.clone()));
        }
        if let Some(v) = self.remainder_ms {
            map.insert("remainder_ms".into(), Value::from(v as u64));
        }
        Value::Object(map)
    }
}

pub fn classify_time(raw: &str) -> TimeInfo {
    let mut info = TimeInfo {
        precision: "unknown",
        unit: "unknown",
        timezone: "unknown",
        unix_ms: None,
        unix_s: None,
        remainder_ms: None,
        gaps: Vec::new(),
    };
    let s = raw.trim();
    if s.is_empty() {
        info.gaps
            .push(("time_precision_unknown", "时间原文为空，未知保留"));
        return info;
    }
    if s.bytes().all(|b| b.is_ascii_digit()) {
        match s.len() {
            n if n >= 12 => {
                info.precision = "instant_assumed_ms";
                info.unit = "unix_ms_assumed";
                info.timezone = "utc_by_definition";
                info.unix_ms = Some(s.to_string());
                info.unix_s = Some(s[..n - 3].to_string());
                info.remainder_ms = s[n - 3..].parse::<u32>().ok();
                info.gaps.push((
                    "timestamp_unit_assumed",
                    "纯数字时间按 Unix 毫秒假设，原值与余数已保留；单位未经平台确认",
                ));
            }
            10 => {
                info.precision = "instant_assumed_s";
                info.unit = "unix_s_assumed";
                info.timezone = "utc_by_definition";
                info.unix_s = Some(s.to_string());
                info.gaps.push((
                    "timestamp_unit_assumed",
                    "10 位数字按 Unix 秒假设；单位未经平台确认",
                ));
            }
            8 if NaiveDate::parse_from_str(s, "%Y%m%d").is_ok() => {
                info.precision = "date";
                info.unit = "yyyymmdd";
                info.timezone = "n/a";
                info.gaps
                    .push(("date_only", "仅有日期精度，没有时刻，不可补午夜或时区"));
            }
            _ => info
                .gaps
                .push(("time_precision_unknown", "无法识别的数字时间，原文保留")),
        }
        return info;
    }
    if NaiveDate::parse_from_str(s, "%Y-%m-%d").is_ok() {
        info.precision = "date";
        info.unit = "yyyy-mm-dd";
        info.timezone = "n/a";
        info.gaps
            .push(("date_only", "仅有日期精度，没有时刻，不可补午夜或时区"));
    } else if DateTime::parse_from_rfc3339(s).is_ok() {
        info.precision = "instant";
        info.unit = "rfc3339";
        info.timezone = if s.ends_with('Z') { "utc" } else { "offset" };
    } else if NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").is_ok()
        || NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S").is_ok()
    {
        info.precision = "local_datetime";
        info.unit = "naive_datetime";
        info.timezone = "unknown";
        info.gaps.push((
            "timezone_unknown",
            "无时区的本地墙上时间，时区未知，不做 UTC 折算",
        ));
    } else {
        info.gaps.push((
            "time_precision_unknown",
            "无法识别的时间格式，原文保留，不用导入时间填充",
        ));
    }
    info
}

/// 把时间分类写入实体的 `metadata.time`，并登记该实体的时间缺口。
pub fn attach_time(
    metadata: &mut Map<String, Value>,
    field_name: &str,
    raw: Option<&str>,
    gaps: &mut Gaps,
    entity: &str,
    key: &str,
) {
    let Some(raw) = raw else { return };
    let info = classify_time(raw);
    let entry = metadata
        .entry("time".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if let Value::Object(map) = entry {
        map.insert(field_name.into(), info.to_value());
    }
    for (code, detail) in &info.gaps {
        gaps.add(code, entity, key, format!("{field_name}: {detail}"));
    }
}

/// 别名表：所有名字大小写不敏感，值一律区分大小写保留。
pub mod aliases {
    pub const RECORD_ID: &[&str] = &["actid", "actId", "recordId", "record_id", "id", "key"];
    pub const COMMENT_ID: &[&str] = &["commentId", "comment_id", "id", "key", "cid"];
    pub const ASSET_ID: &[&str] = &[
        "fileId", "file_id", "id", "asset_id", "assetId", "itemId", "item_id",
    ];
    pub const ATTACHMENT_ID: &[&str] = &["attachmentId", "attachment_id", "id", "key"];
    pub const REACTION_ID: &[&str] = &["reactionId", "reaction_id", "id", "key", "likeId"];
    /// 实体行上的作者代号列；不能把记录/评论自身的 `id` 当成作者。
    pub const AUTHOR_ID_FIELD: &[&str] = &[
        "author_id",
        "authorId",
        "userId",
        "user_id",
        "memberId",
        "member_id",
        "uid",
        "authorKey",
    ];
    /// 成员名册行的自身 `id` 才是作者代号。
    pub const AUTHOR_ID: &[&str] = &[
        "author_id",
        "authorId",
        "userId",
        "user_id",
        "memberId",
        "member_id",
        "uid",
        "authorKey",
        "id",
    ];
    pub const AUTHOR_NAME: &[&str] = &[
        "author_name",
        "authorName",
        "nickName",
        "nickname",
        "name",
        "displayName",
        "author",
    ];
    pub const PATH: &[&str] = &[
        "path",
        "filePath",
        "file_path",
        "relativePath",
        "relative_path",
        "fileName",
        "file_name",
        "locator",
    ];
    pub const RECORD_REF: &[&str] = &["recordId", "record_id", "actid", "actId", "record_key"];
    pub const ITEM_ID: &[&str] = &["itemId", "item_id", "itemKey", "item_key"];
    pub const POSITION: &[&str] = &[
        "position",
        "sort",
        "order",
        "sortOrder",
        "sort_order",
        "seq",
    ];
    pub const KIND: &[&str] = &["kind", "type", "mediaType", "media_type", "recordKind"];
    pub const TEXT: &[&str] = &["text", "content", "description", "desc", "des"];
    pub const BODY: &[&str] = &["body", "content", "text", "comment", "message"];
    pub const DATE: &[&str] = &["date", "day", "recordDate", "actiDate", "line_date"];
    pub const PUBLISHED: &[&str] = &[
        "published_at",
        "publishedAt",
        "publishTime",
        "createdAt",
        "createTime",
        "actiTime",
        "time",
        "timestamp",
    ];
    pub const UPDATED: &[&str] = &[
        "updated_at",
        "updatedAt",
        "updateTime",
        "editTime",
        "modifyTime",
    ];
    pub const TARGET_KIND: &[&str] = &[
        "target_kind",
        "targetKind",
        "targetType",
        "target_type",
        "target",
    ];
    pub const TARGET_ID: &[&str] = &[
        "target_id",
        "targetId",
        "targetKey",
        "recordId",
        "record_id",
        "actid",
    ];
    pub const PARENT: &[&str] = &["parent_id", "parentId", "replyId", "reply_id", "parentKey"];
    pub const TIME_RAW: &[&str] = &[
        "time_raw",
        "timeRaw",
        "time",
        "commentTime",
        "createTime",
        "createdAt",
        "created_at",
        "comment_time",
    ];
    pub const AT_MS: &[&str] = &["at_ms", "atMs", "offsetMs", "timecode_ms"];
    pub const ATTACHMENT_REF: &[&str] = &["attachment_id", "attachmentId", "attachmentKey"];
    pub const EMOJI: &[&str] = &["emoji", "reaction", "sticker", "symbol", "code"];
    pub const COUNT: &[&str] = &["count", "total", "expected", "value", "n"];
    pub const ENTITY: &[&str] = &["entity", "type", "kind", "name"];
    pub const ROLE: &[&str] = &["role", "relation", "title"];
    pub const QUALITY: &[&str] = &["quality", "quality_source", "version"];
    pub const SHA256: &[&str] = &["sha256", "sha_256", "hash"];
    pub const BYTES: &[&str] = &["bytes", "size", "length"];
    pub const STATUS: &[&str] = &["status", "state"];
}

/// 标准化文档/CSV 表的已知顶层键与列名（大小写不敏感）。
pub const DOCUMENT_KEYS: &[&str] = &[
    "format",
    "expected",
    "counts",
    "assets",
    "files",
    "file_map",
    "records",
    "comments",
    "replies",
    "attachments",
    "reactions",
    "likes",
    "authors",
    "members",
];
