//! 规则引擎（spec §6，方案 C）：结构化条件 + Rhai 逃生舱。

pub mod rhai_ctx;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 比较运算符。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Contains,
}

/// 逻辑组合方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Combine {
    And,
    Or,
}

/// 单个结构化条件：`field op value`。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Condition {
    pub field: String,
    pub op: Op,
    pub value: Value,
}

/// 一条规则：结构化条件（按 combine 组合）+ 可选 Rhai 表达式（逻辑 AND）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Rule {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub conditions: Vec<Condition>,
    #[serde(default = "default_combine")]
    pub combine: Combine,
    /// 可选 Rhai 逃生舱表达式，返回 bool。
    #[serde(default)]
    pub rhai: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_combine() -> Combine {
    Combine::And
}
fn default_true() -> bool {
    true
}

/// 规则集：任一启用规则命中即视为命中（OR 语义），附命中原因。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RuleSet {
    pub rules: Vec<Rule>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Decision {
    pub matched: bool,
    pub reason: String,
}

impl RuleSet {
    /// 对一个扁平上下文求值。`ctx` 应是 `serde_json::to_value(view)` 的对象。
    pub fn evaluate(&self, ctx: &Value) -> Decision {
        let flat = flatten(ctx);
        for rule in self.rules.iter().filter(|r| r.enabled) {
            match eval_rule(rule, &flat) {
                Ok(true) => {
                    return Decision {
                        matched: true,
                        reason: if rule.name.is_empty() {
                            "matched rule".into()
                        } else {
                            format!("命中规则: {}", rule.name)
                        },
                    }
                }
                Ok(false) => continue,
                Err(e) => {
                    return Decision {
                        matched: false,
                        reason: format!("规则 `{}` 出错: {e}", rule.name),
                    }
                }
            }
        }
        Decision {
            matched: false,
            reason: "无规则命中".into(),
        }
    }
}

/// 把对象展平：顶层字段保留，`site_extra` 的键提升到顶层（不覆盖已有）。
pub fn flatten(ctx: &Value) -> serde_json::Map<String, Value> {
    let mut map = ctx.as_object().cloned().unwrap_or_default();
    if let Some(Value::Object(extra)) = map.get("site_extra").cloned() {
        for (k, v) in extra {
            map.entry(k).or_insert(v);
        }
    }
    map
}

fn eval_rule(rule: &Rule, flat: &serde_json::Map<String, Value>) -> Result<bool, String> {
    let structural = if rule.conditions.is_empty() {
        true
    } else {
        let results: Result<Vec<bool>, String> =
            rule.conditions.iter().map(|c| eval_condition(c, flat)).collect();
        let results = results?;
        match rule.combine {
            Combine::And => results.iter().all(|&b| b),
            Combine::Or => results.iter().any(|&b| b),
        }
    };
    if !structural {
        return Ok(false);
    }
    if let Some(expr) = &rule.rhai {
        let r = rhai_ctx::eval_bool(expr, flat).map_err(|e| e.to_string())?;
        Ok(r)
    } else {
        Ok(structural)
    }
}

fn eval_condition(c: &Condition, flat: &serde_json::Map<String, Value>) -> Result<bool, String> {
    let lhs = flat
        .get(&c.field)
        .ok_or_else(|| format!("未知字段 `{}`", c.field))?;
    Ok(compare(lhs, c.op, &c.value))
}

fn compare(lhs: &Value, op: Op, rhs: &Value) -> bool {
    use Op::*;
    // 数值比较优先（含字符串数字强转——前端结构化条件的值以字符串存储）
    if let (Some(a), Some(b)) = (as_f64(lhs), as_f64(rhs)) {
        return match op {
            Eq => a == b,
            Ne => a != b,
            Lt => a < b,
            Le => a <= b,
            Gt => a > b,
            Ge => a >= b,
            Contains => false,
        };
    }
    // 布尔（含字符串 "true"/"false" 强转）
    if let (Some(a), Some(b)) = (as_bool_coerce(lhs), as_bool_coerce(rhs)) {
        return match op {
            Eq => a == b,
            Ne => a != b,
            _ => false,
        };
    }
    // 字符串 / 数组 contains
    match op {
        Op::Contains => match lhs {
            Value::String(s) => rhs.as_str().map(|r| s.contains(r)).unwrap_or(false),
            Value::Array(arr) => arr.contains(rhs),
            _ => false,
        },
        Op::Eq => lhs == rhs,
        Op::Ne => lhs != rhs,
        _ => {
            if let (Some(a), Some(b)) = (lhs.as_str(), rhs.as_str()) {
                match op {
                    Lt => a < b,
                    Le => a <= b,
                    Gt => a > b,
                    Ge => a >= b,
                    _ => false,
                }
            } else {
                false
            }
        }
    }
}

fn as_f64(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
}

