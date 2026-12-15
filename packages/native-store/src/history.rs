//! SQLite 内部按 JSON Pointer 保存历史数组。对外仍交付完整 SaveSlot。
use super::{Connection, StoreError};
use rusqlite::params;
use serde_json::value::RawValue;
use std::collections::{BTreeMap, BTreeSet};

pub(super) const SQL: &str = "CREATE TABLE archive_history (slot_id TEXT NOT NULL REFERENCES archive_slots(slot_id) ON DELETE CASCADE, path TEXT NOT NULL, page INTEGER NOT NULL, payload TEXT NOT NULL, PRIMARY KEY (slot_id,path,page)) WITHOUT ROWID";
const INDEX: &str = "archive_page_counts";
// 仅决定 SQLite 行粒度。尾页可继续追加，完整页在内容相同时不改写。
const PAGE_ROWS: usize = 64;

pub(super) struct Partition {
    pub body: String,
    pages: Vec<(String, usize, String)>,
}

impl Partition {
    pub fn from_slot(slot: &engine::SaveSlot) -> Result<Self, StoreError> {
        let json = serde_json::to_string(slot)?;
        let mut pages = Vec::new();
        let mut counts = BTreeMap::new();
        let body = layout(&json, |path, rows| {
            if rows.get() == "[]" {
                return Ok(None);
            }
            let records: Vec<&RawValue> = serde_json::from_str(rows.get())?;
            counts.insert(path.to_owned(), records.len());
            for (page, chunk) in records.chunks(PAGE_ROWS).enumerate() {
                pages.push((path.to_owned(), page, serde_json::to_string(chunk)?));
            }
            Ok(Some("[]".to_owned()))
        })?;
        let mut root: BTreeMap<String, &RawValue> = serde_json::from_str(&body)?;
        let index = serde_json::value::to_raw_value(&counts)?;
        root.insert(INDEX.to_owned(), &index);
        Ok(Self {
            body: serde_json::to_string(&root)?,
            pages,
        })
    }

    pub fn write(&self, conn: &Connection, slot: &str) -> Result<(), StoreError> {
        let mut old = conn
            .prepare("SELECT path,page FROM archive_history WHERE slot_id=?1")?
            .query_map([slot], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, usize>(1)?))
            })?
            .collect::<Result<BTreeSet<_>, _>>()?;
        let mut put = conn.prepare("INSERT INTO archive_history(slot_id,path,page,payload) VALUES (?1,?2,?3,?4) ON CONFLICT(slot_id,path,page) DO UPDATE SET payload=excluded.payload WHERE payload<>excluded.payload")?;
        for (path, page, payload) in &self.pages {
            old.remove(&(path.clone(), *page));
            put.execute(params![slot, path, page, payload])?;
        }
        for (path, page) in old {
            conn.execute(
                "DELETE FROM archive_history WHERE slot_id=?1 AND path=?2 AND page=?3",
                params![slot, path, page],
            )?;
        }
        Ok(())
    }
}

// 按存档的业务字段定位数组，借用原始 JSON，避免把数百 MB 的整档展开成 Value 树。
// 读写共用遍历路径，数字保持原始十进制表示。只处理需要分离的分支。
fn layout(
    json: &str,
    mut visit: impl FnMut(&str, &RawValue) -> Result<Option<String>, StoreError>,
) -> Result<String, StoreError> {
    let root: BTreeMap<String, &RawValue> = serde_json::from_str(json)?;
    let mut result = String::with_capacity(json.len());
    result.push('{');
    for (key, raw) in root {
        if key == INDEX {
            continue;
        }
        if result.len() > 1 {
            result.push(',');
        }
        result.push_str(&serde_json::to_string(&key)?);
        result.push(':');
        if matches!(
            key.as_str(),
            "snapshot"
                | "retained_market_days"
                | "personal_trade_confirmations"
                | "information_states"
                | "retail_experience"
                | "belief_books"
                | "company_state"
                | "plans"
        ) {
            walk(raw, &format!("/{key}"), &key, &mut result, &mut visit)?;
        } else {
            result.push_str(raw.get());
        }
    }
    result.push('}');
    Ok(result)
}

