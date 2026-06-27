//! Rhai 沙箱：把扁平上下文注入 Scope 并安全求值布尔表达式。

use rhai::{Dynamic, Engine, Scope};
use serde_json::Value;

/// 构造受限沙箱引擎：无文件/网络（rhai 默认即无），限操作数/深度/字符串大小。
pub fn sandbox_engine() -> Engine {
    let mut engine = Engine::new();
    engine.set_max_operations(50_000);
    engine.set_max_expr_depths(64, 32);
    engine.set_max_string_size(64 * 1024);
    engine.set_max_array_size(4096);
    engine.set_max_map_size(4096);
    // 单位助手，便于书写：gb(30) / mb(700) / tb(1) / hours(24) / days(3)。
    // 同时注册 i64 与 f64 重载——Rhai 不会把整型字面量自动转 f64，
    // 否则 `hours(24)`（整型实参）会「找不到函数」导致整条规则求值出错。
    engine.register_fn("gb", |x: f64| x * 1_073_741_824.0);
    engine.register_fn("gb", |x: i64| x as f64 * 1_073_741_824.0);
    engine.register_fn("mb", |x: f64| x * 1_048_576.0);
    engine.register_fn("mb", |x: i64| x as f64 * 1_048_576.0);
    engine.register_fn("tb", |x: f64| x * 1_099_511_627_776.0);
    engine.register_fn("tb", |x: i64| x as f64 * 1_099_511_627_776.0);
    engine.register_fn("hours", |x: f64| x * 3600.0);
    engine.register_fn("hours", |x: i64| x as f64 * 3600.0);
    engine.register_fn("minutes", |x: f64| x * 60.0);
    engine.register_fn("minutes", |x: i64| x as f64 * 60.0);
    engine.register_fn("days", |x: f64| x * 86_400.0);
    engine.register_fn("days", |x: i64| x as f64 * 86_400.0);
    engine
}

/// 把 JSON 值转 rhai Dynamic。
fn json_to_dynamic(v: &Value) -> Dynamic {
    match v {
        Value::Null => Dynamic::UNIT,
        Value::Bool(b) => Dynamic::from(*b),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Dynamic::from(i)
            } else if let Some(u) = n.as_u64() {
                Dynamic::from(u as i64)
            } else {
                Dynamic::from(n.as_f64().unwrap_or(0.0))
            }
        }
        Value::String(s) => Dynamic::from(s.clone()),
        Value::Array(a) => {
            let arr: rhai::Array = a.iter().map(json_to_dynamic).collect();
            Dynamic::from(arr)
        }
        Value::Object(o) => {
            let mut map = rhai::Map::new();
            for (k, val) in o {
                map.insert(k.clone().into(), json_to_dynamic(val));
            }
            Dynamic::from(map)
        }
    }
}

/// 用扁平上下文求值一个布尔表达式（表达式模式，禁止语句/循环）。
pub fn eval_bool(
    expr: &str,
    flat: &serde_json::Map<String, Value>,
) -> Result<bool, Box<rhai::EvalAltResult>> {
    let engine = sandbox_engine();
    let mut scope = Scope::new();
    for (k, v) in flat {
        scope.push_dynamic(k.clone(), json_to_dynamic(v));
    }
    let result: Dynamic = engine.eval_expression_with_scope(&mut scope, expr)?;
    result
        .as_bool()
        .map_err(|t| format!("表达式需返回 bool，实际为 {t}").into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn flat() -> serde_json::Map<String, Value> {
        let mut m = serde_json::Map::new();
        m.insert("is_free".into(), json!(true));
        m.insert("size_gb".into(), json!(12.5));
        m.insert("seeders".into(), json!(3));
        m.insert("name".into(), json!("Cool.Release"));
        m.insert("labels".into(), json!(["官方", "中字"]));
        m
    }

    #[test]
    fn numeric_and_bool() {
        assert!(eval_bool("is_free && size_gb < 30.0 && seeders < 5", &flat()).unwrap());
        assert!(!eval_bool("size_gb > 100.0", &flat()).unwrap());
    }

    #[test]
    fn mixed_int_float_compare() {
        // seeders 是 INT，与 FLOAT 字面量比较应可用
        assert!(eval_bool("seeders < 5.0", &flat()).unwrap());
    }

    #[test]
    fn unit_helpers() {
        let mut m = serde_json::Map::new();
        m.insert("size_bytes".into(), json!(20u64 * 1_073_741_824));
        assert!(eval_bool("size_bytes < gb(30.0)", &m).unwrap());
    }

    #[test]
    fn unit_helpers_accept_int_literals() {
        // 用户写 hours(24)/gb(30) 这种整型实参也要能用（不只是 30.0）
        let mut m = serde_json::Map::new();
        m.insert("free_remaining_secs".into(), json!(90_000)); // 25h
        m.insert("size_bytes".into(), json!(20u64 * 1_073_741_824)); // 20 GiB
        assert!(eval_bool("free_remaining_secs > hours(24)", &m).unwrap());
        assert!(eval_bool("size_bytes < gb(30)", &m).unwrap()); // 整型 gb(30) 实参
        assert!(eval_bool("free_remaining_secs > days(1)", &m).unwrap());
        assert!(eval_bool("free_remaining_secs > minutes(60)", &m).unwrap());
    }

    #[test]
    fn user_free_rule_matches() {
        // 复现用户规则：is_free 且 (24h且<100GB) || (12h且<50GB) || (6h且<30GB)
        let expr = "is_free && (\
            (free_remaining_secs > hours(24) && size_gb < 100.0) || \
            (free_remaining_secs > hours(12) && size_gb < 50.0) || \
            (free_remaining_secs > hours(6) && size_gb < 30.0))";
        let mut m = serde_json::Map::new();
        m.insert("is_free".into(), json!(true));
        m.insert("free_remaining_secs".into(), json!(100_000)); // ~27.7h
        m.insert("size_gb".into(), json!(40.0));
        assert!(eval_bool(expr, &m).unwrap(), "应命中条件1");

        // 非 free → 不命中
        m.insert("is_free".into(), json!(false));
        assert!(!eval_bool(expr, &m).unwrap());
    }

    #[test]
    fn string_and_array_ops() {
        assert!(eval_bool(r#"name.contains("Cool")"#, &flat()).unwrap());
        assert!(eval_bool(r#"labels.contains("官方")"#, &flat()).unwrap());
    }

    #[test]
    fn non_bool_result_errors() {
        assert!(eval_bool("size_gb + 1.0", &flat()).is_err());
    }

    #[test]
    fn invalid_syntax_errors() {
        assert!(eval_bool("@@@ not valid", &flat()).is_err());
    }
}
