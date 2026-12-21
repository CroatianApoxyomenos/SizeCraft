//! Scan by reading the NTFS master file table directly ("MFT scan").
//! One sequential read of `$MFT` replaces a listing call per folder. Needs
//! administrator rights (raw volume access) and works on local NTFS volumes only.
//!
//! The parsing functions are platform independent so they can be tested;
//! only `scan_volume` touches the disk.

use crate::format::wildcard;
use crate::node::{Node, SortKey, attr};
use crate::scan::{ScanOptions, ScanProgress};

const ATTR_STANDARD_INFORMATION: u32 = 0x10;
const ATTR_FILE_NAME: u32 = 0x30;
const ATTR_DATA: u32 = 0x80;
const ATTR_END: u32 = 0xFFFF_FFFF;
const ROOT: usize = 5;
/// Records below this are NTFS metafiles ($MFT, $Bitmap, …), hidden from listings.
const FIRST_USER_RECORD: usize = 24;
const NAMESPACE_DOS: u8 = 2;

fn u16_at(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}
fn u64_at(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}

/// FILETIME to Unix seconds.
fn unix(t: u64) -> i64 {
    if t == 0 { 0 } else { (t as i64 - 116_444_736_000_000_000) / 10_000_000 }
}

/// Applies the update sequence array: the last two bytes of every 512-byte
/// stride were replaced on disk by a check value. False if the record is torn.
pub fn fixup(rec: &mut [u8]) -> bool {
    if rec.len() < 48 || &rec[0..4] != b"FILE" {
        return false;
    }
    let (off, count) = (u16_at(rec, 4) as usize, u16_at(rec, 6) as usize);
    if count == 0 || off + count * 2 > rec.len() || (count - 1) * 512 > rec.len() {
        return false;
    }
    let check = [rec[off], rec[off + 1]];
    for i in 1..count {
        let end = i * 512 - 2;
        if rec[end..end + 2] != check {
            return false;
        }
        rec[end] = rec[off + i * 2];
        rec[end + 1] = rec[off + i * 2 + 1];
    }
    true
}

/// Decodes a non-resident attribute's mapping pairs into (LCN, clusters).
/// Sparse runs get LCN -1. None if the encoding is malformed.
pub fn data_runs(mut b: &[u8]) -> Option<Vec<(i64, u64)>> {
    let mut out = Vec::new();
    let mut lcn = 0i64;
    while let Some(&h) = b.first() {
        if h == 0 {
            break;
        }
        let (ls, os) = ((h & 0xF) as usize, (h >> 4) as usize);
        if ls == 0 || ls > 8 || os > 8 || b.len() < 1 + ls + os {
            return None;
        }
        let mut len = 0u64;
        for i in 0..ls {
            len |= (b[1 + i] as u64) << (8 * i);
        }
        if os == 0 {
            out.push((-1, len));
        } else {
            let mut d = 0i64;
            for i in 0..os {
                d |= (b[1 + ls + i] as i64) << (8 * i);
            }
            let shift = 64 - 8 * os as u32;
            lcn += (d << shift) >> shift; // sign-extend
            out.push((lcn, len));
        }
        b = &b[1 + ls + os..];
    }
    Some(out)
}

/// What the scan needs from one file record (merged with its extension records).
#[derive(Default, Clone)]
pub struct Rec {
    pub in_use: bool,
    pub is_dir: bool,
    pub seq: u16,
    /// (parent record, parent sequence, name), DOS short names left out.
    pub names: Vec<(u64, u16, String)>,
    pub size: u64,
    pub alloc: u64,
    /// Allocation of named data streams of at least one cluster.
    pub ads: u64,
    /// Allocation of the `WofCompressedData` stream (Windows-compressed files).
    pub wof: u64,
    pub attrs: u32,
    pub created: i64,
    pub modified: i64,
    pub accessed: i64,
}

