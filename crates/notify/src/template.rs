//! 轻量 `{占位符}` 模板渲染。

use std::collections::BTreeMap;

/// 用 `vars` 替换 `template` 中的 `{key}`；未知占位符保留原样。
pub fn render(template: &str, vars: &BTreeMap<String, String>) -> String {
    let mut out = String::with_capacity(template.len());
    let bytes = template.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'{' {
            if let Some(end) = template[i + 1..].find('}') {
                let key = &template[i + 1..i + 1 + end];
                if !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                    if let Some(v) = vars.get(key) {
                        out.push_str(v);
                    } else {
                        out.push('{');
                        out.push_str(key);
                        out.push('}');
                    }
                    i = i + 1 + end + 1;
                    continue;
                }
            }
        }
        // 复制当前 UTF-8 字符
        let ch = template[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn replaces_known() {
        let v = vars(&[("name", "蓝光原盘"), ("size_gb", "20")]);
        assert_eq!(render("加种 {name} ({size_gb}GiB)", &v), "加种 蓝光原盘 (20GiB)");
    }

    #[test]
    fn keeps_unknown_placeholder() {
        let v = vars(&[("a", "1")]);
        assert_eq!(render("{a} {b}", &v), "1 {b}");
    }

    #[test]
    fn handles_unicode_and_braces() {
        let v = vars(&[("x", "值")]);
        assert_eq!(render("中文{x}结尾", &v), "中文值结尾");
        // 非占位符的花括号保留
        assert_eq!(render("a {b c} d", &BTreeMap::new()), "a {b c} d");
    }

    #[test]
    fn empty_template() {
        assert_eq!(render("", &BTreeMap::new()), "");
    }
}
