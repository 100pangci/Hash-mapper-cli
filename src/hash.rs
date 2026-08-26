use ring::digest;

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
            _ => Err(format!("无效的哈希依据：{s}（可选值：content / name / both）")),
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
        assert_eq!(hex_str(&h), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn parse_basis() {
        assert_eq!(HashBasis::parse("content").unwrap(), HashBasis::Content);
        assert_eq!(HashBasis::parse("NAME").unwrap(), HashBasis::Name);
        assert_eq!(HashBasis::parse("both").unwrap(), HashBasis::Both);
        assert!(HashBasis::parse("foo").is_err());
    }
}