/// Parses one fixed-up record into `recs` (at its base record's index).
pub fn parse_record(rec: &[u8], recno: usize, cluster: u64, recs: &mut [Rec]) {
    let flags = u16_at(rec, 0x16);
    if flags & 1 == 0 {
        return;
    }
    let base = (u64_at(rec, 0x20) & 0xFFFF_FFFF_FFFF) as usize;
    let target = if base != 0 { base } else { recno };
    if target >= recs.len() {
        return;
    }
    let r = &mut recs[target];
    if base == 0 {
        r.in_use = true;
        r.is_dir = flags & 2 != 0;
        r.seq = u16_at(rec, 0x10);
    }
    let mut off = u16_at(rec, 0x14) as usize;
    while off + 16 <= rec.len() {
        let ty = u32_at(rec, off);
        if ty == ATTR_END {
            break;
        }
        let len = u32_at(rec, off + 4) as usize;
        if len < 16 || off + len > rec.len() {
            break;
        }
        let a = &rec[off..off + len];
        let non_resident = a[8] != 0;
        let named = a[9] != 0;
        if !non_resident && len >= 0x18 {
            let vlen = u32_at(a, 0x10) as usize;
            let voff = u16_at(a, 0x14) as usize;
            if voff + vlen <= a.len() {
                let v = &a[voff..voff + vlen];
                match ty {
                    ATTR_STANDARD_INFORMATION if v.len() >= 0x24 => {
                        r.created = unix(u64_at(v, 0));
                        r.modified = unix(u64_at(v, 8));
                        r.accessed = unix(u64_at(v, 0x18));
                        r.attrs = u32_at(v, 0x20);
                    }
                    ATTR_FILE_NAME if v.len() >= 0x42 => {
                        let n = v[0x40] as usize;
                        if v[0x41] != NAMESPACE_DOS && v.len() >= 0x42 + n * 2 {
                            let pref = u64_at(v, 0);
                            let w: Vec<u16> = (0..n).map(|i| u16_at(v, 0x42 + i * 2)).collect();
                            r.names.push((pref & 0xFFFF_FFFF_FFFF, (pref >> 48) as u16, String::from_utf16_lossy(&w)));
                        }
                    }
                    ATTR_DATA if !named => {
                        r.size = vlen as u64;
                        r.alloc = 0; // resident data lives in the record itself
                    }
                    _ => {}
                }
            }
        } else if non_resident && ty == ATTR_DATA && len >= 0x40 && u64_at(a, 0x10) == 0 {
            // Sizes are only valid in the extent that starts at VCN 0.
            let aflags = u16_at(a, 0x0C);
            let alloc = if aflags & (0x0001 | 0x8000) != 0 && len >= 0x48 { u64_at(a, 0x40) } else { u64_at(a, 0x28) };
            if named {
                if alloc >= cluster {
                    r.ads += alloc;
                }
                let (nl, no) = (a[9] as usize, u16_at(a, 0x0A) as usize);
                if no + nl * 2 <= a.len() {
                    let w: Vec<u16> = (0..nl).map(|i| u16_at(a, no + i * 2)).collect();
                    if String::from_utf16_lossy(&w) == "WofCompressedData" {
                        r.wof = alloc;
                    }
                }
            } else {
                r.size = u64_at(a, 0x30);
                r.alloc = alloc;
            }
        }
        off += len;
    }
}

/// Attributes as a directory listing shows them. The WOF filter driver hides
/// the sparse and reparse-point bits of Windows-compressed files.
fn attrs(r: &Rec) -> u32 {
    let mut a = r.attrs | if r.is_dir { attr::DIRECTORY } else { 0 };
    if r.wof > 0 {
        a &= !(attr::SPARSE | attr::REPARSE_POINT);
    }
    a
}

