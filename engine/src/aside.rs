//! Recover Aside sessions stored in `bayside.sqlite` that the pinned tokscale parser skips.

use crate::{
    copilot, events,
    report::{self, Message, Report},
};
use rusqlite::{Connection, OpenFlags};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use tokscale_core::{ClientId, TokenBreakdown, UnifiedMessage};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Envelope {
    message: Option<Record>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    role: String,
    timestamp: Option<Value>,
    model: Option<String>,
    provider: Option<String>,
    response_id: Option<String>,
    usage: Option<Usage>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct Usage {
    input: Option<i64>,
    output: Option<i64>,
    cache_read: Option<i64>,
    cache_write: Option<i64>,
    cache_write_1h: Option<i64>,
    reasoning: Option<i64>,
    cost: Option<Cost>,
}

#[derive(Deserialize)]
struct Cost {
    total: Option<f64>,
}

pub async fn recover_into(
    report: &mut Report,
    options: &report::Options,
    home: Option<&str>,
    exclude: Option<&str>,
) -> Result<(), String> {
    let client = ClientId::Aside.as_str();
    let contains_aside = |list: &str| list.split(',').any(|id| id.trim() == client);
    if !options.clients.as_deref().is_none_or(contains_aside) || exclude.is_some_and(contains_aside)
    {
        return Ok(());
    }

    let home = tokscale_core::get_home_dir_string(&home.map(str::to_owned))?;
    let existing_dedup: HashSet<String> = report
        .messages
        .iter()
        .filter_map(|message| message.dedup.clone())
        .collect();
    let mut recovered =
        tokio::task::spawn_blocking(move || recover(Path::new(&home), existing_dedup))
            .await
            .map_err(|error| error.to_string())?;

    if recovered.iter().any(|message| message.cost.is_none()) {
        let pricing = match &options.pricing {
            Some(pricing) => Some(pricing.clone()),
            None => copilot::load_pricing().await,
        };
        for message in recovered
            .iter_mut()
            .filter(|message| message.cost.is_none())
        {
            let Some(pricing) = pricing.as_ref() else {
                tokscale_core::pricing::warn_incomplete_pricing();
                break;
            };
            let usage = UnifiedMessage::new(
                &message.client,
                &message.model,
                &message.provider,
                &message.session,
                message.timestamp,
                TokenBreakdown {
                    input: message.input,
                    output: message.output.saturating_sub(message.reasoning),
                    cache_read: message.cache_read,
                    cache_write: message.cache_write,
                    cache_write_1h: message.cache_write_1h,
                    reasoning: message.reasoning,
                },
                0.0,
            );
            let estimate = pricing.estimate_message(&usage);
            if estimate.coverage {
                message.cost = Some(estimate.cost);
                message.cost_source = "estimated";
            } else if estimate.selected.is_some() {
                message.cost = Some(estimate.cost);
                message.cost_source = "partial";
            }
        }
    }

    report.messages.append(&mut recovered);
    Ok(())
}

fn route_provider_vendor(raw: &str) -> Option<Option<&'static str>> {
    match raw.to_ascii_lowercase().as_str() {
        "claude-code" => Some(Some("anthropic")),
        "ai-gateway" | "aside" | "unknown" => Some(None),
        _ => None,
    }
}

fn database_paths(home: &Path) -> Vec<(String, PathBuf)> {
    let users_dir = home.join(".aside/u");
    let Ok(entries) = fs::read_dir(&users_dir) else {
        return Vec::new();
    };
    let mut paths: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let account = entry.file_name().into_string().ok()?;
            let db = entry.path().join("bayside.sqlite");
            db.is_file().then_some((account, db))
        })
        .collect();
    paths.sort_by(|a, b| a.0.cmp(&b.0));
    paths
}

fn recover(home: &Path, mut seen: HashSet<String>) -> Vec<Message> {
    let mut recovered = Vec::new();
    for (account, db_path) in database_paths(home) {
        recovered.extend(parse_bayside_db(&account, &db_path, &mut seen));
    }
    recovered
}

