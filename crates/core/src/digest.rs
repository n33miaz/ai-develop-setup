use sha2::{Digest, Sha256};

/// `sha256:` and the SHA-256 of `bytes`, in lower-case hexadecimal.
pub fn sha256_text(bytes: &[u8]) -> String {
    let hex: String = Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("sha256:{hex}")
}

#[cfg(test)]
mod tests {
    use super::sha256_text;

    #[test]
    fn hashes_empty_and_known_vectors_as_lowercase_hex() {
        assert_eq!(
            sha256_text(b""),
            "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_text(b"abc"),
            "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