/// Builds the folder tree below record `root` from parsed records.
pub fn build_tree(recs: &[Rec], root: usize, cluster: u64, opts: &ScanOptions) -> Node {
    let mut kids: Vec<Vec<(u32, u32)>> = vec![Vec::new(); recs.len()];
    for (i, r) in recs.iter().enumerate() {
        if !r.in_use || (i < FIRST_USER_RECORD && i != ROOT) {
            continue;
        }
        for (k, (parent, pseq, _)) in r.names.iter().enumerate() {
            let p = *parent as usize;
            if p != i && p < recs.len() && recs[p].in_use && recs[p].is_dir && recs[p].seq == *pseq {
                kids[p].push((i as u32, k as u32));
            }
        }
    }
    fn node(recs: &[Rec], kids: &[Vec<(u32, u32)>], i: usize, name: &str, cluster: u64, opts: &ScanOptions) -> Node {
        let r = &recs[i];
        let mut n = Node {
            name: name.to_string(),
            is_dir: r.is_dir,
            modified: r.modified,
            created: r.created,
            accessed: r.accessed,
            attributes: attrs(r),
            file_id: i as u64 | (r.seq as u64) << 48,
            newest: r.modified,
            ..Default::default()
        };
        if r.is_dir {
            for &(c, k) in &kids[i] {
                let cname = &recs[c as usize].names[k as usize].2;
                if !opts.exclude.iter().any(|p| wildcard(p, cname)) {
                    n.children.push(node(recs, kids, c as usize, cname, cluster, opts));
                }
            }
        } else {
            // Same fix-up as the listing scan: a zero allocation for a non-empty,
            // online file that is not sparse+reparse is replaced by GetCompressedFileSizeW,
            // which for Windows-compressed (WOF) files is the WofCompressedData stream.
            let sparse_reparse = attrs(r) & (attr::SPARSE | attr::REPARSE_POINT) == attr::SPARSE | attr::REPARSE_POINT;
            let mut a = r.alloc;
            if a == 0 && r.size != 0 && r.attrs & attr::OFFLINE == 0 && !sparse_reparse && !opts.skip_allocation_fixup {
                a = r.wof;
            }
            if a > 0 && a < cluster {
                a = 0;
            }
            if opts.track_hard_links_and_ads {
                // shortcut: the compressed-size adjustment of `streams_and_links` is not applied here.
                a += r.ads;
                if r.names.len() > 1 {
                    a /= r.names.len() as u64;
                }
            }
            n.size = r.size;
            n.allocated = a;
            n.files = 1;
        }
        n
    }
    let mut t = node(recs, &kids, root, "", cluster, opts);
    t.recompute();
    t
}

#[cfg(windows)]
pub use win::scan_volume;

