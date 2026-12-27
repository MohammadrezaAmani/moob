//! Streaming ZIP writer (protocol-compatible with v1's `zipfile` output):
//! data descriptors, deflate level 1 (or stored for already-compressed media),
//! UTF-8 names, zip64 for >4 GiB archives/entries. Constant memory: chunks of
//! ~256 KiB are pushed to the socket as they are produced.

use super::{resolve, FResult};
use std::io::Write;
use std::path::{Path, PathBuf};

pub struct ZipSpec {
    pub root: PathBuf,
    pub rels: Option<Vec<String>>,
    pub rel: Option<String>,
}

struct Out {
    tx: tokio::sync::mpsc::Sender<std::io::Result<Vec<u8>>>,
    buf: Vec<u8>,
    offset: u64,
}

impl Out {
    fn new(tx: tokio::sync::mpsc::Sender<std::io::Result<Vec<u8>>>) -> Self {
        Out {
            tx,
            buf: Vec::with_capacity(super::CHUNK * 2),
            offset: 0,
        }
    }
    fn write(&mut self, data: &[u8]) -> std::io::Result<()> {
        self.buf.extend_from_slice(data);
        self.offset += data.len() as u64;
        if self.buf.len() >= super::CHUNK {
            self.flush_buf()?;
        }
        Ok(())
    }
    fn flush_buf(&mut self) -> std::io::Result<()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        let chunk = std::mem::take(&mut self.buf);
        self.buf.reserve(super::CHUNK * 2);
        self.tx
            .blocking_send(Ok(chunk))
            .map_err(|_| std::io::Error::other("client went away"))
    }
    fn pos(&self) -> u64 {
        self.offset
    }
}

fn dos_datetime(unix: i64) -> (u16, u16) {
    // (time, date) in local time on unix, UTC elsewhere (cosmetic only).
    #[cfg(unix)]
    unsafe {
        #[allow(deprecated)]
        let t: libc::time_t = unix as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() {
            return (0, (1u16 << 11) | (1u16 << 5) | 1); // 1980-01-01 00:00:00
        }
        let year = tm.tm_year + 1900;
        let year = year.max(1980);
        let time =
            ((tm.tm_hour as u16) << 11) | ((tm.tm_min as u16) << 5) | ((tm.tm_sec as u16) / 2);
        let date =
            (((year - 1980) as u16) << 9) | (((tm.tm_mon + 1) as u16) << 5) | (tm.tm_mday as u16);
        (time, date)
    }
    #[cfg(not(unix))]
    {
        // UTC via days-since-epoch arithmetic
        let days = unix.div_euclid(86_400);
        let secs = unix.rem_euclid(86_400);
        let (h, m, s) = (
            (secs / 3600) as u16,
            ((secs % 3600) / 60) as u16,
            (secs % 60) as u16,
        );
        // civil-from-days algorithm (Howard Hinnant)
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
        let y = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let mth = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = (if mth <= 2 { y + 1 } else { y }).max(1980);
        let time = (h << 11) | (m << 5) | (s / 2);
        let date = ((year - 1980) as u16) << 9 | (mth as u16) << 5 | d as u16;
        (time, date)
    }
}

struct CentralRecord {
    name: String,
    method: u16,
    time: u16,
    date: u16,
    crc: u32,
    comp: u64,
    uncomp: u64,
    offset: u64,
}

struct Zipper {
    out: Out,
    central: Vec<CentralRecord>,
}

fn put16(v: u16) -> [u8; 2] {
    v.to_le_bytes()
}
fn put32(v: u32) -> [u8; 4] {
    v.to_le_bytes()
}
fn put64(v: u64) -> [u8; 8] {
    v.to_le_bytes()
}

impl Zipper {
    fn add_dir_entry(&mut self, abs: &Path, arc: &str) -> std::io::Result<()> {
        let mut stack = vec![(abs.to_path_buf(), arc.to_string())];
        while let Some((cur, cur_arc)) = stack.pop() {
            let mut children: Vec<(PathBuf, String, bool)> = Vec::new();
            let rd = match std::fs::read_dir(&cur) {
                Ok(rd) => rd,
                Err(_) => continue,
            };
            for de in rd.flatten() {
                let Ok(md) = de.metadata() else { continue };
                if md.file_type().is_symlink() {
                    continue; // never follow symlinks inside the archive
                }
                let name = de.file_name().to_string_lossy().to_string();
                let child_arc = format!("{cur_arc}/{name}");
                children.push((de.path(), child_arc, md.is_dir()));
            }
            children.sort_by(|a, b| a.1.cmp(&b.1));
            for (path, child_arc, is_dir) in children {
                if is_dir {
                    stack.push((path, child_arc));
                } else {
                    let res = self.add_file(&path, &child_arc);
                    if res.is_err() {
                        continue; // unreadable file: skipped like v1
                    }
                }
            }
        }
        Ok(())
    }

