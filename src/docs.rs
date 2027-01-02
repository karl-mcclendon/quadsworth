use anyhow::{Context, Result};
use serde_json::{Value, json};

const TOPICS: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/topics.rs"));

pub fn index() -> Vec<&'static str> {
    TOPICS.iter().map(|&(name, _)| name).collect()
}

pub fn read(topic: Option<&str>) -> Result<Value> {
    match topic {
        None => Ok(json!({"topics":index()})),
        Some(key) => {
            let (_, text) = TOPICS
                .iter()
                .find(|(name, _)| *name == key)
                .with_context(|| format!("unknown topic {key}"))?;
            Ok(serde_json::from_str(text)?)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn data(v: &Value) {
        match v {
            Value::Object(map) => {
                assert!(!map.is_empty());
                for (k, v) in map {
                    assert!(
                        k.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
                    );
                    assert!(
                        ![
                            "example",
                            "examples",
                            "description",
                            "explanation",
                            "narration"
                        ]
                        .contains(&k.as_str())
                    );
                    data(v)
                }
            }
            Value::Array(a) => {
                assert!(!a.is_empty());
                a.iter().for_each(data)
            }
            Value::String(s) => assert!(!s.is_empty() && !s.contains(char::is_whitespace), "{s}"),
            _ => {}
        }
    }
    #[test]
    fn topics_are_data() {
        for t in index() {
            data(&read(Some(t)).unwrap())
        }
    }
}
