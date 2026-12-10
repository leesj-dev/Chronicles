//! Recover VS Code chat requests missing from the pinned tokscale parser.

use crate::report::{self, Message, Report};
use serde::de::{DeserializeSeed, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashSet},
    fs::{self, File},
    io::{self, BufRead, BufReader, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        OnceLock,
    },
    time::UNIX_EPOCH,
};
use tokscale_core::{pricing::PricingService, ClientId, TokenBreakdown, UnifiedMessage};

pub async fn scan(
    options: &report::Options,
    home: Option<String>,
    exclude: Option<&str>,
) -> Result<Report, String> {
    let report = report::scan(options).await?;
    let client = ClientId::Copilot.as_str();
    let contains_copilot = |list: &str| list.split(',').any(|id| id.trim() == client);
    if !options.clients.as_deref().is_none_or(contains_copilot)
        || exclude.is_some_and(contains_copilot)
    {
        return Ok(report);
    }

    let home = tokscale_core::get_home_dir_string(&home)?;
    let (mut report, mut recovered) = tokio::task::spawn_blocking(move || {
        let recovered = recover(&report, Path::new(&home));
        (report, recovered)
    })
    .await
    .map_err(|error| error.to_string())?;

    if recovered.iter().any(has_tokens) {
        let pricing = match &options.pricing {
            Some(pricing) => Some(pricing.clone()),
            None => load_pricing().await,
        };
        for message in recovered.iter_mut().filter(|message| has_tokens(message)) {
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
                    output: message.output,
                    ..Default::default()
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
    Ok(report)
}

fn has_tokens(message: &Message) -> bool {
    message.input > 0 || message.output > 0
}

// Match tokscale-core's local pricing policy. report::scan sets offline mode
// before either scan uses the shared pricing service.
pub(crate) async fn load_pricing() -> Option<std::sync::Arc<PricingService>> {
    if !tokscale_core::network::is_offline() && crate::collector::cached_prices_only() {
        return PricingService::load_cached_any_age().map(std::sync::Arc::new);
    }
    PricingService::get_or_init()
        .await
        .ok()
        .or_else(|| PricingService::load_cached_any_age().map(std::sync::Arc::new))
}

fn recover(report: &Report, home: &Path) -> Vec<Message> {
    let client = ClientId::Copilot.as_str();
    let mut seen: HashSet<_> = report
        .messages
        .iter()
        .filter_map(|message| message.dedup.clone())
        .collect();
    // tokscale also suppresses VS Code observations already seen in another
    // Copilot source (for example, the OTel exporter).
    let existing: HashSet<_> = report
        .messages
        .iter()
        .filter(|message| message.client == client)
        .map(|message| (message.session.as_str(), message.timestamp))
        .collect();
    let mut recovered = Vec::new();
    let files = session_files(home);
    let cache = tokscale_core::paths::get_cache_dir().join(CACHE_FILE);
    for (path, requests) in files.iter().zip(cached_requests(&files, &cache)) {
        let Some(session) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        recovered.extend(
            requests
                .iter()
                .filter_map(|request| recover_request(request, session, &existing, &mut seen)),
        );
    }
    recovered
}

fn entries(path: &Path) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(path)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
}

fn session_files(home: &Path) -> Vec<PathBuf> {
    // Same Code/User roots as tokscale's local report (use_env_roots=false).
    let mut files = Vec::new();
    let mut seen = HashSet::new();
    for empty_window in [false, true] {
        for root in [
            "Library/Application Support/Code/User",
            ".config/Code/User",
            "AppData/Roaming/Code/User",
        ] {
            let root = home.join(root);
            let directories: Vec<_> = if empty_window {
                vec![root.join("globalStorage/emptyWindowChatSessions")]
            } else {
                entries(&root.join("workspaceStorage"))
                    .map(|workspace| workspace.join("chatSessions"))
                    .collect()
            };
            for path in directories.iter().flat_map(|dir| entries(dir)) {
                if !matches!(
                    path.extension().and_then(|ext| ext.to_str()),
                    Some("json" | "jsonl")
                ) || !path.is_file()
                {
                    continue;
                }
                let canonical = path.canonicalize().unwrap_or_else(|_| path.clone());
                if seen.insert(canonical) {
                    let modified = path.metadata().and_then(|metadata| metadata.modified());
                    files.push((empty_window, Reverse(modified.unwrap_or(UNIX_EPOCH)), path));
                }
            }
        }
    }
    // Within a session, workspace copies win, newest first. The original
    // empty-window file can still contribute requests missing from the copy.
    files.sort_unstable();
    files.into_iter().map(|(_, _, path)| path).collect()
}

/// Rename when the fields kept from a session file change.
const CACHE_FILE: &str = "copilot-requests-v1.json";

/// What a session file held when it was last read.
#[derive(Serialize, Deserialize)]
struct Parsed {
    size: u64,
    /// Modification time, nanoseconds since 1970.
    modified: u128,
    requests: Vec<Value>,
}

type Cache = BTreeMap<PathBuf, Parsed>;

fn fingerprint(path: &Path) -> Option<(u64, u128)> {
    let metadata = path.metadata().ok()?;
    let modified = metadata.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some((metadata.len(), modified.as_nanos()))
}

/// The requests of each file, in order. Only files that changed since the
/// cache was written are read.
fn cached_requests(files: &[PathBuf], cache: &Path) -> Vec<Vec<Value>> {
    let mut known: Cache = fs::read(cache)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let known_files = known.len();
    // The fingerprint precedes the read, so a write during it is seen next time.
    let current: Vec<_> = files.iter().map(|path| fingerprint(path)).collect();
    let mut reused: Vec<Option<Parsed>> = files
        .iter()
        .zip(&current)
        .map(|(path, current)| {
            known
                .remove(path)
                .filter(|parsed| *current == Some((parsed.size, parsed.modified)))
        })
        .collect();
    let changed: Vec<_> = files
        .iter()
        .zip(&reused)
        .filter(|(_, parsed)| parsed.is_none())
        .map(|(path, _)| path.as_path())
        .collect();
    let mut dirty = !known.is_empty();
    let mut read = read_all(&changed).into_iter();
    let mut next = Cache::new();
    let mut result = Vec::with_capacity(files.len());
    for ((path, current), reused) in files.iter().zip(current).zip(&mut reused) {
        let (requests, keep) = match reused.take() {
            Some(parsed) => (parsed.requests, true),
            None => match read.next().expect("one result per changed file") {
                Ok(requests) => {
                    dirty |= current.is_some();
                    (requests, true)
                }
                // A failed read is retried next time.
                Err(_) => (Vec::new(), false),
            },
        };
        if let Some((size, modified)) = current.filter(|_| keep) {
            next.insert(
                path.clone(),
                Parsed {
                    size,
                    modified,
                    requests: requests.clone(),
                },
            );
        }
        result.push(requests);
    }
    if dirty || next.len() < known_files {
        // Without the cache the next call only reads the files again.
        let _ = save(cache, &next);
    }
    result
}

fn save(path: &Path, cache: &Cache) -> io::Result<()> {
    let directory = path.parent().expect("cache path has a parent");
    fs::create_dir_all(directory)?;
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    temporary.write_all(&serde_json::to_vec(cache)?)?;
    temporary.persist(path)?;
    Ok(())
}

/// Chat snapshots reach hundreds of megabytes and each worker holds one in
/// memory, so this stays below the core count of larger machines.
const MAX_READERS: usize = 4;

/// Reads the files in parallel and returns their results in the same order.
fn read_all(files: &[&Path]) -> Vec<io::Result<Vec<Value>>> {
    let workers = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(MAX_READERS);
    let next = AtomicUsize::new(0);
    let slots: Vec<OnceLock<_>> = files.iter().map(|_| OnceLock::new()).collect();
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                let Some(path) = files.get(index) else {
                    break;
                };
                // Each index is claimed by one worker, so the slot is empty.
                let _ = slots[index].set(read_requests(path));
            });
        }
    });
    slots
        .into_iter()
        .map(|slot| slot.into_inner().expect("every file was read"))
        .collect()
}