    fn add_file(&mut self, abs: &Path, arc: &str) -> std::io::Result<()> {
        let md = std::fs::metadata(abs)?;
        let size = md.len();
        let mtime = md
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let (time, date) = dos_datetime(mtime);
        let zip64 = size > 0xFFFF_FFFF;
        let store = abs
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| super::STORE_EXTS.contains(&e.to_ascii_lowercase().as_str()))
            .unwrap_or(false);
        let method: u16 = if store { 0 } else { 8 };
        let version: u16 = if zip64 { 45 } else { 20 };
        let name_bytes = arc.as_bytes();
        // local header (record the offset BEFORE writing the header)
        let offset = self.out.pos();
        self.out.write(&put32(0x0403_4b50))?;
        self.out.write(&put16(version))?;
        self.out.write(&put16(0x0808))?; // data descriptor + UTF-8 names
        self.out.write(&put16(method))?;
        self.out.write(&put16(time))?;
        self.out.write(&put16(date))?;
        self.out.write(&put32(0))?; // crc (in descriptor)
        self.out.write(&put32(0))?; // comp size (in descriptor)
        self.out
            .write(&put32(if zip64 { 0xFFFF_FFFF } else { size as u32 }))?;
        self.out.write(&put16(name_bytes.len() as u16))?;
        let extra: Vec<u8> = if zip64 {
            let mut e = Vec::with_capacity(20);
            e.extend_from_slice(&put16(0x0001));
            e.extend_from_slice(&put16(16));
            e.extend_from_slice(&put64(size)); // uncompressed
            e.extend_from_slice(&put64(0)); // compressed (unknown yet)
            e
        } else {
            Vec::new()
        };
        self.out.write(&put16(extra.len() as u16))?;
        self.out.write(name_bytes)?;
        self.out.write(&extra)?;

        let mut crc = crc32fast::Hasher::new();
        let mut comp: u64 = 0;
        let mut fh = std::fs::File::open(abs)?;
        let mut raw = [0u8; super::CHUNK];
        let mut deflate: Option<flate2::write::DeflateEncoder<Vec<u8>>> = if store {
            None
        } else {
            Some(flate2::write::DeflateEncoder::new(
                Vec::new(),
                flate2::Compression::fast(),
            ))
        };
        loop {
            let n = read_full(&mut fh, &mut raw)?;
            if n == 0 {
                break;
            }
            let block = &raw[..n];
            crc.update(block);
            match deflate.as_mut() {
                None => {
                    self.out.write(block)?;
                    comp += n as u64;
                }
                Some(enc) => {
                    enc.write_all(block)?;
                }
            }
        }
        if let Some(enc) = deflate.take() {
            let deflated = enc.finish()?;
            // emit in bounded chunks so huge deflate output cannot balloon memory
            for piece in deflated.chunks(super::CHUNK) {
                self.out.write(piece)?;
            }
            comp = deflated.len() as u64;
        }
        // data descriptor
        let crc_value = crc.finalize();
        self.out.write(&put32(0x0807_4b50))?;
        self.out.write(&put32(crc_value))?;
        if zip64 {
            self.out.write(&put64(comp))?;
            self.out.write(&put64(size))?;
        } else {
            self.out.write(&put32(comp as u32))?;
            self.out.write(&put32(size as u32))?;
        }
        self.central.push(CentralRecord {
            name: arc.to_string(),
            method,
            time,
            date,
            crc: crc_value,
            comp,
            uncomp: size,
            offset,
        });
        Ok(())
    }

    fn finish(mut self) -> std::io::Result<()> {
        let cd_offset = self.out.pos();
        let mut cd_size: u64 = 0;
        for rec in &self.central {
            let entry_zip64 =
                rec.uncomp > 0xFFFF_FFFF || rec.comp > 0xFFFF_FFFF || rec.offset > 0xFFFF_FFFF;
            let version: u16 = if entry_zip64 { 45 } else { 20 };
            let name_bytes = rec.name.as_bytes();
            let mut extra: Vec<u8> = Vec::new();
            if entry_zip64 {
                let mut fields: Vec<u8> = Vec::new();
                if rec.uncomp > 0xFFFF_FFFF || rec.comp > 0xFFFF_FFFF {
                    fields.extend_from_slice(&put64(rec.uncomp));
                    fields.extend_from_slice(&put64(rec.comp));
                }
                if rec.offset > 0xFFFF_FFFF {
                    fields.extend_from_slice(&put64(rec.offset));
                }
                extra.extend_from_slice(&put16(0x0001));
                extra.extend_from_slice(&put16(fields.len() as u16));
                extra.extend_from_slice(&fields);
            }
            self.out.write(&put32(0x0201_4b50))?;
            self.out.write(&put16((3 << 8) | version))?; // made by: unix, 2.0/4.5
            self.out.write(&put16(version))?;
            self.out.write(&put16(0x0808))?;
            self.out.write(&put16(rec.method))?;
            self.out.write(&put16(rec.time))?;
            self.out.write(&put16(rec.date))?;
            self.out.write(&put32(rec.crc))?;
            self.out.write(&put32(min32(rec.comp)))?;
            self.out.write(&put32(min32(rec.uncomp)))?;
            self.out.write(&put16(name_bytes.len() as u16))?;
            self.out.write(&put16(extra.len() as u16))?;
            self.out.write(&put16(0))?; // comment len
            self.out.write(&put16(0))?; // disk start
            self.out.write(&put16(0))?; // internal attrs
            self.out.write(&put32((0o100644u32) << 16))?; // external attrs
            self.out.write(&put32(min32(rec.offset)))?;
            self.out.write(name_bytes)?;
            self.out.write(&extra)?;
            cd_size += 46 + name_bytes.len() as u64 + extra.len() as u64;
        }
        let entries = self.central.len() as u64;
        let zip64_eocd = entries > 0xFFFF || cd_offset > 0xFFFF_FFFF || cd_size > 0xFFFF_FFFF;
        if zip64_eocd {
            let z64_offset = self.out.pos();
            self.out.write(&put32(0x0606_4b50))?;
            self.out.write(&put64(44))?; // size of zip64 EOCD record remainder
            self.out.write(&put16((3 << 8) | 45))?; // made by
            self.out.write(&put16(45))?; // needed
            self.out.write(&put32(0))?; // this disk
            self.out.write(&put32(0))?; // cd disk
            self.out.write(&put64(entries))?;
            self.out.write(&put64(entries))?;
            self.out.write(&put64(cd_size))?;
            self.out.write(&put64(cd_offset))?;
            // locator
            self.out.write(&put32(0x0706_4b50))?;
            self.out.write(&put32(0))?; // disk with the zip64 EOCD
            self.out.write(&put64(z64_offset))?;
            self.out.write(&put32(1))?; // total disks
        }
        self.out.write(&put32(0x0605_4b50))?;
        self.out.write(&put16(0))?;
        self.out.write(&put16(0))?;
        if entries > 0xFFFF {
            self.out.write(&put16(0xFFFF))?;
            self.out.write(&put16(0xFFFF))?;
        } else {
            self.out.write(&put16(entries as u16))?;
            self.out.write(&put16(entries as u16))?;
        }
        self.out.write(&put32(min32(cd_size)))?;
        self.out.write(&put32(min32(cd_offset)))?;
        self.out.write(&put16(0))?; // comment len
        self.out.flush_buf()?;
        Ok(())
    }
}

