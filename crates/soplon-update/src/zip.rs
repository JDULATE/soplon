//! Just enough of the zip format to read a release: stored or deflated
//! files, no zip64, no encryption. Every name is checked before anything is
//! read out, and a single dangerous one rejects the whole archive.

use crate::Error;

const EOCD: u32 = 0x0605_4b50;
const CENTRAL: u32 = 0x0201_4b50;
const LOCAL: u32 = 0x0403_4b50;

#[derive(Debug)]
pub struct Entry {
    /// The name with `/` as separator.
    pub name: String,
    method: u16,
    crc: u32,
    packed: u64,
    size: u64,
    local: u64,
}

fn u16_at(d: &[u8], at: usize) -> Result<u16, Error> {
    d.get(at..at + 2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .ok_or_else(|| bad("se corta antes de tiempo"))
}

fn u32_at(d: &[u8], at: usize) -> Result<u32, Error> {
    d.get(at..at + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .ok_or_else(|| bad("se corta antes de tiempo"))
}

fn bad(why: &str) -> Error {
    Error::Zip(why.to_owned())
}

/// A name that could land outside the folder it is extracted into.
fn is_unsafe(name: &str) -> bool {
    let n = name.replace('\\', "/");
    n.starts_with('/')
        || n.contains(':')
        || n.contains('\0')
        || n.split('/').any(|part| part == ".." || part == ".")
}

/// Lists the entries, rejecting the archive if any name is dangerous.
pub fn entries(d: &[u8]) -> Result<Vec<Entry>, Error> {
    // The end record is in the last 22 + 65535 bytes.
    let floor = d.len().saturating_sub(22 + 0xffff);
    let eocd = (floor..=d.len().saturating_sub(22))
        .rev()
        .find(|&i| u32_at(d, i).ok() == Some(EOCD))
        .ok_or_else(|| bad("no tiene directorio central"))?;
    let count = u16_at(d, eocd + 10)?;
    let cd_size = u32_at(d, eocd + 12)?;
    let cd_at = u32_at(d, eocd + 16)?;
    if count == 0xffff || cd_size == u32::MAX || cd_at == u32::MAX {
        return Err(bad("es zip64, que no se admite"));
    }
    let mut at = cd_at as usize;
    let mut out = Vec::with_capacity(count as usize);
    for _ in 0..count {
        if u32_at(d, at)? != CENTRAL {
            return Err(bad("directorio central roto"));
        }
        let flags = u16_at(d, at + 8)?;
        let method = u16_at(d, at + 10)?;
        let crc = u32_at(d, at + 16)?;
        let packed = u32_at(d, at + 20)?;
        let size = u32_at(d, at + 24)?;
        let name_len = u16_at(d, at + 28)? as usize;
        let extra_len = u16_at(d, at + 30)? as usize;
        let comment_len = u16_at(d, at + 32)? as usize;
        let local = u32_at(d, at + 42)?;
        let raw = d
            .get(at + 46..at + 46 + name_len)
            .ok_or_else(|| bad("nombre cortado"))?;
        let name = String::from_utf8_lossy(raw).into_owned();
        if is_unsafe(&name) {
            return Err(Error::UnsafePath(name));
        }
        if flags & 1 != 0 {
            return Err(bad("tiene archivos cifrados"));
        }
        if packed == u32::MAX || size == u32::MAX || local == u32::MAX {
            return Err(bad("es zip64, que no se admite"));
        }
        out.push(Entry {
            name: name.replace('\\', "/"),
            method,
            crc,
            packed: packed.into(),
            size: size.into(),
            local: local.into(),
        });
        at += 46 + name_len + extra_len + comment_len;
    }
    Ok(out)
}

/// Reads one entry out, checking its size and CRC.
pub fn read(d: &[u8], e: &Entry, limit: u64) -> Result<Vec<u8>, Error> {
    if e.size > limit {
        return Err(bad("un archivo de dentro es demasiado grande"));
    }
    let at = e.local as usize;
    if u32_at(d, at)? != LOCAL {
        return Err(bad("cabecera local rota"));
    }
    let start = at + 30 + u16_at(d, at + 26)? as usize + u16_at(d, at + 28)? as usize;
    let packed = d
        .get(start..start + e.packed as usize)
        .ok_or_else(|| bad("datos cortados"))?;
    let data = match e.method {
        0 => packed.to_vec(),
        8 => miniz_oxide::inflate::decompress_to_vec_with_limit(packed, e.size as usize)
            .map_err(|_| bad("datos comprimidos rotos"))?,
        m => return Err(Error::Zip(format!("método de compresión {m} no admitido"))),
    };
    if data.len() as u64 != e.size || crc32(&data) != e.crc {
        return Err(Error::Zip(format!("{} está dañado (CRC)", e.name)));
    }
    Ok(data)
}

pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

/// Builds zips for the tests.
#[cfg(test)]
pub mod build {
    use super::*;

    /// A zip with these `(name, contents)`, deflated if `deflate`.
    pub fn zip(files: &[(&str, &[u8])], deflate: bool) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, data) in files {
            let packed = if deflate {
                miniz_oxide::deflate::compress_to_vec(data, 6)
            } else {
                data.to_vec()
            };
            let method: u16 = if deflate { 8 } else { 0 };
            let crc = crc32(data);
            let local = out.len() as u32;
            let head = |sig: u32, v: &mut Vec<u8>, central: bool| {
                v.extend(sig.to_le_bytes());
                if central {
                    v.extend(20u16.to_le_bytes());
                }
                v.extend(20u16.to_le_bytes());
                v.extend(0u16.to_le_bytes()); // flags
                v.extend(method.to_le_bytes());
                v.extend([0u8; 4]); // time, date
                v.extend(crc.to_le_bytes());
                v.extend((packed.len() as u32).to_le_bytes());
                v.extend((data.len() as u32).to_le_bytes());
                v.extend((name.len() as u16).to_le_bytes());
                v.extend(0u16.to_le_bytes()); // extra
            };
            head(LOCAL, &mut out, false);
            out.extend(name.as_bytes());
            out.extend(&packed);
            head(CENTRAL, &mut central, true);
            central.extend([0u8; 6]); // comment, disk, internal attributes
            central.extend(0u32.to_le_bytes()); // external attributes
            central.extend(local.to_le_bytes());
            central.extend(name.as_bytes());
        }
        let cd_at = out.len() as u32;
        out.extend(&central);
        out.extend(EOCD.to_le_bytes());
        out.extend([0u8; 4]);
        out.extend((files.len() as u16).to_le_bytes());
        out.extend((files.len() as u16).to_le_bytes());
        out.extend((central.len() as u32).to_le_bytes());
        out.extend(cd_at.to_le_bytes());
        out.extend(0u16.to_le_bytes());
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_matches_the_standard() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
    }

    #[test]
    fn reads_stored_and_deflated() {
        let big = b"soplon ".repeat(1000);
        for deflate in [false, true] {
            let z = build::zip(&[("a/uno.txt", b"hola"), ("a/dos.bin", &big)], deflate);
            let es = entries(&z).unwrap();
            assert_eq!(es.len(), 2);
            assert_eq!(es[0].name, "a/uno.txt");
            assert_eq!(read(&z, &es[0], 100).unwrap(), b"hola");
            assert_eq!(read(&z, &es[1], 1 << 20).unwrap(), big);
            assert!(read(&z, &es[1], 10).is_err());
        }
    }

    #[test]
    fn rejects_path_traversal() {
        for name in [
            "../soplon.exe",
            "a/../../soplon.exe",
            "a\\..\\soplon.exe",
            "/etc/x",
            "\\x",
            "C:/Windows/x.exe",
            "a/./b",
        ] {
            let z = build::zip(&[("ok.txt", b"1"), (name, b"x")], false);
            assert!(
                matches!(entries(&z), Err(Error::UnsafePath(_))),
                "{name} pasó"
            );
        }
    }

    #[test]
    fn rejects_damage() {
        let mut z = build::zip(&[("a.txt", b"hola mundo")], false);
        assert!(entries(b"no es un zip").is_err());
        assert!(entries(&z[..z.len() - 5]).is_err());
        // Flip a byte of the contents: the CRC catches it.
        let at = z.windows(4).position(|w| w == b"hola").unwrap();
        z[at] = b'H';
        let es = entries(&z).unwrap();
        assert!(read(&z, &es[0], 100).is_err());
    }
}