fn read_requests(path: &Path) -> io::Result<Vec<Value>> {
    if path
        .extension()
        .is_some_and(|extension| extension == "json")
    {
        let Ok(mut snapshot) = parse_snapshot(&fs::read(path)?) else {
            return Ok(Vec::new());
        };
        return Ok(snapshot
            .get_mut("requests")
            .map(take_requests)
            .unwrap_or_default());
    }

    let reader = BufReader::new(File::open(path)?);
    let mut requests = Vec::new();
    for line in reader.split(b'\n') {
        let Ok(mut record) = serde_json::from_str::<Value>(&String::from_utf8_lossy(&line?)) else {
            // A journal may have a partially written final line.
            continue;
        };
        if record["kind"].as_u64() == Some(0) {
            if let Some(snapshot) = record.get_mut("v").filter(|value| value.is_object()) {
                requests = snapshot
                    .get_mut("requests")
                    .map(take_requests)
                    .unwrap_or_default();
            }
            continue;
        }
        let value = record.get_mut("v").map(Value::take);
        let (Some(mut value), Some(path)) = (value, record["k"].as_array()) else {
            continue;
        };
        match (record["kind"].as_u64(), path.as_slice()) {
            (Some(1), [root]) if root == "requests" => requests = take_requests(&mut value),
            (Some(2), [root]) if root == "requests" => requests.extend(take_requests(&mut value)),
            (Some(1), [root, index, fields @ ..]) if root == "requests" => {
                let index = index.as_u64().and_then(|index| usize::try_from(index).ok());
                if let Some(request) = index.and_then(|index| requests.get_mut(index)) {
                    update_request(request, fields, value);
                }
            }
            _ => {}
        }
    }
    Ok(requests)
}

