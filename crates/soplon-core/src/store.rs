//! Photo files: written and read as a stream, never held whole in memory.
//!
//! Layout:
//! - 8-byte header: "SOPLON" and the format version (u16, little endian);
//! - an LZ4 frame with the records, in batches;
//! - a trailer: the `Meta` (postcard), its length (u32) and `END`.
//!
//! A record is a tag byte and its fields, with LEB128 numbers and
//! length-prefixed UTF-8 strings. Values follow the key they belong to and
//! do not repeat its path; a batch never separates a key from its values.

use crate::Error;
use crate::model::{Meta, Rec, Records};
use std::fs;
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::thread::JoinHandle;

const MAGIC: &[u8; 6] = b"SOPLON";
const FORMAT: u16 = 2;
const END: &[u8; 8] = b"SOPLNEND";

const TAG_KEY: u8 = 1;
const TAG_VALUE: u8 = 2;
const TAG_DIR: u8 = 3;
const TAG_FILE: u8 = 4;

/// Batches are handed to the writer once they reach this size.
pub const BATCH: usize = 256 << 10;

/// Encodes records into a buffer, for one thread.
#[derive(Debug, Default)]
pub struct Encoder {
    buf: Vec<u8>,
}

impl Encoder {
    pub fn key(&mut self, path: &str) {
        self.buf.push(TAG_KEY);
        self.str(path);
    }

    /// A value of the key written last.
    pub fn value(&mut self, name: &str, kind: u32, data: &[u8]) {
        self.buf.push(TAG_VALUE);
        self.str(name);
        self.varint(u64::from(kind));
        self.varint(data.len() as u64);
        self.buf.extend_from_slice(data);
    }

    pub fn dir(&mut self, path: &str) {
        self.buf.push(TAG_DIR);
        self.str(path);
    }

    pub fn file(&mut self, path: &str, size: u64, modified: u64) {
        self.buf.push(TAG_FILE);
        self.str(path);
        self.varint(size);
        self.buf.extend_from_slice(&modified.to_le_bytes());
    }

    pub fn len(&self) -> usize {
        self.buf.len()
    }

    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    /// The bytes so far, leaving the encoder empty.
    pub fn take(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.buf)
    }

    fn str(&mut self, s: &str) {
        self.varint(s.len() as u64);
        self.buf.extend_from_slice(s.as_bytes());
    }

    fn varint(&mut self, mut n: u64) {
        loop {
            let b = (n & 0x7f) as u8;
            n >>= 7;
            if n == 0 {
                self.buf.push(b);
                return;
            }
            self.buf.push(b | 0x80);
        }
    }
}

/// Where the threads of a photo send their batches.
#[derive(Debug, Clone)]
pub struct Sink {
    tx: SyncSender<Vec<u8>>,
}

impl Sink {
    /// Sends a batch, if not empty. If the writer has failed this does
    /// nothing; the failure is reported by `Writer::finish`.
    pub fn send(&self, batch: Vec<u8>) {
        if !batch.is_empty() {
            let _ = self.tx.send(batch);
        }
    }

    /// Sends what the encoder holds once it is big enough.
    pub fn flush_if_full(&self, enc: &mut Encoder) {
        if enc.len() >= BATCH {
            self.send(enc.take());
        }
    }
}

/// Writes a photo file. Records go through a bounded queue to one thread
/// that compresses them, so memory stays at a few batches whatever the size
/// of the photo.
pub struct Writer {
    sink: Sink,
    thread: JoinHandle<io::Result<BufWriter<fs::File>>>,
    tmp: PathBuf,
    path: PathBuf,
}

