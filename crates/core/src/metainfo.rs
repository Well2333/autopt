//! 有界 bencode 校验与 info-hash：对原始 info 字节求散列，绝不解码重编码或保存 passkey。
use sha1::Digest;
use std::ops::Range;

pub const MAX_TORRENT_BYTES: usize = 32 * 1024 * 1024;
#[derive(Debug, thiserror::Error)]
#[error("种子元数据无效：{0}")]
pub struct MetainfoError(&'static str);
type Result<T> = std::result::Result<T, MetainfoError>;

struct Decoder<'a> {
    bytes: &'a [u8],
    pos: usize,
}
impl<'a> Decoder<'a> {
    fn string(&mut self) -> Result<&'a [u8]> {
        let begin = self.pos;
        while self.bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
            self.pos += 1;
        }
        if self.pos == begin
            || self.bytes.get(self.pos) != Some(&b':')
            || (self.pos - begin > 1 && self.bytes[begin] == b'0')
        {
            return Err(MetainfoError("字符串长度错误"));
        }
        let mut length = 0usize;
        for b in &self.bytes[begin..self.pos] {
            length = length
                .checked_mul(10)
                .and_then(|n| n.checked_add((b - b'0') as usize))
                .ok_or(MetainfoError("字符串过大"))?;
        }
        self.pos += 1;
        let end = self
            .pos
            .checked_add(length)
            .filter(|n| *n <= self.bytes.len())
            .ok_or(MetainfoError("字符串截断"))?;
        let value = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(value)
    }
    fn skip(&mut self, depth: usize) -> Result<()> {
        if depth > 64 {
            return Err(MetainfoError("嵌套过深"));
        }
        match self.bytes.get(self.pos) {
            Some(b'0'..=b'9') => {
                self.string()?;
            }
            Some(b'i') => {
                self.pos += 1;
                let begin = self.pos;
                if self.bytes.get(self.pos) == Some(&b'-') {
                    self.pos += 1;
                }
                let digits = self.pos;
                while self.bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
                    self.pos += 1;
                }
                if digits == self.pos
                    || self.bytes.get(self.pos) != Some(&b'e')
                    || (self.bytes[digits] == b'0' && (self.pos - digits > 1 || digits != begin))
                {
                    return Err(MetainfoError("整数格式错误"));
                }
                self.pos += 1;
            }
            Some(b'l' | b'd') => {
                let dict = self.bytes[self.pos] == b'd';
                self.pos += 1;
                while self.bytes.get(self.pos) != Some(&b'e') {
                    if dict {
                        self.string()?;
                    }
                    self.skip(depth + 1)?;
                }
                self.pos += 1;
            }
            _ => return Err(MetainfoError("bencode 截断或非法值")),
        }
        Ok(())
    }
    fn dictionary(&mut self) -> Result<Vec<(&'a [u8], Range<usize>)>> {
        if self.bytes.get(self.pos) != Some(&b'd') {
            return Err(MetainfoError("根节点与 info 必须为字典"));
        }
        self.pos += 1;
        let mut fields = Vec::new();
        while self.bytes.get(self.pos) != Some(&b'e') {
            let key = self.string()?;
            if fields.iter().any(|(k, _)| *k == key) {
                return Err(MetainfoError("重复字典键"));
            }
            let begin = self.pos;
            self.skip(1)?;
            // 只保留顶层字段，避免异常元数据创建无界条目表。
            if fields.len() >= 128 {
                return Err(MetainfoError("字典字段过多"));
            }
            fields.push((key, begin..self.pos));
        }
        self.pos += 1;
        Ok(fields)
    }
}
/// v1 的 SHA1 与 v2 的 SHA256 前 20 字节标识；hybrid 同时保留两者，兼容不同 libtorrent 版本。
pub fn torrent_info_hashes(bytes: &[u8]) -> Result<Vec<String>> {
    if bytes.is_empty() || bytes.len() > MAX_TORRENT_BYTES {
        return Err(MetainfoError("文件为空或超过 32MiB"));
    }
    let mut d = Decoder { bytes, pos: 0 };
    let root = d.dictionary()?;
    if d.pos != bytes.len() {
        return Err(MetainfoError("多余尾部数据"));
    }
    let info = root
        .iter()
        .find(|(k, _)| *k == b"info")
        .map(|(_, r)| r.clone())
        .ok_or(MetainfoError("缺少 info"))?;
    let raw = &bytes[info];
    let mut decoder = Decoder { bytes: raw, pos: 0 };
    let fields = decoder.dictionary()?;
    let value = |key: &[u8]| {
        fields
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, r)| &raw[r.clone()])
    };
    if value(b"name").is_none()
        || value(b"piece length").is_none()
        || (value(b"length").is_none()
            && value(b"files").is_none()
            && value(b"file tree").is_none())
    {
        return Err(MetainfoError("缺少种子必要字段"));
    }
    let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let mut hashes = Vec::new();
    if value(b"pieces").is_some() {
        hashes.push(hex(&sha1::Sha1::digest(raw)));
    }
    if value(b"meta version") == Some(b"i2e".as_slice()) && value(b"file tree").is_some() {
        hashes.push(hex(&sha2::Sha256::digest(raw)[..20]));
    }
    if hashes.is_empty() {
        return Err(MetainfoError("缺少分片元数据"));
    }
    Ok(hashes)
}
pub fn torrent_info_hash(bytes: &[u8]) -> Result<String> {
    Ok(torrent_info_hashes(bytes)?.remove(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    const INFO: &[u8] = b"d6:lengthi1e4:name1:x12:piece lengthi1e6:pieces20:01234567890123456789e";
    fn torrent() -> Vec<u8> {
        [b"d4:info".as_slice(), INFO, b"e"].concat()
    }
    #[test]
    fn hashes_original_info_and_ignores_outer_tracker_fields() {
        let hash = format!("{:x}", sha1::Sha1::digest(INFO));
        assert_eq!(torrent_info_hash(&torrent()).unwrap(), hash);
        let with_tracker = [b"d8:announce9:private/x4:info".as_slice(), INFO, b"e"].concat();
        assert_eq!(torrent_info_hash(&with_tracker).unwrap(), hash);
    }
    #[test]
    fn rejects_api_json_html_truncation_duplicate_info_and_wrong_root() {
        for bytes in [
            b"{\"code\":1}".as_slice(),
            b"<html>denied</html>",
            b"d4:infodee",
            b"d4:infoi1ee",
            b"d3:foo3:bar",
            b"li1ee",
        ] {
            assert!(torrent_info_hash(bytes).is_err());
        }
        let duplicate = [b"d4:info".as_slice(), INFO, b"4:info", INFO, b"e"].concat();
        assert!(torrent_info_hash(&duplicate).is_err());
        let mut trailing = torrent();
        trailing.push(b'0');
        assert!(torrent_info_hash(&trailing).is_err());
        assert!(torrent_info_hash(&vec![b'0'; MAX_TORRENT_BYTES + 1]).is_err());
    }
    #[test]
    fn rejects_excessive_nesting_without_stack_overflow() {
        let bytes = [b"d1:x".as_slice(), &vec![b'l'; 1000], &vec![b'e'; 1001]].concat();
        assert!(torrent_info_hash(&bytes).is_err());
    }
    #[test]
    fn pure_v2_uses_truncated_sha256() {
        let info = b"d9:file treede12:meta versioni2e4:name1:x12:piece lengthi16384ee";
        let torrent = [b"d4:info".as_slice(), info, b"e"].concat();
        let expected: String = sha2::Sha256::digest(info)[..20]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(torrent_info_hash(&torrent).unwrap(), expected);
    }
}