fn parse_bayside_db(account: &str, db_path: &Path, seen: &mut HashSet<String>) -> Vec<Message> {
    let Ok(conn) = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) else {
        return Vec::new();
    };
    let _ = conn.busy_timeout(Duration::from_secs(2));
    let Ok(mut stmt) = conn.prepare(
        "SELECT session, at, body FROM bayside_events WHERE kind = 'message' ORDER BY session, seq",
    ) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, String>(2)?,
        ))
    }) else {
        return Vec::new();
    };

    let client = ClientId::Aside.as_str();
    let mut messages = Vec::new();
    for row in rows.flatten() {
        let (session, at, body) = row;
        if let Some(message) = parse_event(client, account, &session, at, &body, seen) {
            messages.push(message);
        }
    }
    messages
}

fn parse_event(
    client: &str,
    account: &str,
    session: &str,
    fallback_timestamp: i64,
    body: &str,
    seen: &mut HashSet<String>,
) -> Option<Message> {
    let record = serde_json::from_str::<Envelope>(body)
        .ok()
        .and_then(|envelope| envelope.message)
        .or_else(|| serde_json::from_str::<Record>(body).ok())?;
    if record.role != "assistant" {
        return None;
    }
    let usage = record.usage?;
    let input = usage.input.unwrap_or(0).max(0);
    let output = usage.output.unwrap_or(0).max(0);
    // Aside output includes reasoning; clamp to preserve the invariant.
    let reasoning = usage.reasoning.unwrap_or(0).clamp(0, output);
    let cache_read = usage.cache_read.unwrap_or(0).max(0);
    let cache_write = usage.cache_write.unwrap_or(0).max(0);
    let cache_write_1h = usage.cache_write_1h.unwrap_or(0).clamp(0, cache_write);
    let total_tokens = input
        .saturating_add(output)
        .saturating_add(cache_read)
        .saturating_add(cache_write);
    let cost = usage
        .cost
        .and_then(|cost| cost.total)
        .filter(|cost| cost.is_finite() && *cost > 0.0);
    if total_tokens == 0 && cost.is_none() {
        return None;
    }

    let model = record
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("unknown");
    let provider = record
        .provider
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or(Some(None), |raw| {
            route_provider_vendor(raw).or(Some(Some(raw)))
        })
        .flatten()
        .unwrap_or_else(|| copilot::provider_hint_or(model, "unknown"));
    let dedup = record
        .response_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(|id| format!("aside:response:{}:{provider}:{id}", provider.len()));
    if let Some(key) = dedup.as_ref() {
        if !seen.insert(key.clone()) {
            return None;
        }
    }

    let timestamp = record
        .timestamp
        .as_ref()
        .and_then(|value| events::timestamp(value, true))
        .map(|instant| instant.timestamp_millis())
        .unwrap_or(fallback_timestamp);
    let session = session.trim();
    let session_id = if session.is_empty() {
        format!("{account}/unknown")
    } else {
        format!("{account}/{session}")
    };

    Some(Message {
        client: client.to_owned(),
        model: model.to_owned(),
        provider: provider.to_owned(),
        session: session_id,
        dedup,
        timestamp,
        input,
        output,
        cache_read,
        cache_write,
        cache_write_1h,
        reasoning,
        messages: 1,
        cost,
        cost_source: if cost.is_some() {
            "reported"
        } else {
            "unpriced"
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn create_db(dir: &Path, account: &str) -> Connection {
        let account_dir = dir.join(".aside/u").join(account);
        fs::create_dir_all(&account_dir).unwrap();
        let conn = Connection::open(account_dir.join("bayside.sqlite")).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE bayside_events (
               session TEXT NOT NULL,
               seq INTEGER NOT NULL,
               epoch INTEGER NOT NULL,
               at INTEGER NOT NULL,
               kind TEXT NOT NULL,
               body TEXT NOT NULL,
               PRIMARY KEY (session, seq)
             ) WITHOUT ROWID;",
        )
        .unwrap();
        conn
    }

    #[test]
    fn recovers_migrated_messages_and_deduplicates_against_jsonl() {
        let home = tempfile::tempdir().unwrap();
        let conn = create_db(home.path(), "0");

        let insert = |session: &str, seq: i64, at: i64, kind: &str, body: Value| {
            conn.execute(
                "INSERT INTO bayside_events (session, seq, epoch, at, kind, body)
                 VALUES (?1, ?2, 1, ?3, ?4, ?5)",
                rusqlite::params![session, seq, at, kind, body.to_string()],
            )
            .unwrap();
        };

        // Assistant message with reported cost and reasoning
        insert(
            "sessA",
            1,
            1_795_671_565_583,
            "message",
            json!({
                "kind": "message",
                "turnId": "t1",
                "message": {
                    "role": "assistant",
                    "model": "gpt-6.1-terra",
                    "provider": "openai-codex",
                    "responseId": "resp_1",
                    "timestamp": 1_795_671_565_583_i64,
                    "usage": {
                        "input": 12640,
                        "output": 86,
                        "cacheRead": 500,
                        "cacheWrite": 100,
                        "cacheWrite1h": 40,
                        "reasoning": 10,
                        "cost": { "total": 0.01307 }
                    }
                }
            }),
        );
        // Duplicate of a responseId already parsed from messages.jsonl
        insert(
            "sessA",
            2,
            1_795_671_566_000,
            "message",
            json!({
                "message": {
                    "role": "assistant",
                    "model": "gpt-6-luna",
                    "provider": "openai-codex",
                    "responseId": "resp_existing",
                    "timestamp": 1_795_671_566_000_i64,
                    "usage": { "input": 100, "output": 20, "cost": { "total": 0.001 } }
                }
            }),
        );
        // Route provider normalization + zero cost + ISO timestamp
        insert(
            "sessB",
            1,
            1_795_671_570_000,
            "message",
            json!({
                "message": {
                    "role": "assistant",
                    "model": "claude-sonnet-4",
                    "provider": "claude-code",
                    "responseId": "resp_2",
                    "timestamp": "2026-11-26T00:00:00Z",
                    "usage": { "input": 200, "output": 50 }
                }
            }),
        );
        // Zero-token cancelled message (should be skipped)
        insert(
            "sessB",
            2,
            1_795_671_571_000,
            "message",
            json!({
                "message": {
                    "role": "assistant",
                    "model": "gpt-6.1-sol",
                    "provider": "openai-codex",
                    "usage": { "input": 0, "output": 0, "cost": { "total": 0 } }
                }
            }),
        );
        // Tool result and non-message events (should be skipped)
        insert(
            "sessB",
            3,
            1_795_671_572_000,
            "message",
            json!({ "message": { "role": "toolResult", "usage": { "input": 999 } } }),
        );
        insert(
            "sessB",
            4,
            1_795_671_573_000,
            "turnEnd",
            json!({ "message": { "role": "assistant", "usage": { "input": 999 } } }),
        );

        let existing = HashSet::from(["aside:response:12:openai-codex:resp_existing".to_owned()]);
        let messages = recover(home.path(), existing);
        assert_eq!(messages.len(), 2);

        let first = &messages[0];
        assert_eq!(first.client, "aside");
        assert_eq!(first.model, "gpt-6.1-terra");
        assert_eq!(first.provider, "openai-codex");
        assert_eq!(first.session, "0/sessA");
        assert_eq!(
            first.dedup.as_deref(),
            Some("aside:response:12:openai-codex:resp_1")
        );
        assert_eq!(first.input, 12640);
        assert_eq!(first.output, 86);
        assert_eq!(first.reasoning, 10);
        assert_eq!(first.cache_read, 500);
        assert_eq!(first.cache_write, 100);
        assert_eq!(first.cache_write_1h, 40);
        assert_eq!(first.cost, Some(0.01307));
        assert_eq!(first.cost_source, "reported");

        let second = &messages[1];
        assert_eq!(second.model, "claude-sonnet-4");
        assert_eq!(second.provider, "anthropic");
        assert_eq!(second.session, "0/sessB");
        assert_eq!(second.cost, None);
        assert_eq!(second.cost_source, "unpriced");
    }
}