impl Writer {
    pub fn create(path: &Path) -> Result<Writer, Error> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("tmp");
        let mut file = BufWriter::with_capacity(1 << 20, fs::File::create(&tmp)?);
        file.write_all(MAGIC)?;
        file.write_all(&FORMAT.to_le_bytes())?;
        let (tx, rx) = sync_channel::<Vec<u8>>(8);
        let thread = std::thread::spawn(move || write_batches(file, rx));
        Ok(Writer {
            sink: Sink { tx },
            thread,
            tmp,
            path: path.into(),
        })
    }

    pub fn sink(&self) -> Sink {
        self.sink.clone()
    }

    /// Ends the photo with its meta and gives it its final name. Every
    /// `Sink` must have been dropped. Returns the size on disk.
    pub fn finish(self, meta: &Meta) -> Result<u64, Error> {
        drop(self.sink);
        let result = self.thread.join().expect("photo writer");
        let done = result.and_then(|mut file| {
            let m = postcard::to_stdvec(meta).map_err(io::Error::other)?;
            file.write_all(&m)?;
            file.write_all(&(m.len() as u32).to_le_bytes())?;
            file.write_all(END)?;
            file.into_inner().map_err(|e| e.into_error())?.sync_all()
        });
        if let Err(e) = done {
            let _ = fs::remove_file(&self.tmp);
            return Err(e.into());
        }
        fs::rename(&self.tmp, &self.path)?;
        Ok(fs::metadata(&self.path)?.len())
    }
}

fn write_batches(
    file: BufWriter<fs::File>,
    rx: Receiver<Vec<u8>>,
) -> io::Result<BufWriter<fs::File>> {
    let mut lz = lz4_flex::frame::FrameEncoder::new(file);
    for batch in rx {
        lz.write_all(&batch)?;
    }
    lz.finish().map_err(io::Error::other)
}

/// A photo file on disk. Opening it reads only its meta; its records are
/// read, streaming, each time they are walked.
#[derive(Debug, Clone)]
pub struct Photo {
    pub path: PathBuf,
    pub meta: Meta,
    body: u64,
    len: u64,
}

impl Photo {
    pub fn open(path: &Path) -> Result<Photo, Error> {
        let name = path.display().to_string();
        let mut f = fs::File::open(path)?;
        let len = f.metadata()?.len();
        let mut head = [0u8; 8];
        if len < 8 || f.read_exact(&mut head).is_err() || &head[..6] != MAGIC {
            return Err(Error::NotSnapshot(name));
        }
        match u16::from_le_bytes([head[6], head[7]]) {
            FORMAT => {}
            v if v < FORMAT => return Err(Error::OldFormat(name)),
            _ => return Err(Error::NewerFormat(name)),
        }
        let corrupt = |why: &str| Error::Corrupt(name.clone(), why.into());
        if len < 8 + 12 {
            return Err(corrupt("le falta el final"));
        }
        let mut tail = [0u8; 12];
        f.seek(SeekFrom::End(-12))?;
        f.read_exact(&mut tail)?;
        if &tail[4..] != END {
            return Err(corrupt("le falta el final"));
        }
        let mlen = u64::from(u32::from_le_bytes(tail[..4].try_into().expect("4 bytes")));
        if mlen + 12 + 8 > len {
            return Err(corrupt("final inválido"));
        }
        let mut m = vec![0u8; mlen as usize];
        f.seek(SeekFrom::End(-12 - mlen as i64))?;
        f.read_exact(&mut m)?;
        let meta = postcard::from_bytes(&m).map_err(|e| corrupt(&e.to_string()))?;
        Ok(Photo {
            path: path.into(),
            meta,
            body: len - 8 - 12 - mlen,
            len,
        })
    }

    /// Size of the file on disk.
    pub fn size(&self) -> u64 {
        self.len
    }
}

impl Records for Photo {
    fn meta(&self) -> &Meta {
        &self.meta
    }

