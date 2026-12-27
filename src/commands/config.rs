use anyhow::Result;
use serde_json::{Map, Value};

use crate::ops::settings;
use crate::output::emit;

pub fn execute(key: Option<&str>, value: Option<&str>, unset: bool, json: bool) -> Result<()> {
    match key {
        None => show_all(json),
        Some(key) if unset || value.is_some() => {
            let value = settings::set(key, value)?;
            print(key, &value, json)
        }
        Some(key) => print(key, &settings::get(key)?, json),
    }
}

fn show_all(json: bool) -> Result<()> {
    let all = settings::all()?;
    let map: Map<String, Value> = all
        .iter()
        .map(|s| (s.setting.key.to_string(), s.value.clone()))
        .collect();
    emit(json, &map, || {
        all.iter()
            .map(|s| {
                format!(
                    "# {}\n{} = {}",
                    s.setting.description,
                    s.setting.key,
                    display(&s.value)
                )
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    })
}

fn print(key: &str, value: &Value, json: bool) -> Result<()> {
    emit(json, &serde_json::json!({ key: value }), || {
        format!("{key} = {}", display(value))
    })
}

fn display(value: &Value) -> String {
    match value {
        Value::Null => "(not set)".to_string(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}