fn walk(
    raw: &RawValue,
    path: &str,
    field: &str,
    out: &mut String,
    visit: &mut impl FnMut(&str, &RawValue) -> Result<Option<String>, StoreError>,
) -> Result<(), StoreError> {
    if raw.get().starts_with('[')
        && matches!(
            field,
            "daily_candles"
                | "personal_trade_confirmations"
                | "retained_market_days"
                | "companies"
                | "plans"
                | "failure_events"
                | "exit_records"
                | "applied_experience_orders"
                | "batches"
                | "versions"
        )
    {
        if let Some(replacement) = visit(path, raw)? {
            out.push_str(&replacement);
        } else {
            out.push_str(raw.get());
        }
    } else if raw.get().starts_with('{') {
        let map: BTreeMap<String, &RawValue> = serde_json::from_str(raw.get())?;
        out.push('{');
        for (i, (key, child)) in map.into_iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str(&serde_json::to_string(&key)?);
            out.push(':');
            let descend = match field {
                "snapshot" => key == "daily_candles",
                "feedback" => matches!(key.as_str(), "failure_events" | "exit_records"),
                "experience" => key == "feedback",
                _ if path.starts_with("/retail_experience/") => key == "feedback",
                "entries" => true,
                _ if path.starts_with("/belief_books/") => matches!(
                    key.as_str(),
                    "entries" | "experience" | "applied_experience_orders"
                ),
                _ => true,
            };
            if !descend {
                out.push_str(child.get());
                continue;
            }
            let next = if matches!(
                field,
                "daily_candles" | "personal_trade_confirmations" | "companies"
            ) && child.get().starts_with('[')
            {
                field
            } else {
                &key
            };
            let escaped = key.replace('~', "~0").replace('/', "~1");
            walk(child, &format!("{path}/{escaped}"), next, out, visit)?;
        }
        out.push('}');
    } else if raw.get().starts_with('[') && path.starts_with("/company_state/") {
        let rows: Vec<&RawValue> = serde_json::from_str(raw.get())?;
        out.push('[');
        for (i, child) in rows.into_iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            walk(child, &format!("{path}/{i}"), field, out, visit)?;
        }
        out.push(']');
    } else {
        out.push_str(raw.get());
    }
    Ok(())
}

pub(super) fn restore(
    conn: &Connection,
    slot: &str,
    payload: &str,
) -> Result<engine::SaveSlot, StoreError> {
    let root: BTreeMap<String, &RawValue> = serde_json::from_str(payload)?;
    let Some(index) = root.get(INDEX) else {
        return super::decode_day_end(payload);
    };
    let mut counts: BTreeMap<String, usize> = serde_json::from_str(index.get())?;
    let mut query = conn.prepare(
        "SELECT page,payload FROM archive_history WHERE slot_id=?1 AND path=?2 ORDER BY page",
    )?;
    let json = layout(payload, |path, raw| {
        let Some(count) = counts.remove(path) else {
            return Ok(None);
        };
        let invalid = || StoreError::Invalid(format!("存档 {slot} 历史页缺失或错位：{path}"));
        if raw.get() != "[]" {
            return Err(invalid());
        }
        let mut pages = query.query(params![slot, path])?;
        let mut rows = String::from("[");
        for page in 0..count.div_ceil(PAGE_ROWS) {
            let row = pages.next()?.ok_or_else(invalid)?;
            let chunk: String = row.get(1)?;
            let data: Vec<&RawValue> = serde_json::from_str(&chunk)?;
            if row.get::<_, usize>(0)? != page
                || data.len() != (count - page * PAGE_ROWS).min(PAGE_ROWS)
            {
                return Err(invalid());
            }
            if page > 0 {
                rows.push(',');
            }
            let inner = chunk
                .trim()
                .strip_prefix('[')
                .and_then(|value| value.strip_suffix(']'))
                .ok_or_else(invalid)?;
            rows.push_str(inner);
        }
        if pages.next()?.is_some() {
            return Err(invalid());
        }
        rows.push(']');
        Ok(Some(rows))
    })?;
    if !counts.is_empty() {
        return Err(StoreError::Invalid(format!(
            "存档 {slot} 的历史索引与正文不一致"
        )));
    }
    super::decode_day_end(&json)
}