    fn each(&self, f: &mut dyn FnMut(Rec<'_>)) -> Result<(), Error> {
        let name = self.path.display().to_string();
        let mut file = fs::File::open(&self.path)?;
        file.seek(SeekFrom::Start(8))?;
        let lz = lz4_flex::frame::FrameDecoder::new(BufReader::with_capacity(
            1 << 20,
            file.take(self.body),
        ));
        read_records(BufReader::with_capacity(1 << 20, lz), f)
            .map_err(|e| Error::Corrupt(name, e.to_string()))
    }
}

/// Decodes records from a stream until it ends.
pub fn read_records(mut r: impl Read, f: &mut dyn FnMut(Rec<'_>)) -> io::Result<()> {
    let mut key = String::new();
    let mut path = Vec::new();
    let mut name = Vec::new();
    let mut data = Vec::new();
    loop {
        let mut tag = [0u8; 1];
        if r.read(&mut tag)? == 0 {
            return Ok(());
        }
        match tag[0] {
            TAG_KEY => {
                read_bytes(&mut r, &mut path)?;
                key.clear();
                key.push_str(as_str(&path)?);
                f(Rec::Key { path: &key });
            }
            TAG_VALUE => {
                read_bytes(&mut r, &mut name)?;
                let kind = read_varint(&mut r)? as u32;
                read_bytes(&mut r, &mut data)?;
                f(Rec::Value {
                    key: &key,
                    name: as_str(&name)?,
                    kind,
                    data: &data,
                });
            }
            TAG_DIR => {
                read_bytes(&mut r, &mut path)?;
                f(Rec::Dir {
                    path: as_str(&path)?,
                });
            }
            TAG_FILE => {
                read_bytes(&mut r, &mut path)?;
                let size = read_varint(&mut r)?;
                let mut m = [0u8; 8];
                r.read_exact(&mut m)?;
                f(Rec::File {
                    path: as_str(&path)?,
                    size,
                    modified: u64::from_le_bytes(m),
                });
            }
            t => return Err(io::Error::other(format!("registro desconocido {t}"))),
        }
    }
}

fn as_str(b: &[u8]) -> io::Result<&str> {
    std::str::from_utf8(b).map_err(io::Error::other)
}

fn read_varint(r: &mut impl Read) -> io::Result<u64> {
    let mut n = 0u64;
    for shift in (0..64).step_by(7) {
        let mut b = [0u8; 1];
        r.read_exact(&mut b)?;
        n |= u64::from(b[0] & 0x7f) << shift;
        if b[0] & 0x80 == 0 {
            return Ok(n);
        }
    }
    Err(io::Error::other("número demasiado largo"))
}

fn read_bytes(r: &mut impl Read, out: &mut Vec<u8>) -> io::Result<()> {
    let len = read_varint(r)?;
    if len > 1 << 30 {
        return Err(io::Error::other("dato demasiado largo"));
    }
    out.clear();
    out.resize(len as usize, 0);
    r.read_exact(out)
}

/// Writes a whole photo held in memory (for tests and small tools).
pub fn save(photo: &dyn Records, path: &Path) -> Result<u64, Error> {
    let w = Writer::create(path)?;
    let sink = w.sink();
    let mut enc = Encoder::default();
    photo.each(&mut |r| match r {
        Rec::Key { path } => {
            sink.flush_if_full(&mut enc);
            enc.key(path);
        }
        Rec::Value {
            name, kind, data, ..
        } => enc.value(name, kind, data),
        Rec::Dir { path } => enc.dir(path),
        Rec::File {
            path,
            size,
            modified,
        } => enc.file(path, size, modified),
    })?;
    sink.send(enc.take());
    drop(sink);
    w.finish(photo.meta())
}

/// Where photos are kept: %LOCALAPPDATA%\soplon\fotos.
pub fn default_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("soplon")
        .join("fotos")
}

/// Saved photos, oldest first.
pub fn list(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "snap"))
        .collect();
    out.sort();
    out
}

/// A file name for a photo taken at `taken` ("YYYY-MM-DD HH:MM:SS"), with an
/// optional label such as "antes".
pub fn file_name(taken: &str, label: Option<&str>) -> String {
    let stamp: String = taken
        .chars()
        .filter(char::is_ascii_digit)
        .enumerate()
        .flat_map(|(i, c)| (i == 8).then_some('-').into_iter().chain([c]))
        .collect();
    match label.map(clean_label).filter(|l| !l.is_empty()) {
        Some(l) => format!("{stamp}-{l}.snap"),
        None => format!("{stamp}.snap"),
    }
}

