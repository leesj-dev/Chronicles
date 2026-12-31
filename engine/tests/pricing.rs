use chronicles::{copilot, report};
use std::{fs, sync::Arc};
use usage_core::tokscale_core::pricing::PricingService;

/// A running server swaps its price list between scans, so records the source
/// cache already holds must be priced again. This is the only test in this file
/// because it sets process-wide environment variables.
#[test]
fn a_new_price_list_reprices_cached_records() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("engine");
    let claude = root.path().join(".claude/projects/project");
    let chats = root
        .path()
        .join(".config/Code/User/globalStorage/emptyWindowChatSessions");
    for directory in [&config, &claude, &chats] {
        fs::create_dir_all(directory).unwrap();
    }
    fs::write(
        claude.join("session.jsonl"),
        r#"{"type":"assistant","sessionId":"session","timestamp":"2026-03-09T00:00:00.000Z","requestId":"r1","message":{"id":"m1","model":"fixture-model","usage":{"input_tokens":1000000,"output_tokens":0}}}
"#,
    )
    .unwrap();
    fs::write(
        chats.join("chat.json"),
        r#"{"requests":[{"timestamp":1773000000000,"modelId":"copilot/fixture-model","promptTokens":1000000,"result":{"metadata":{}}}]}"#,
    )
    .unwrap();
    std::env::set_var("HOME", root.path());
    std::env::set_var("TOKSCALE_CONFIG_DIR", &config);
    let price_list = |dollars: u32| {
        fs::write(
            config.join("custom-pricing.json"),
            format!(
                r#"{{"models":{{"fixture-model":{{"input_cost_per_million_tokens":{dollars},"output_cost_per_million_tokens":{dollars}}}}}}}"#
            ),
        )
        .unwrap();
        Arc::new(PricingService::load_cached_any_age().expect("custom pricing"))
    };

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let costs = |prices| {
        let mut options = report::Options::collect(true);
        options.clients = Some("claude,copilot".into());
        options.pricing = Some(prices);
        let report = runtime
            .block_on(copilot::scan(&options, None, None, "test"))
            .unwrap();
        let report = serde_json::to_value(report).unwrap();
        let mut costs: Vec<_> = report["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| {
                (
                    m["client"].as_str().unwrap().to_owned(),
                    m["cost"].as_f64().unwrap(),
                )
            })
            .collect();
        costs.sort_by(|a, b| a.0.cmp(&b.0));
        costs
    };
    let expect = |cost| [("claude".to_owned(), cost), ("copilot".to_owned(), cost)];

    assert_eq!(costs(price_list(2)), expect(2.0));
    assert!(config.join("cache/source-message-cache-v2").is_dir());
    assert_eq!(costs(price_list(5)), expect(5.0));
}