/// The parts of a snapshot worth building. Everything else, mostly chat text,
/// is skipped while parsing instead of being allocated and dropped afterwards.
#[derive(Clone, Copy)]
enum Shape {
    Snapshot,
    Requests,
    Request,
    Result,
    Metadata,
    Usage,
}

enum Field {
    Whole,
    Part(Shape),
    /// Only the key matters.
    Presence,
    Skip,
}

impl Shape {
    fn field(self, key: &str) -> Field {
        let keep = |retain: bool| if retain { Field::Whole } else { Field::Skip };
        match self {
            Shape::Snapshot if key == "requests" => Field::Part(Shape::Requests),
            Shape::Snapshot | Shape::Requests => Field::Skip,
            Shape::Request if key == "result" => Field::Part(Shape::Result),
            Shape::Request => keep(request_field(key)),
            Shape::Result if key == "metadata" => Field::Part(Shape::Metadata),
            Shape::Result if key == "usage" => Field::Part(Shape::Usage),
            Shape::Result => Field::Presence,
            Shape::Metadata => keep(metadata_field(key)),
            Shape::Usage => keep(token_field(key)),
        }
    }
}

fn parse_snapshot(bytes: &[u8]) -> serde_json::Result<Value> {
    let mut deserializer = serde_json::Deserializer::from_slice(bytes);
    let snapshot = Shape::Snapshot.deserialize(&mut deserializer)?;
    deserializer.end()?;
    Ok(snapshot)
}

impl<'de> DeserializeSeed<'de> for Shape {
    type Value = Value;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Value, D::Error> {
        deserializer.deserialize_any(self)
    }
}

// A value that is not the expected object or list holds nothing recovery
// reads, so it becomes null.
impl<'de> Visitor<'de> for Shape {
    type Value = Value;

    fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        formatter.write_str("a JSON value")
    }

    fn visit_bool<E>(self, _: bool) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_i64<E>(self, _: i64) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_u64<E>(self, _: u64) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_f64<E>(self, _: f64) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_str<E>(self, _: &str) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> Result<Value, A::Error> {
        if matches!(self, Shape::Requests) {
            let mut requests = Vec::new();
            while let Some(request) = sequence.next_element_seed(Shape::Request)? {
                requests.push(request);
            }
            return Ok(Value::Array(requests));
        }
        while sequence.next_element::<IgnoredAny>()?.is_some() {}
        Ok(Value::Null)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut object = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            let value = match self.field(&key) {
                Field::Whole => map.next_value()?,
                Field::Part(shape) => map.next_value_seed(shape)?,
                Field::Presence => {
                    map.next_value::<IgnoredAny>()?;
                    Value::Null
                }
                Field::Skip => {
                    map.next_value::<IgnoredAny>()?;
                    continue;
                }
            };
            object.insert(key, value);
        }
        if matches!(self, Shape::Requests) {
            return Ok(Value::Null);
        }
        Ok(Value::Object(object))
    }
}

fn take_requests(value: &mut Value) -> Vec<Value> {
    if let Value::Array(mut requests) = value.take() {
        requests.iter_mut().for_each(project_request);
        requests
    } else {
        Vec::new()
    }
}

fn token_field(field: &str) -> bool {
    matches!(field, "promptTokens" | "completionTokens")
}

fn metadata_field(field: &str) -> bool {
    matches!(
        field,
        "agentId" | "resolvedModel" | "promptTokens" | "outputTokens"
    )
}

fn request_field(field: &str) -> bool {
    matches!(field, "timestamp" | "modelId" | "result") || token_field(field)
}

// Retain only fields needed for counts, model and cost. Keep the keys of
// other result fields so their presence still distinguishes a nonempty result.
fn project_request(request: &mut Value) {
    let Some(fields) = request.as_object_mut() else {
        *request = Value::Null;
        return;
    };
    fields.retain(|key, _| request_field(key));
    if let Some(result) = fields.get_mut("result").and_then(Value::as_object_mut) {
        for (key, value) in result.iter_mut() {
            let retain = match key.as_str() {
                "metadata" => metadata_field,
                "usage" => token_field,
                _ => {
                    *value = Value::Null;
                    continue;
                }
            };
            if let Some(fields) = value.as_object_mut() {
                fields.retain(|key, _| retain(key));
            }
        }
    }
}

fn update_request(request: &mut Value, fields: &[Value], value: Value) {
    let (fields, value) = match fields {
        [] => (fields, value),
        [field] if field.as_str().is_some_and(request_field) => (fields, value),
        [field, key] if field == "timestamp" && key == "start" => (fields, value),
        [field, key] if field == "result" && key.is_string() => (fields, value),
        [field, section, key]
            if field == "result"
                && ((section == "metadata" && key.as_str().is_some_and(metadata_field))
                    || (section == "usage" && key.as_str().is_some_and(token_field))) =>
        {
            (fields, value)
        }
        // A write within discarded metadata still establishes a result.
        [field, section, ..] if field == "result" && section.is_string() => {
            let section = section.as_str().unwrap();
            if request["result"].get(section).is_some() {
                return;
            }
            (&fields[..2], Value::Null)
        }
        _ => return,
    };
    let mut target = &mut *request;
    for key in fields {
        if !target.is_object() {
            *target = Value::Object(Default::default());
        }
        target = target
            .as_object_mut()
            .unwrap()
            .entry(key.as_str().unwrap())
            .or_insert(Value::Null);
    }
    *target = value;
    project_request(request);
}