fn clean_label(l: &str) -> String {
    l.chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{MemPhoto, OwnedRec, Value};

    fn sample() -> MemPhoto {
        let mut p = MemPhoto::default();
        p.meta.taken = "2026-12-27 10:00:00".into();
        p.meta.admin = true;
        p.meta.reg_roots = vec!["HKLM\\SOFTWARE".into()];
        p.key(
            "HKLM\\SOFTWARE\\Foo",
            &[("v", Value::string("hola")), ("n", Value::dword(7))],
        );
        p.key("HKLM\\SOFTWARE\\Vacía", &[]);
        p.key(
            "HKLM\\SOFTWARE\\Grande",
            &[("", Value::new(3, &vec![9u8; 300_000]))],
        );
        p.dir("C:\\Program Files\\Foo");
        p.file_at("C:\\Program Files\\Foo\\a.exe", 123_456_789, u64::MAX);
        p
    }

    fn tmp(name: &str) -> PathBuf {
        std::env::temp_dir()
            .join(format!("soplon-store-{}-{name}", std::process::id()))
            .join("x.snap")
    }

    fn read_all(p: &dyn Records) -> Vec<OwnedRec> {
        let mut v = Vec::new();
        p.each(&mut |r| v.push(r.to_owned())).unwrap();
        v
    }

    #[test]
    fn a_photo_round_trips_through_the_disk() {
        let s = sample();
        let path = tmp("round");
        let size = save(&s, &path).unwrap();
        let p = Photo::open(&path).unwrap();
        assert_eq!(p.meta, s.meta);
        assert_eq!(p.size(), size);
        assert_eq!(read_all(&p), s.recs);
        assert_eq!(list(path.parent().unwrap()), vec![path.clone()]);
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn many_batches_keep_values_with_their_keys() {
        let mut s = MemPhoto::default();
        for i in 0..3000 {
            let vals: Vec<(String, Value)> = (0..20)
                .map(|j| (format!("v{j}"), Value::new(3, &[i as u8; 64])))
                .collect();
            let refs: Vec<(&str, Value)> =
                vals.iter().map(|(n, v)| (n.as_str(), v.clone())).collect();
            s.key(&format!("HKCU\\K{i}"), &refs);
        }
        let path = tmp("batches");
        save(&s, &path).unwrap();
        assert_eq!(read_all(&Photo::open(&path).unwrap()), s.recs);
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn other_files_and_other_formats_are_refused() {
        let path = tmp("formats");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"hello world").unwrap();
        assert!(matches!(Photo::open(&path), Err(Error::NotSnapshot(_))));
        fs::write(&path, b"SOPLON\x01\x00old stuff").unwrap();
        assert!(matches!(Photo::open(&path), Err(Error::OldFormat(_))));
        fs::write(&path, b"SOPLON\x09\x00new stuff").unwrap();
        assert!(matches!(Photo::open(&path), Err(Error::NewerFormat(_))));
        save(&sample(), &path).unwrap();
        let mut bytes = fs::read(&path).unwrap();
        bytes.truncate(bytes.len() - 3);
        fs::write(&path, &bytes).unwrap();
        assert!(matches!(Photo::open(&path), Err(Error::Corrupt(..))));
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn file_names_sort_by_time_and_carry_a_clean_label() {
        assert_eq!(
            file_name("2026-12-27 10:31:05", None),
            "20261227-103105.snap"
        );
        assert_eq!(
            file_name("2026-12-27 10:31:05", Some("Antes de 7-Zip")),
            "20261227-103105-antes-de-7-zip.snap"
        );
        assert_eq!(
            file_name("2026-12-27 10:31:05", Some("!!")),
            "20261227-103105.snap"
        );
    }
}
