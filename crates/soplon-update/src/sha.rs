//! SHA-256 (Windows' own BCrypt, so no hashing crate) and `.sha256` files.

use crate::Error;

/// Reads a `.sha256` file: `<64 hex digits>  <file name>`, as `sha256sum`
/// writes it (one space and `*name` are accepted too). Returns the hash in
/// lowercase and the file name.
pub fn parse_file(data: &[u8]) -> Result<(String, String), Error> {
    let text = std::str::from_utf8(data)
        .map_err(|_| Error::BadChecksumFile("no es texto".into()))?
        .trim_start_matches('\u{feff}');
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .ok_or_else(|| Error::BadChecksumFile("está vacío".into()))?;
    let (hash, name) = line
        .split_once(' ')
        .ok_or_else(|| Error::BadChecksumFile("falta el nombre del archivo".into()))?;
    if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::BadChecksumFile(
            "la huella no tiene 64 cifras hexadecimales".into(),
        ));
    }
    let name = name.trim_start();
    let name = name.strip_prefix('*').unwrap_or(name).trim_end();
    if name.is_empty() {
        return Err(Error::BadChecksumFile("falta el nombre del archivo".into()));
    }
    Ok((hash.to_ascii_lowercase(), name.to_owned()))
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(windows)]
pub fn sha256(data: &[u8]) -> Result<[u8; 32], Error> {
    use windows_sys::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
    let mut out = [0u8; 32];
    let len =
        u32::try_from(data.len()).map_err(|_| Error::Hash("archivo demasiado grande".into()))?;
    // SAFETY: the pointers and lengths describe live buffers; the pseudo
    // handle needs no opening or closing.
    let status = unsafe {
        BCryptHash(
            BCRYPT_SHA256_ALG_HANDLE,
            std::ptr::null(),
            0,
            data.as_ptr(),
            len,
            out.as_mut_ptr(),
            out.len() as u32,
        )
    };
    if status != 0 {
        return Err(Error::Hash(format!("BCryptHash devolvió {status:#x}")));
    }
    Ok(out)
}

#[cfg(not(windows))]
pub fn sha256(_: &[u8]) -> Result<[u8; 32], Error> {
    Err(Error::Hash("solo funciona en Windows".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: &str = "789fb5af8108ccf1435977411432a2bbf0882f1a1b021f5d5d12e16521fe1e26";

    #[test]
    fn reads_sha256sum_lines() {
        let (h, n) =
            parse_file(format!("{H}  soplon-v0.1.0-windows-x64.zip\n").as_bytes()).unwrap();
        assert_eq!(h, H);
        assert_eq!(n, "soplon-v0.1.0-windows-x64.zip");
        let upper = format!("{} *a.zip\r\n", H.to_uppercase());
        assert_eq!(
            parse_file(upper.as_bytes()).unwrap(),
            (H.to_owned(), "a.zip".to_owned())
        );
        let bom = format!("\u{feff}{H} a.zip");
        assert_eq!(parse_file(bom.as_bytes()).unwrap().1, "a.zip");
    }

    #[test]
    fn rejects_bad_sha256_files() {
        assert!(parse_file(b"").is_err());
        assert!(parse_file(H.as_bytes()).is_err());
        assert!(parse_file(format!("{H}  ").as_bytes()).is_err());
        assert!(parse_file(b"abcd  a.zip").is_err());
        let bad = format!("{}g  a.zip", &H[..63]);
        assert!(parse_file(bad.as_bytes()).is_err());
        assert!(parse_file(&[0xff, 0xfe, 0x00]).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn hashes_like_everyone_else() {
        assert_eq!(
            hex(&sha256(b"abc").unwrap()),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex(&sha256(b"").unwrap()),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }
}
