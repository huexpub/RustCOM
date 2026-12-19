//! Strict JSON field-object parsing shared by XMODEM commands.
use std::collections::BTreeMap;

/// Parse a JSON object whose declared fields are all strings, trimmed and
/// checked against `allowed` (maximum six fields, matching manifest limits).
pub fn parse_fields(input: &str, allowed: &[&str]) -> Result<BTreeMap<String, String>, String> {
    if input.trim().is_empty() {
        return Err("该命令需要 JSON 参数输入".into());
    }
    let value: serde_json::Value =
        serde_json::from_str(input).map_err(|_| "参数输入必须是 JSON 对象".to_string())?;
    let Some(object) = value.as_object() else {
        return Err("参数输入必须是 JSON 对象".into());
    };
    if object.len() > allowed.len() {
        return Err("参数过多".into());
    }
    let mut values = BTreeMap::new();
    for (key, value) in object {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("未知参数 {key}"));
        }
        let Some(text) = value.as_str() else {
            return Err(format!("参数 {key} 必须是字符串"));
        };
        values.insert(key.clone(), text.trim().to_string());
    }
    Ok(values)
}

/// Fetch a required non-empty field.
pub fn required<'a>(values: &'a BTreeMap<String, String>, key: &str) -> Result<&'a str, String> {
    let value = values.get(key).map(String::as_str).unwrap_or("");
    if value.is_empty() {
        return Err(format!("缺少参数 {key}"));
    }
    Ok(value)
}