#[cfg(not(windows))]
pub fn scan_volume(_path: &std::path::Path, _opts: &ScanOptions, _progress: &ScanProgress) -> std::io::Result<Node> {
    Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "MFT scan needs Windows"))
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::FileExt;
    use std::os::windows::io::FromRawHandle;
    use std::path::Path;
    use std::sync::atomic::Ordering::Relaxed;
    use windows_sys::Win32::Foundation::{GENERIC_READ, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, GetVolumeNameForVolumeMountPointW, GetVolumePathNameW,
        OPEN_EXISTING,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Ioctl::FSCTL_GET_NTFS_VOLUME_DATA;

    #[repr(C, align(4096))]
    struct Page([u8; 4096]);

    /// Sector-aligned read buffer.
    struct Buf(Vec<Page>);
    impl Buf {
        fn new(bytes: usize) -> Self {
            Buf((0..bytes.div_ceil(4096)).map(|_| Page([0; 4096])).collect())
        }
        fn bytes(&mut self) -> &mut [u8] {
            // SAFETY: Page is plain bytes with no padding.
            unsafe { std::slice::from_raw_parts_mut(self.0.as_mut_ptr().cast(), self.0.len() * 4096) }
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        std::ffi::OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }
    fn from_wide(b: &[u16]) -> String {
        String::from_utf16_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())])
    }

    /// Scans the folder `path` by reading its volume's MFT.
    pub fn scan_volume(path: &Path, opts: &ScanOptions, progress: &ScanProgress) -> io::Result<Node> {
        let target = std::path::absolute(path)?.to_string_lossy().into_owned();
        let mut mount = [0u16; 1024];
        if unsafe { GetVolumePathNameW(wide(&target).as_ptr(), mount.as_mut_ptr(), 1024) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let mount = from_wide(&mount); // "C:\" or a mounted folder
        let mut vol = [0u16; 128];
        if unsafe { GetVolumeNameForVolumeMountPointW(wide(&mount).as_ptr(), vol.as_mut_ptr(), 128) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let device = from_wide(&vol).trim_end_matches('\\').to_string(); // \\?\Volume{…}
        let h = unsafe {
            CreateFileW(wide(&device).as_ptr(), GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(),
                OPEN_EXISTING, 0, std::ptr::null_mut())
        };
        if h == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: we own the handle; File closes it.
        let file = unsafe { std::fs::File::from_raw_handle(h) };

        let mut vd = [0u8; 128];
        let mut ret = 0u32;
        let ok = unsafe {
            DeviceIoControl(h, FSCTL_GET_NTFS_VOLUME_DATA, std::ptr::null(), 0, vd.as_mut_ptr().cast(), vd.len() as u32,
                &mut ret, std::ptr::null_mut())
        };
        if ok == 0 {
            return Err(io::Error::other("not an NTFS volume"));
        }
        let cluster = u32_at(&vd, 44) as u64;
        let rec_size = u32_at(&vd, 48) as usize;
        let mft_valid = u64_at(&vd, 56);
        let mft_lcn = u64_at(&vd, 64);
        if cluster == 0 || rec_size < 1024 || rec_size > 4096 {
            return Err(io::Error::other("unexpected NTFS geometry"));
        }

        // Record 0 describes $MFT itself: its unnamed $DATA runs give where the table lives.
        let mut first = Buf::new(rec_size.max(4096));
        read_at(&file, first.bytes(), mft_lcn * cluster)?;
        let rec0 = &mut first.bytes()[..rec_size];
        if !fixup(rec0) {
            return Err(io::Error::other("$MFT record 0 is damaged"));
        }
        let runs = mft_runs(rec0).ok_or_else(|| io::Error::other("cannot decode $MFT runs"))?;
        let mapped: u64 = runs.iter().map(|r| r.1).sum::<u64>() * cluster;
        if mapped < mft_valid {
            // shortcut: $MFT extents listed through an $ATTRIBUTE_LIST are not followed; such a heavily
            // fragmented MFT falls back to the normal scan.
            return Err(io::Error::other("$MFT is too fragmented for the MFT scan"));
        }

        let total = (mft_valid / rec_size as u64) as usize;
        let mut recs = vec![Rec::default(); total];
        const CHUNK: usize = 4 << 20;
        let mut buf = Buf::new(CHUNK);
        let mut vbytes = 0u64; // bytes of $MFT done
        'runs: for &(lcn, len) in &runs {
            let mut pos = lcn as u64 * cluster;
            let mut left = (len * cluster).min(mft_valid - vbytes);
            while left > 0 {
                if progress.cancelled() {
                    return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
                }
                let n = (left as usize).min(CHUNK);
                let b = &mut buf.bytes()[..n.div_ceil(4096) * 4096];
                read_at(&file, b, pos)?;
                for (k, rec) in b[..n].chunks_exact_mut(rec_size).enumerate() {
                    let recno = (vbytes / rec_size as u64) as usize + k;
                    if recno < total && fixup(rec) {
                        parse_record(rec, recno, cluster, &mut recs);
                    }
                }
                vbytes += n as u64;
                pos += n as u64;
                left -= n as u64;
                progress.bytes.store(vbytes, Relaxed);
                if let Ok(mut c) = progress.current.try_lock() {
                    *c = format!("Reading MFT of {mount}: {} of {} MB", vbytes >> 20, mft_valid >> 20);
                }
                if vbytes >= mft_valid {
                    break 'runs;
                }
            }
        }

        let mut tree = build_tree(&recs, ROOT, cluster, opts);
        let rest = target.get(mount.len()..).unwrap_or("");
        let parts: Vec<&str> = rest.split('\\').filter(|s| !s.is_empty()).collect();
        if !parts.is_empty() {
            tree = tree.find(&parts).cloned().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, target.clone()))?;
        }
        tree.name = target;
        tree.is_dir = true;
        tree.recompute();
        progress.files.store(tree.files, Relaxed);
        progress.dirs.store(tree.dirs, Relaxed);
        progress.bytes.store(tree.size, Relaxed);
        tree.sort(SortKey::Size);
        Ok(tree)
    }

    /// Fills `buf` from the volume at `pos` (sector-aligned).
    fn read_at(file: &std::fs::File, buf: &mut [u8], mut pos: u64) -> io::Result<()> {
        let mut done = 0;
        while done < buf.len() {
            let n = file.seek_read(&mut buf[done..], pos)?;
            if n == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            done += n;
            pos += n as u64;
        }
        Ok(())
    }

    /// Runs of the unnamed $DATA attribute in record 0.
    fn mft_runs(rec: &[u8]) -> Option<Vec<(i64, u64)>> {
        let mut off = u16_at(rec, 0x14) as usize;
        while off + 16 <= rec.len() {
            let ty = u32_at(rec, off);
            let len = u32_at(rec, off + 4) as usize;
            if ty == ATTR_END || len < 16 || off + len > rec.len() {
                return None;
            }
            let a = &rec[off..off + len];
            if ty == ATTR_DATA && a[8] != 0 && a[9] == 0 {
                let ro = u16_at(a, 0x20) as usize;
                return data_runs(&a[ro..]).filter(|r| r.iter().all(|x| x.0 >= 0));
            }
            off += len;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_decode_with_negative_offsets() {
        // 0x21: 1-byte length, 2-byte offset. Second run goes back 0x10 clusters.
        let b = [0x21, 0x08, 0x00, 0x01, 0x11, 0x04, 0xF0, 0x01, 0x02, 0x00];
        assert_eq!(data_runs(&b).unwrap(), vec![(0x100, 8), (0xF0, 4), (-1, 2)]);
    }

    #[test]
    fn fixup_restores_sector_ends() {
        let mut r = vec![0u8; 1024];
        r[0..4].copy_from_slice(b"FILE");
        r[4] = 0x30; // USA at 0x30, 3 entries: check value + 2 sectors
        r[6] = 3;
        r[0x30..0x36].copy_from_slice(&[0xAB, 0xCD, 0x11, 0x22, 0x33, 0x44]);
        r[510..512].copy_from_slice(&[0xAB, 0xCD]);
        r[1022..1024].copy_from_slice(&[0xAB, 0xCD]);
        assert!(fixup(&mut r));
        assert_eq!((&r[510..512], &r[1022..1024]), (&[0x11, 0x22][..], &[0x33, 0x44][..]));
        r[510] = 0; // torn write
        r[511] = 0;
        assert!(!fixup(&mut r));
    }

    /// Compares an MFT scan with the normal scan. Needs administrator rights.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn mft_matches_listing_scan() {
        let p = std::path::Path::new(r"C:\Program Files\Git");
        let a = crate::scan::scan(p, &ScanOptions::default(), &ScanProgress::default());
        let b = scan_volume(p, &ScanOptions::default(), &ScanProgress::default()).unwrap();
        assert_eq!((a.size, a.allocated, a.files, a.dirs), (b.size, b.allocated, b.files, b.dirs));
    }
}