/// 布尔强转：原生 bool，或字符串 "true"/"false"（前端结构化条件值为字符串）。
fn as_bool_coerce(v: &Value) -> Option<bool> {
    v.as_bool().or_else(|| match v.as_str().map(|s| s.trim()) {
        Some("true") => Some(true),
        Some("false") => Some(false),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Discount, TorrentView};
    use serde_json::json;
    use std::collections::BTreeMap;

    fn sample() -> Value {
        let mut extra = BTreeMap::new();
        extra.insert("imdb".to_string(), json!("tt123"));
        let v = TorrentView::build(
            "mteam", "42", "Big.Movie", "d", 20 * 1_073_741_824, 0, 3, 8, 50, Discount::Free,
            10_000, "Movie", vec!["官方".into()], 0, 5000, extra,
        );
        serde_json::to_value(v).unwrap()
    }

    fn rule(conditions: Vec<Condition>, combine: Combine, rhai: Option<&str>) -> Rule {
        Rule {
            name: "t".into(),
            conditions,
            combine,
            rhai: rhai.map(|s| s.to_string()),
            enabled: true,
        }
    }

    fn cond(field: &str, op: Op, value: Value) -> Condition {
        Condition {
            field: field.into(),
            op,
            value,
        }
    }

    #[test]
    fn structured_numeric_and() {
        let rs = RuleSet {
            rules: vec![rule(
                vec![
                    cond("is_free", Op::Eq, json!(true)),
                    cond("size_gb", Op::Lt, json!(30.0)),
                    cond("seeders", Op::Lt, json!(5)),
                ],
                Combine::And,
                None,
            )],
        };
        let d = rs.evaluate(&sample());
        assert!(d.matched, "{}", d.reason);
    }

    #[test]
    fn structured_string_values_coerce() {
        // 前端结构化条件的值以字符串存储——数值/布尔需强转，否则按字典序误判
        let rs = RuleSet {
            rules: vec![rule(
                vec![
                    cond("is_free", Op::Eq, json!("true")),   // 字符串布尔
                    cond("size_gb", Op::Lt, json!("30")),     // 字符串数字
                    cond("seeders", Op::Lt, json!("5")),
                ],
                Combine::And,
                None,
            )],
        };
        assert!(rs.evaluate(&sample()).matched);
        // 字典序陷阱：size_gb=12.5，"12.5" < "9" 为真但数值 12.5 < 9 为假
        let rs2 = RuleSet {
            rules: vec![rule(vec![cond("size_gb", Op::Lt, json!("9"))], Combine::And, None)],
        };
        assert!(!rs2.evaluate(&sample()).matched);
    }

    #[test]
    fn structured_rejects_when_one_fails() {
        let rs = RuleSet {
            rules: vec![rule(
                vec![cond("size_gb", Op::Lt, json!(10.0))], // 实际 20GB
                Combine::And,
                None,
            )],
        };
        assert!(!rs.evaluate(&sample()).matched);
    }

    #[test]
    fn or_combine() {
        let rs = RuleSet {
            rules: vec![rule(
                vec![
                    cond("size_gb", Op::Lt, json!(1.0)), // false
                    cond("is_free", Op::Eq, json!(true)), // true
                ],
                Combine::Or,
                None,
            )],
        };
        assert!(rs.evaluate(&sample()).matched);
    }

    #[test]
    fn rhai_escape_hatch() {
        let rs = RuleSet {
            rules: vec![rule(
                vec![],
                Combine::And,
                Some("is_free && size_gb < 30.0 && seeders < 5"),
            )],
        };
        assert!(rs.evaluate(&sample()).matched);
    }

    #[test]
    fn rhai_can_read_site_extra_flattened() {
        let rs = RuleSet {
            rules: vec![rule(vec![], Combine::And, Some(r#"imdb == "tt123""#))],
        };
        assert!(rs.evaluate(&sample()).matched);
    }

    #[test]
    fn contains_on_labels() {
        let rs = RuleSet {
            rules: vec![rule(
                vec![cond("labels", Op::Contains, json!("官方"))],
                Combine::And,
                None,
            )],
        };
        assert!(rs.evaluate(&sample()).matched);
    }

    #[test]
    fn unknown_field_is_error_reason() {
        let rs = RuleSet {
            rules: vec![rule(vec![cond("nope", Op::Eq, json!(1))], Combine::And, None)],
        };
        let d = rs.evaluate(&sample());
        assert!(!d.matched);
        assert!(d.reason.contains("未知字段"));
    }

    #[test]
    fn invalid_rhai_is_caught() {
        let rs = RuleSet {
            rules: vec![rule(vec![], Combine::And, Some("this is not valid @@@"))],
        };
        let d = rs.evaluate(&sample());
        assert!(!d.matched);
        assert!(d.reason.contains("出错"));
    }
}