fn min32(v: u64) -> u32 {
    v.min(0xFFFF_FFFF) as u32
}

fn read_full<R: std::io::Read>(fh: &mut R, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut total = 0usize;
    while total < buf.len() {
        match fh.read(&mut buf[total..]) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(total)
}

fn unique_arc(name: &str, seen: &mut std::collections::HashSet<String>) -> String {
    if seen.insert(name.to_string()) {
        return name.to_string();
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    for i in 1.. {
        let cand = format!("{stem} ({i}){ext}");
        if seen.insert(cand.clone()) {
            return cand;
        }
    }
    unreachable!()
}

/// Produce a zip on a background thread, streaming ~256 KiB chunks.
/// Returns the chunk receiver plus the download file name.
pub fn zip_stream(
    spec: ZipSpec,
) -> FResult<(
    tokio::sync::mpsc::Receiver<std::io::Result<Vec<u8>>>,
    String,
)> {
    let ZipSpec { root, rels, rel } = spec;
    // resolve members up front so path errors surface before the stream starts
    let mut members: Vec<(PathBuf, String)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut zipname = String::new();
    if let Some(rels) = rels {
        for r in rels {
            let p = resolve(&root, Some(&r), true)?;
            let base = p
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "moob".into());
            zipname = base.clone();
            members.push((p, unique_arc(&base, &mut seen)));
        }
    } else {
        let r = rel.unwrap_or_default();
        let p = resolve(&root, Some(&r), true)?;
        let base = p
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "moob".into());
        zipname = base.clone();
        members.push((p, unique_arc(&base, &mut seen)));
    }
    if members.len() > 1 {
        zipname = "moob".into();
    }
    if zipname.is_empty() {
        zipname = "moob".into();
    }
    let zipname = format!("{zipname}.zip");

    let (tx, rx) = tokio::sync::mpsc::channel::<std::io::Result<Vec<u8>>>(4);
    std::thread::spawn(move || {
        let mut zipper = Zipper {
            out: Out::new(tx.clone()),
            central: Vec::new(),
        };
        for (abs, arc) in members {
            if abs.is_dir() {
                let _ = zipper.add_dir_entry(&abs, &arc);
            } else {
                let _ = zipper.add_file(&abs, &arc);
            }
        }
        let _ = zipper.finish();
        drop(tx);
    });
    Ok((rx, zipname))
}