fn recover_request(
    request: &Value,
    session: &str,
    existing: &HashSet<(&str, i64)>,
    seen: &mut HashSet<String>,
) -> Option<Message> {
    let result = &request["result"];
    if result.as_object().is_none_or(|fields| fields.is_empty()) {
        return None;
    }
    let metadata = &result["metadata"];
    if let Some(agent) = metadata.get("agentId").filter(|agent| !agent.is_null()) {
        if !agent
            .as_str()
            .is_some_and(|id| id.starts_with("github.copilot"))
        {
            return None;
        }
    }
    let timestamp = request["timestamp"]
        .as_i64()
        .or_else(|| request["timestamp"]["start"].as_i64())?;
    if timestamp <= 0 || existing.contains(&(session, timestamp)) {
        return None;
    }
    let dedup = format!("copilot-vscode:{session}:{timestamp}");
    if !seen.insert(dedup.clone()) {
        return None;
    }

    let model = metadata["resolvedModel"]
        .as_str()
        .map(str::trim)
        .filter(|model| !model.is_empty())
        .or_else(|| {
            let model = request["modelId"].as_str()?.trim();
            (!model.is_empty()).then(|| {
                model
                    .strip_prefix("copilot/")
                    .or_else(|| model.strip_prefix("github.copilot-chat/"))
                    .unwrap_or(model)
            })
        })
        .unwrap_or("auto");
    let tokens = |field: &str, metadata_field: &str| {
        request[field]
            .as_i64()
            .or_else(|| metadata[metadata_field].as_i64())
            .filter(|count| *count > 0)
            .or_else(|| result["usage"][field].as_i64())
            .unwrap_or(0)
            .max(0)
    };
    Some(Message {
        client: ClientId::Copilot.as_str().into(),
        model: model.into(),
        provider: provider_hint(model).into(),
        session: session.into(),
        dedup: Some(dedup),
        timestamp,
        input: tokens("promptTokens", "promptTokens"),
        output: tokens("completionTokens", "outputTokens"),
        cache_read: 0,
        cache_write: 0,
        cache_write_1h: 0,
        reasoning: 0,
        messages: 1,
        cost: None,
        cost_source: "unpriced",
    })
}

// Mirror tokscale's private provider inference so price lookup gets the
// same upstream hint as a VS Code request emitted by its native parser.
fn provider_hint(model: &str) -> &'static str {
    provider_hint_or(model, "github-copilot")
}

pub(crate) fn provider_hint_or(model: &str, fallback: &'static str) -> &'static str {
    let model = model.to_lowercase();
    let model = model.trim_start_matches("ollama/");
    let contains = |families: &[&str]| families.iter().any(|family| model.contains(family));
    let delimited = |families: &[&str], allow_version: bool| {
        families.iter().any(|family| {
            model.match_indices(family).any(|(start, matched)| {
                let end = start + matched.len();
                model[..start]
                    .chars()
                    .next_back()
                    .is_none_or(|ch| !ch.is_alphanumeric())
                    && model[end..].chars().next().is_none_or(|ch| {
                        !ch.is_alphanumeric() || (allow_version && ch.is_ascii_digit())
                    })
            })
        })
    };
    let providers = [
        (
            "anthropic",
            contains(&["claude", "anthropic"])
                || delimited(&["opus", "sonnet", "haiku", "fable"], true),
        ),
        (
            "openai",
            contains(&["gpt", "openai"]) || delimited(&["o1", "o3", "o4"], false),
        ),
        ("google", contains(&["gemini", "google"])),
        ("xai", contains(&["grok"])),
        (
            "deepseek",
            contains(&["deepseek"]) || delimited(&["dfmodel", "df_model", "df-model"], false),
        ),
        ("minimax", contains(&["minimax"])),
        (
            "mistral",
            contains(&["mistral", "mixtral", "codestral", "devstral"]),
        ),
        (
            "meta",
            contains(&["llama"]) || delimited(&["meta", "muse-spark"], true),
        ),
        (
            "qwen",
            contains(&["qwen"])
                || delimited(&["qmodel"], true)
                || delimited(
                    &[
                        "qmodelpreview",
                        "qmodellatest",
                        "qmodel38max",
                        "qfmodel",
                        "qf_model",
                        "qf-model",
                    ],
                    false,
                )
                || (model.starts_with("qmodel_") || model.starts_with("qmodel-")),
        ),
        ("sakana", contains(&["fugu"])),
        (
            "moonshotai",
            delimited(&["kimi"], true) || delimited(&["k2", "k3"], false),
        ),
        ("xiaomi", delimited(&["mimo"], true)),
        (
            "zai",
            delimited(&["glm"], true) || delimited(&["gfmodel", "gf_model", "gf-model"], false),
        ),
    ];
    providers
        .into_iter()
        .find_map(|(provider, matched)| matched.then_some(provider))
        .unwrap_or(fallback)
}
