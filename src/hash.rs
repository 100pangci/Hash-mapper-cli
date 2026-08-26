use ring::digest;
use std::io::Read;

/// 流式读取时的缓冲区大小（1 MiB）
pub const READ_CHUNK: usize = 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HashBasis {
    Content,
    Name,
    Both,
}

impl HashBasis {
    pub fn as_str(self) -> &'static str {
        match self {
            HashBasis::Content => "content",
            HashBasis::Name => "name",
            HashBasis::Both => "both",
        }
    }

    pub fn parse(s: &str) -> Result<Self, String> {
        match s.to_lowercase().as_str() {
            "content" => Ok(HashBasis::Content),
            "name" => Ok(HashBasis::Name),
            "both" => Ok(HashBasis::Both),
            _ => Err(format!(
                "无效的哈希依据：{s}（可选值：content / name / both）"
            )),
        }
    }
}

pub fn compute_hash(basis: HashBasis, name_bytes: &[u8], content: &[u8]) -> [u8; 32] {
    let mut ctx = digest::Context::new(&digest::SHA256);
    match basis {
        HashBasis::Content => ctx.update(content),
        HashBasis::Name => ctx.update(name_bytes),
        HashBasis::Both => {
            ctx.update(name_bytes);
            ctx.update(content);
        }
    }
    let out = ctx.finish();
    let mut arr = [0u8; 32];
    arr.copy_from_slice(out.as_ref());
    arr
}

/// 与 [`compute_hash`] 等价，但从 reader 分块流式读取内容，避免把整个文件载入内存。
/// `basis == Name` 时不读取任何内容。
pub fn compute_hash_reader<R: Read>(
    basis: HashBasis,
    name_bytes: &[u8],
    reader: &mut R,
) -> std::io::Result<[u8; 32]> {
    let mut ctx = digest::Context::new(&digest::SHA256);
    if basis != HashBasis::Content {
        ctx.update(name_bytes);
    }
    if basis != HashBasis::Name {
        let mut buf = vec![0u8; READ_CHUNK];
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            ctx.update(&buf[..n]);
        }
    }
    let out = ctx.finish();
    let mut arr = [0u8; 32];
    arr.copy_from_slice(out.as_ref());
    Ok(arr)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex_str(b: &[u8]) -> String {
        hex::encode(b)
    }

    #[test]
    fn content_basis_ignores_name() {
        let a = compute_hash(HashBasis::Content, b"a.txt", b"hello");
        let c = compute_hash(HashBasis::Content, b"b.txt", b"hello");
        assert_eq!(hex_str(&a), hex_str(&c));
    }

    #[test]
    fn content_basis_changes_with_content() {
        let a = compute_hash(HashBasis::Content, b"a.txt", b"hello");
        let b = compute_hash(HashBasis::Content, b"a.txt", b"world");
        assert_ne!(hex_str(&a), hex_str(&b));
    }

    #[test]
    fn name_basis_ignores_content() {
        let a = compute_hash(HashBasis::Name, b"a.txt", b"hello");
        let b = compute_hash(HashBasis::Name, b"a.txt", b"world");
        assert_eq!(hex_str(&a), hex_str(&b));
    }

    #[test]
    fn both_basis_uses_name_and_content() {
        let a = compute_hash(HashBasis::Both, b"a.txt", b"hello");
        let b = compute_hash(HashBasis::Both, b"a.txt", b"xx");
        let c = compute_hash(HashBasis::Both, b"other.txt", b"hello");
        assert_ne!(hex_str(&a), hex_str(&b));
        assert_ne!(hex_str(&a), hex_str(&c));
    }

    #[test]
    fn sha256_has_expected_digest_length() {
        let h = compute_hash(HashBasis::Content, b"", b"abc");
        assert_eq!(h.len(), 32);
        assert_eq!(
            hex_str(&h),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn parse_basis() {
        assert_eq!(HashBasis::parse("content").unwrap(), HashBasis::Content);
        assert_eq!(HashBasis::parse("NAME").unwrap(), HashBasis::Name);
        assert_eq!(HashBasis::parse("both").unwrap(), HashBasis::Both);
        assert!(HashBasis::parse("foo").is_err());
    }

    #[test]
    fn streaming_hash_matches_in_memory_hash() {
        let data = vec![7u8; READ_CHUNK * 2 + 12345];
        let name = "名前.txt";
        for basis in [HashBasis::Content, HashBasis::Name, HashBasis::Both] {
            let mut reader: &[u8] = &data;
            let streamed = compute_hash_reader(basis, name.as_bytes(), &mut reader).unwrap();
            assert_eq!(
                hex_str(&streamed),
                hex_str(&compute_hash(basis, name.as_bytes(), &data)),
                "{basis:?} 流式与一次性计算结果应一致"
            );
        }
    }
}
