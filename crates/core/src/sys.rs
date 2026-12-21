//! Platform layer: directory listing with allocation sizes, cluster size,
//! compressed size.

use std::io;
use std::path::Path;

#[derive(Debug, Clone, Default)]
pub struct RawEntry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    /// Allocation size as reported by the directory listing.
    pub alloc: i64,
    pub attrs: u32,
    pub created: i64,
    pub modified: i64,
    pub accessed: i64,
    pub file_id: u64,
}

#[cfg(windows)]
pub use win::*;

/// A drive for the overview: `C:\\`, its label, kind and space.
#[derive(Debug, Clone)]
pub struct DriveInfo {
    pub root: String,
    pub label: String,
    pub kind: &'static str,
    pub file_system: String,
    pub total: u64,
    pub free: u64,
}

/// Deletes files and folders for good (no Recycle Bin). A junction or symlink
/// is removed itself, never what it points to. Read-only files are made
/// writable first. Keeps going after errors and returns the items that failed.
pub fn delete_permanently(paths: &[String]) -> Vec<(String, io::Error)> {
    fn is_link(md: &std::fs::Metadata) -> bool {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            md.file_attributes() & crate::attr::REPARSE_POINT != 0
        }
        #[cfg(not(windows))]
        md.file_type().is_symlink()
    }
    fn remove_file(p: &Path) -> io::Result<()> {
        match std::fs::remove_file(p) {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                let mut perm = std::fs::symlink_metadata(p)?.permissions();
                if !perm.readonly() {
                    return Err(e);
                }
                #[allow(clippy::permissions_set_readonly_false)]
                perm.set_readonly(false);
                std::fs::set_permissions(p, perm)?;
                std::fs::remove_file(p)
            }
            r => r,
        }
    }
    fn go(p: &Path, failed: &mut Vec<(String, io::Error)>) {
        let md = match std::fs::symlink_metadata(p) {
            Ok(m) => m,
            Err(e) => return failed.push((p.to_string_lossy().into_owned(), e)),
        };
        #[cfg(windows)]
        let dir_entry = {
            use std::os::windows::fs::MetadataExt;
            md.file_attributes() & crate::attr::DIRECTORY != 0
        };
        #[cfg(not(windows))]
        let dir_entry = md.is_dir();
        let r = if is_link(&md) {
            // the link only, never its target
            if dir_entry { std::fs::remove_dir(p) } else { std::fs::remove_file(p) }
        } else if !dir_entry {
            remove_file(p)
        } else {
            match std::fs::read_dir(p) {
                Ok(rd) => {
                    for e in rd.flatten() {
                        go(&e.path(), failed);
                    }
                    std::fs::remove_dir(p)
                }
                Err(e) => Err(e),
            }
        };
        if let Err(e) = r {
            failed.push((p.to_string_lossy().into_owned(), e));
        }
    }
    let mut failed = Vec::new();
    for p in paths {
        go(Path::new(p), &mut failed);
    }
    failed
}

#[cfg(not(windows))]
pub use portable::*;

#[cfg(windows)]
mod win {
    use super::*;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_NO_MORE_FILES, GetLastError, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_ID_BOTH_DIR_INFO, FILE_LIST_DIRECTORY,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FileIdBothDirectoryInfo,
        FileIdBothDirectoryRestartInfo, GetCompressedFileSizeW, GetDiskFreeSpaceW,
        GetFileInformationByHandleEx, GetVolumeInformationW, GetVolumePathNameW, OPEN_EXISTING,
    };

    /// FILETIME (100 ns since 1601) to Unix seconds.
    fn filetime(t: i64) -> i64 {
        if t <= 0 { 0 } else { (t - 116_444_736_000_000_000) / 10_000_000 }
    }

    /// Wide, NUL-terminated path with the `\\?\` prefix so long paths work.
    pub fn api_path(path: &Path) -> Vec<u16> {
        let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        let s = abs.as_os_str().to_string_lossy();
        let long = if s.starts_with(r"\\?\") || s.starts_with(r"\\.\") {
            s.into_owned()
        } else if let Some(unc) = s.strip_prefix(r"\\") {
            format!(r"\\?\UNC\{unc}")
        } else {
            format!(r"\\?\{s}")
        };
        std::ffi::OsStr::new(&long).encode_wide().chain(Some(0)).collect()
    }

    struct Handle(windows_sys::Win32::Foundation::HANDLE);
    impl Drop for Handle {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }

    /// Lists a directory in one handle, with allocation sizes and file ids.
    pub fn read_dir(path: &Path) -> io::Result<Vec<RawEntry>> {
        let wpath = api_path(path);
        let h = unsafe {
            CreateFileW(
                wpath.as_ptr(),
                FILE_LIST_DIRECTORY,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS,
                std::ptr::null_mut(),
            )
        };
        if h == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let h = Handle(h);
        // u64 storage keeps the buffer 8-byte aligned for the records.
        let mut buf = vec![0u64; 64 * 1024 / 8];
        let mut out = Vec::new();
        let mut class = FileIdBothDirectoryRestartInfo;
        loop {
            let ok = unsafe {
                GetFileInformationByHandleEx(
                    h.0,
                    class,
                    buf.as_mut_ptr().cast(),
                    (buf.len() * 8) as u32,
                )
            };
            if ok == 0 {
                let err = unsafe { GetLastError() };
                if err == ERROR_NO_MORE_FILES {
                    break;
                }
                return Err(io::Error::from_raw_os_error(err as i32));
            }
            class = FileIdBothDirectoryInfo;
            let base = buf.as_ptr().cast::<u8>();
            let mut off = 0usize;
            loop {
                // SAFETY: the API wrote a chain of records inside `buf`.
                let rec = unsafe { &*(base.add(off) as *const FILE_ID_BOTH_DIR_INFO) };
                let name_ptr = unsafe {
                    base.add(off + std::mem::offset_of!(FILE_ID_BOTH_DIR_INFO, FileName))
                } as *const u16;
                let name_len = rec.FileNameLength as usize / 2;
                let name =
                    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(name_ptr, name_len) });
                if name != "." && name != ".." {
                    let attrs = rec.FileAttributes;
                    out.push(RawEntry {
                        name,
                        is_dir: attrs & crate::attr::DIRECTORY != 0,
                        size: rec.EndOfFile.max(0) as u64,
                        alloc: rec.AllocationSize,
                        attrs,
                        created: filetime(rec.CreationTime),
                        modified: filetime(rec.LastWriteTime),
                        accessed: filetime(rec.LastAccessTime),
                        file_id: rec.FileId as u64,
                    });
                }
                if rec.NextEntryOffset == 0 {
                    break;
                }
                off += rec.NextEntryOffset as usize;
            }
        }
        Ok(out)
    }

    /// Cluster size of the volume holding `path`:
    /// sectors × bytes per sector, bytes per sector on CDFS, 4096 when unknown
    /// or implausible.
    pub fn cluster_size(path: &Path) -> u64 {
        let wpath = api_path(path);
        let mut root = [0u16; 1024];
        if unsafe { GetVolumePathNameW(wpath.as_ptr(), root.as_mut_ptr(), root.len() as u32) } == 0 {
            return 4096;
        }
        let (mut spc, mut bps, mut free, mut total) = (0u32, 0u32, 0u32, 0u32);
        if unsafe { GetDiskFreeSpaceW(root.as_ptr(), &mut spc, &mut bps, &mut free, &mut total) } == 0 {
            return 4096;
        }
        let mut fs = [0u16; 64];
        let ok = unsafe {
            GetVolumeInformationW(
                root.as_ptr(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                fs.as_mut_ptr(),
                fs.len() as u32,
            )
        };
        let fs_name = if ok != 0 {
            let n = fs.iter().position(|&c| c == 0).unwrap_or(fs.len());
            String::from_utf16_lossy(&fs[..n])
        } else {
            String::new()
        };
        let v = if fs_name.eq_ignore_ascii_case("CDFS") { bps as u64 } else { spc as u64 * bps as u64 };
        if v == 0 || v > 0x200_0000 { 4096 } else { v }
    }

    /// Local-time offset in seconds at the given Unix time, with that date's
    /// daylight-saving rule (`SystemTimeToTzSpecificLocalTime`).
    pub fn utc_offset(secs: i64) -> i64 {
        use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
        use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime};
        let t = (secs * 10_000_000 + 116_444_736_000_000_000) as u64;
        let ft = FILETIME { dwLowDateTime: t as u32, dwHighDateTime: (t >> 32) as u32 };
        let (mut utc, mut local) = (unsafe { std::mem::zeroed::<SYSTEMTIME>() }, unsafe { std::mem::zeroed::<SYSTEMTIME>() });
        let mut out = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        unsafe {
            if FileTimeToSystemTime(&ft, &mut utc) == 0
                || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) == 0
                || SystemTimeToFileTime(&local, &mut out) == 0
            {
                return 0;
            }
        }
        let l = ((out.dwHighDateTime as u64) << 32 | out.dwLowDateTime as u64) as i64;
        (l - t as i64) / 10_000_000
    }

    /// Opens a file or folder for metadata queries only.
    fn open_meta(path: &Path, access: u32) -> Option<Handle> {
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        let wpath = api_path(path);
        let h = unsafe {
            CreateFileW(
                wpath.as_ptr(),
                access,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                std::ptr::null_mut(),
            )
        };
        (h != INVALID_HANDLE_VALUE).then_some(Handle(h))
    }

    /// Extra allocated bytes from alternate data streams and the hard-link
    /// count. None when the file can't be opened.
    pub fn streams_and_links(path: &Path, listed_alloc: i64, cluster: u64) -> Option<(u64, u32)> {
        use windows_sys::Win32::Foundation::ERROR_MORE_DATA;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_COMPRESSION_INFO, FILE_READ_ATTRIBUTES, FILE_STANDARD_INFO, FILE_STREAM_INFO,
            FileCompressionInfo, FileStandardInfo, FileStreamInfo,
        };
        let h = open_meta(path, FILE_READ_ATTRIBUTES)?;
        let mut extra = 0u64;
        if listed_alloc > 0 {
            let mut ci: FILE_COMPRESSION_INFO = unsafe { std::mem::zeroed() };
            let ok = unsafe {
                GetFileInformationByHandleEx(h.0, FileCompressionInfo, (&raw mut ci).cast(), size_of_val(&ci) as u32)
            };
            let c = ci.CompressedFileSize;
            if ok != 0 && ci.CompressionFormat == 0 && ci.CompressionUnitShift == 0 && c > 0
                && c as u64 % cluster == 0 && c != listed_alloc
            {
                extra += c as u64;
            }
        }
        let mut buf = vec![0u64; 0x10000 / 8];
        let ok = loop {
            let ok = unsafe {
                GetFileInformationByHandleEx(h.0, FileStreamInfo, buf.as_mut_ptr().cast(), (buf.len() * 8) as u32)
            };
            if ok == 0 && unsafe { GetLastError() } == ERROR_MORE_DATA {
                buf.resize(buf.len() + 0x8000 / 8, 0);
                continue;
            }
            break ok != 0;
        };
        if ok {
            let base = buf.as_ptr().cast::<u8>();
            let mut off = 0usize;
            let mut first = true;
            loop {
                // SAFETY: the API wrote a chain of FILE_STREAM_INFO records inside `buf`.
                let rec = unsafe { &*(base.add(off) as *const FILE_STREAM_INFO) };
                if !first && rec.StreamAllocationSize as u64 >= cluster {
                    extra += rec.StreamAllocationSize as u64;
                }
                first = false;
                if rec.NextEntryOffset == 0 {
                    break;
                }
                off += rec.NextEntryOffset as usize;
            }
        }
        let mut si: FILE_STANDARD_INFO = unsafe { std::mem::zeroed() };
        let ok = unsafe { GetFileInformationByHandleEx(h.0, FileStandardInfo, (&raw mut si).cast(), size_of_val(&si) as u32) };
        let links = if ok != 0 { si.NumberOfLinks.max(1) } else { 1 };
        Some((extra, links))
    }

    /// Owner SID of a file, as raw bytes.
    pub fn owner_sid(path: &Path) -> Option<Vec<u8>> {
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::Storage::FileSystem::READ_CONTROL;
        use windows_sys::Win32::Security::Authorization::{GetSecurityInfo, SE_FILE_OBJECT};
        use windows_sys::Win32::Security::{GetLengthSid, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID};
        let h = open_meta(path, READ_CONTROL)?;
        let mut sid: PSID = std::ptr::null_mut();
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        let err = unsafe {
            GetSecurityInfo(h.0, SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION, &mut sid, std::ptr::null_mut(),
                std::ptr::null_mut(), std::ptr::null_mut(), &mut sd)
        };
        if err != 0 {
            return None;
        }
        let out = (!sid.is_null()).then(|| unsafe {
            std::slice::from_raw_parts(sid as *const u8, GetLengthSid(sid) as usize).to_vec()
        });
        unsafe { LocalFree(sd) };
        out
    }

    /// "DOMAIN\\user" for a SID, or its S-1-… string when it can't be resolved.
    pub fn account_name(sid: &[u8]) -> String {
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
        use windows_sys::Win32::Security::LookupAccountSidW;
        let psid = sid.as_ptr() as *mut core::ffi::c_void;
        let (mut name, mut dom) = ([0u16; 256], [0u16; 256]);
        let (mut nl, mut dl, mut use_) = (256u32, 256u32, 0);
        let ok = unsafe {
            LookupAccountSidW(std::ptr::null(), psid, name.as_mut_ptr(), &mut nl, dom.as_mut_ptr(), &mut dl, &mut use_)
        };
        if ok != 0 {
            let n = String::from_utf16_lossy(&name[..nl as usize]);
            let d = String::from_utf16_lossy(&dom[..dl as usize]);
            return if d.is_empty() { n } else { format!("{d}\\{n}") };
        }
        let mut s: windows_sys::core::PWSTR = std::ptr::null_mut();
        if unsafe { ConvertSidToStringSidW(psid, &mut s) } == 0 {
            return "(unknown)".into();
        }
        let len = (0..).take_while(|&i| unsafe { *s.add(i) } != 0).count();
        let out = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(s, len) });
        unsafe { LocalFree(s.cast()) };
        out
    }

    /// Shell file operation with undo (Recycle Bin); `to` is the target folder for a move.
    fn shell_op(paths: &[String], to: Option<&str>, copy: bool) -> io::Result<()> {
        use windows_sys::Win32::UI::Shell::{
            FO_COPY, FO_DELETE, FO_MOVE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_WANTNUKEWARNING, SHFILEOPSTRUCTW,
            SHFileOperationW,
        };
        // The shell wants plain full paths in a double-NUL-terminated list.
        let list = |items: &mut dyn Iterator<Item = &str>| -> Vec<u16> {
            let mut v: Vec<u16> = Vec::new();
            for p in items {
                v.extend(std::ffi::OsStr::new(p).encode_wide());
                v.push(0);
            }
            v.push(0);
            v
        };
        let from = list(&mut paths.iter().map(String::as_str));
        let to_w = to.map(|t| list(&mut std::iter::once(t)));
        let mut op = SHFILEOPSTRUCTW {
            hwnd: std::ptr::null_mut(),
            wFunc: match (to, copy) {
                (None, _) => FO_DELETE,
                (Some(_), false) => FO_MOVE,
                (Some(_), true) => FO_COPY,
            },
            pFrom: from.as_ptr(),
            pTo: to_w.as_ref().map_or(std::ptr::null(), |v| v.as_ptr()),
            fFlags: (FOF_ALLOWUNDO | if to.is_some() { 0 } else { FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING }) as _,
            fAnyOperationsAborted: 0,
            hNameMappings: std::ptr::null_mut(),
            lpszProgressTitle: std::ptr::null(),
        };
        let r = unsafe { SHFileOperationW(&mut op) };
        if r != 0 {
            return Err(io::Error::other(format!("shell file operation failed (code {r:#x})")));
        }
        if op.fAnyOperationsAborted != 0 {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        Ok(())
    }

    /// Moves files or folders to the Recycle Bin.
    pub fn recycle(paths: &[String]) -> io::Result<()> {
        shell_op(paths, None, false)
    }

    /// Moves files or folders into `folder`, with the shell's own conflict prompts.
    pub fn move_to(paths: &[String], folder: &str) -> io::Result<()> {
        shell_op(paths, Some(folder), false)
    }

    /// Copies files or folders into `folder`, with the shell's own conflict prompts.
    pub fn copy_to(paths: &[String], folder: &str) -> io::Result<()> {
        shell_op(paths, Some(folder), true)
    }

    /// Reads a line from the console without showing it (for passwords).
    pub fn read_password() -> io::Result<String> {
        use windows_sys::Win32::System::Console::{ENABLE_ECHO_INPUT, GetConsoleMode, GetStdHandle, STD_INPUT_HANDLE, SetConsoleMode};
        let h = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
        let mut mode = 0;
        let console = unsafe { GetConsoleMode(h, &mut mode) } != 0;
        if console {
            unsafe { SetConsoleMode(h, mode & !ENABLE_ECHO_INPUT) };
        }
        let mut line = String::new();
        let r = io::stdin().read_line(&mut line);
        if console {
            unsafe { SetConsoleMode(h, mode) };
            eprintln!();
        }
        r.map(|_| line.trim_end_matches(['\r', '\n']).to_string())
    }

    /// Every drive letter with media in it, with its space.
    pub fn drives() -> Vec<DriveInfo> {
        use windows_sys::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives};
        let mask = unsafe { GetLogicalDrives() };
        let mut out = Vec::new();
        for i in 0..26u32 {
            if mask & (1 << i) == 0 {
                continue;
            }
            let root = format!("{}:\\", (b'A' + i as u8) as char);
            let w: Vec<u16> = root.encode_utf16().chain([0]).collect();
            let kind = match unsafe { GetDriveTypeW(w.as_ptr()) } {
                2 => "USB or removable drive",
                3 => "Local disk",
                4 => "Network drive",
                5 => "CD/DVD drive",
                6 => "RAM disk",
                _ => continue,
            };
            let (mut free, mut total) = (0u64, 0u64);
            if unsafe { GetDiskFreeSpaceExW(w.as_ptr(), &mut free, &mut total, std::ptr::null_mut()) } == 0 {
                continue; // no media, or not connected
            }
            let (mut label, mut fs) = ([0u16; 261], [0u16; 64]);
            let ok = unsafe {
                GetVolumeInformationW(w.as_ptr(), label.as_mut_ptr(), label.len() as u32, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), fs.as_mut_ptr(), fs.len() as u32)
            } != 0;
            let s = |b: &[u16]| String::from_utf16_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())]);
            out.push(DriveInfo { root, label: if ok { s(&label) } else { String::new() }, kind, file_system: if ok { s(&fs) } else { String::new() }, total, free });
        }
        out
    }

    /// The picture Explorer shows for a file (the photo, a video frame, a
    /// document page), at most `size` pixels on its longer side, as
    /// premultiplied RGBA. With `only_real` it is None when Windows has only
    /// an icon for the file.
    pub fn thumbnail(path: &Path, size: u32, only_real: bool) -> Option<(u32, u32, Vec<u8>)> {
        use std::ffi::c_void;
        use windows_sys::Win32::Foundation::SIZE;
        use windows_sys::Win32::Graphics::Gdi::{
            BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits, GetObjectW, HBITMAP, ReleaseDC,
        };
        use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        use windows_sys::Win32::UI::Shell::{SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK, SIIGBF_THUMBNAILONLY};
        use windows_sys::core::{GUID, HRESULT};
        thread_local!(static COM: () = unsafe {
            CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
        });
        COM.with(|_| ());
        // IShellItemImageFactory: IUnknown's three methods, then GetImage
        #[repr(C)]
        struct Vtbl {
            _query: usize,
            _add_ref: usize,
            release: unsafe extern "system" fn(*mut c_void) -> u32,
            get_image: unsafe extern "system" fn(*mut c_void, SIZE, i32, *mut HBITMAP) -> HRESULT,
        }
        const IID: GUID = GUID::from_u128(0xbcc18b79_ba16_442f_80c4_8a59c30c463b);
        let w: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut obj: *mut c_void = std::ptr::null_mut();
        if unsafe { SHCreateItemFromParsingName(w.as_ptr(), std::ptr::null_mut(), &IID, &mut obj) } < 0 || obj.is_null() {
            return None;
        }
        let mut hbm: HBITMAP = std::ptr::null_mut();
        let flags = SIIGBF_BIGGERSIZEOK | if only_real { SIIGBF_THUMBNAILONLY } else { 0 };
        let hr = unsafe {
            let vtbl = *(obj as *const *const Vtbl);
            let hr = ((*vtbl).get_image)(obj, SIZE { cx: size as i32, cy: size as i32 }, flags, &mut hbm);
            ((*vtbl).release)(obj);
            hr
        };
        if hr < 0 || hbm.is_null() {
            return None;
        }
        let mut bm: BITMAP = unsafe { std::mem::zeroed() };
        unsafe { GetObjectW(hbm, std::mem::size_of::<BITMAP>() as i32, &mut bm as *mut _ as *mut c_void) };
        let (bw, bh) = (bm.bmWidth.max(0) as usize, bm.bmHeight.unsigned_abs() as usize);
        let mut info: BITMAPINFO = unsafe { std::mem::zeroed() };
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: bw as i32,
            biHeight: -(bh as i32), // top row first
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..unsafe { std::mem::zeroed() }
        };
        let mut px = vec![0u8; bw * bh * 4];
        let lines = unsafe {
            let dc = GetDC(std::ptr::null_mut());
            let n = GetDIBits(dc, hbm, 0, bh as u32, px.as_mut_ptr() as *mut c_void, &mut info, DIB_RGB_COLORS);
            ReleaseDC(std::ptr::null_mut(), dc);
            DeleteObject(hbm);
            n
        };
        if lines <= 0 || bw == 0 || bh == 0 {
            return None;
        }
        let opaque = px.chunks_exact(4).all(|p| p[3] == 0); // photos come without alpha
        for p in px.chunks_exact_mut(4) {
            p.swap(0, 2); // BGRA to RGBA
            if opaque {
                p[3] = 255;
            }
        }
        Some((bw as u32, bh as u32, px))
    }

    /// Opens the item's folder in Explorer with the item selected. Unlike
    /// `explorer /select`, this keeps the selection when called from a program
    /// running as administrator.
    pub fn show_in_explorer(path: &Path) -> io::Result<()> {
        use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        use windows_sys::Win32::UI::Shell::{ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems};
        unsafe { CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) };
        let w: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let pidl = unsafe { ILCreateFromPathW(w.as_ptr()) };
        if pidl.is_null() {
            return Err(io::Error::other(format!("{} not found", path.display())));
        }
        // no child items given: open the item's parent folder and select the item itself
        let hr = unsafe { SHOpenFolderAndSelectItems(pidl, 0, std::ptr::null(), 0) };
        unsafe { ILFree(pidl) };
        if hr < 0 { Err(io::Error::other(format!("Explorer could not show it (code {hr:#x})"))) } else { Ok(()) }
    }

    /// Size and item count of the Recycle Bin on all drives.
    pub fn recycle_bin_size() -> Option<(u64, u64)> {
        use windows_sys::Win32::UI::Shell::{SHQUERYRBINFO, SHQueryRecycleBinW};
        let mut info = SHQUERYRBINFO { cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32, i64Size: 0, i64NumItems: 0 };
        (unsafe { SHQueryRecycleBinW(std::ptr::null(), &mut info) } == 0).then_some((info.i64Size as u64, info.i64NumItems as u64))
    }

    /// Empties the Recycle Bin of all drives; Windows asks for confirmation.
    pub fn empty_recycle_bin() -> io::Result<()> {
        use windows_sys::Win32::UI::Shell::SHEmptyRecycleBinW;
        let hr = unsafe { SHEmptyRecycleBinW(std::ptr::null_mut(), std::ptr::null(), 0) };
        // E_UNEXPECTED: the bin was already empty
        if hr == 0 || hr == 0x8000FFFFu32 as i32 { Ok(()) } else { Err(io::Error::other(format!("Recycle Bin not emptied (code {hr:#x})"))) }
    }

    /// Connects to a share (`\\server\share`, or `\\server` for listing its
    /// shares) with another account, for this logon session only. The password
    /// is not stored.
    pub fn connect_share(unc: &str, user: &str, password: &str) -> io::Result<()> {
        use windows_sys::Win32::NetworkManagement::WNet::{CONNECT_TEMPORARY, NETRESOURCEW, RESOURCETYPE_DISK, WNetAddConnection2W};
        let unc = unc.trim_end_matches('\\');
        let parts: Vec<&str> = unc.trim_start_matches('\\').split('\\').collect();
        if !unc.starts_with("\\\\") || parts[0].is_empty() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a network path (\\\\server\\share)"));
        }
        // a bare server connects its IPC$ share, which share listing uses
        let remote = if parts.len() == 1 { format!("{unc}\\IPC$") } else { unc.to_string() };
        let w = |s: &str| -> Vec<u16> { std::ffi::OsStr::new(s).encode_wide().chain(Some(0)).collect() };
        let (r, u, p) = (w(&remote), w(user), w(password));
        let res = NETRESOURCEW {
            dwScope: 0,
            dwType: if parts.len() == 1 { 0 } else { RESOURCETYPE_DISK },
            dwDisplayType: 0,
            dwUsage: 0,
            lpLocalName: std::ptr::null_mut(),
            lpRemoteName: r.as_ptr() as *mut u16,
            lpComment: std::ptr::null_mut(),
            lpProvider: std::ptr::null_mut(),
        };
        let user_ptr = if user.is_empty() { std::ptr::null() } else { u.as_ptr() };
        let e = unsafe { WNetAddConnection2W(&res, p.as_ptr(), user_ptr, CONNECT_TEMPORARY) };
        if e == 0 { Ok(()) } else { Err(io::Error::from_raw_os_error(e as i32)) }
    }

    /// Turns NTFS compression on or off for one file or folder (a folder's
    /// setting applies to files created in it later).
    fn compress_one(path: &Path, on: bool) -> io::Result<()> {
        use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE};
        use windows_sys::Win32::System::IO::DeviceIoControl;
        const FSCTL_SET_COMPRESSION: u32 = 0x9C040;
        // COMPRESSION_FORMAT_DEFAULT = 1, COMPRESSION_FORMAT_NONE = 0
        let fmt: u16 = on as u16;
        let wpath = api_path(path);
        let h = unsafe {
            CreateFileW(wpath.as_ptr(), GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(), OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS, std::ptr::null_mut())
        };
        if h == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let h = Handle(h);
        let mut ret = 0u32;
        let ok = unsafe {
            DeviceIoControl(h.0, FSCTL_SET_COMPRESSION, (&raw const fmt).cast(), 2, std::ptr::null_mut(), 0, &mut ret, std::ptr::null_mut())
        };
        if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    }

    /// Compresses (or uncompresses) a file, or a folder and everything in it.
    /// Junctions and symlinks are not followed. Returns the items that failed.
    pub fn set_compression(path: &Path, on: bool) -> Vec<(String, io::Error)> {
        use std::os::windows::fs::MetadataExt;
        let mut failed = Vec::new();
        let mut stack = vec![path.to_path_buf()];
        while let Some(p) = stack.pop() {
            if let Err(e) = compress_one(&p, on) {
                failed.push((p.to_string_lossy().into_owned(), e));
            }
            let Ok(md) = std::fs::symlink_metadata(&p) else { continue };
            if md.is_dir() && md.file_attributes() & crate::attr::REPARSE_POINT == 0 {
                match std::fs::read_dir(&p) {
                    Ok(rd) => stack.extend(rd.flatten().map(|e| e.path())),
                    Err(e) => failed.push((p.to_string_lossy().into_owned(), e)),
                }
            }
        }
        failed
    }

    /// Disk shares of a server (`\\server` or `server`), as `\\server\share`.
    /// Hidden administrative shares (C$, ADMIN$) are left out.
    pub fn list_shares(server: &str) -> io::Result<Vec<String>> {
        use windows_sys::Win32::NetworkManagement::NetManagement::{MAX_PREFERRED_LENGTH, NetApiBufferFree};
        use windows_sys::Win32::Storage::FileSystem::{NetShareEnum, SHARE_INFO_1, STYPE_SPECIAL};
        let name = server.trim_start_matches('\\').trim_end_matches('\\');
        let w: Vec<u16> = std::ffi::OsStr::new(&format!(r"\\{name}")).encode_wide().chain(Some(0)).collect();
        let (mut buf, mut read, mut total) = (std::ptr::null_mut::<u8>(), 0u32, 0u32);
        let r = unsafe { NetShareEnum(w.as_ptr(), 1, &mut buf, MAX_PREFERRED_LENGTH, &mut read, &mut total, std::ptr::null_mut()) };
        if r != 0 {
            return Err(io::Error::from_raw_os_error(r as i32));
        }
        let mut out = Vec::new();
        // SAFETY: NetShareEnum returned `read` SHARE_INFO_1 records in `buf`.
        let items = unsafe { std::slice::from_raw_parts(buf as *const SHARE_INFO_1, read as usize) };
        for it in items {
            if it.shi1_type & 0xff == 0 && it.shi1_type & STYPE_SPECIAL == 0 {
                let len = (0..).take_while(|&i| unsafe { *it.shi1_netname.add(i) } != 0).count();
                let share = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(it.shi1_netname, len) });
                out.push(format!(r"\\{name}\{share}"));
            }
        }
        unsafe { NetApiBufferFree(buf.cast()) };
        out.sort_by_key(|s| s.to_lowercase());
        Ok(out)
    }

    /// Enables a privilege on this process's token (no error if it is not held).
    fn enable_privilege(name: windows_sys::core::PCWSTR) {
        use windows_sys::Win32::Foundation::LUID;
        use windows_sys::Win32::Security::{
            AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES,
            TOKEN_PRIVILEGES,
        };
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
        let mut tok = std::ptr::null_mut();
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES, &mut tok) } == 0 {
            return;
        }
        let tok = Handle(tok);
        let mut luid = LUID { LowPart: 0, HighPart: 0 };
        if unsafe { LookupPrivilegeValueW(std::ptr::null(), name, &mut luid) } != 0 {
            let tp = TOKEN_PRIVILEGES { PrivilegeCount: 1, Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: SE_PRIVILEGE_ENABLED }] };
            unsafe { AdjustTokenPrivileges(tok.0, 0, &tp, 0, std::ptr::null_mut(), std::ptr::null_mut()) };
        }
    }

    /// SID bytes of an account name such as `BUILTIN\Administrators` or `PC\user`.
    pub fn account_sid(name: &str) -> io::Result<Vec<u8>> {
        use windows_sys::Win32::Security::LookupAccountNameW;
        let w: Vec<u16> = std::ffi::OsStr::new(name).encode_wide().chain(Some(0)).collect();
        let (mut sid, mut dom) = (vec![0u8; 256], [0u16; 256]);
        let (mut sl, mut dl, mut use_) = (256u32, 256u32, 0);
        let ok = unsafe {
            LookupAccountNameW(std::ptr::null(), w.as_ptr(), sid.as_mut_ptr().cast(), &mut sl, dom.as_mut_ptr(), &mut dl, &mut use_)
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        sid.truncate(sl as usize);
        Ok(sid)
    }

    /// Makes `account` the owner of a file, or of a folder and everything in it
    /// (junctions are not followed). Uses the take-ownership and restore
    /// privileges when the process has them (administrators do). Returns the items that failed.
    pub fn set_owner(path: &Path, account: &str) -> Vec<(String, io::Error)> {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Security::Authorization::{SE_FILE_OBJECT, SetSecurityInfo};
        use windows_sys::Win32::Security::{OWNER_SECURITY_INFORMATION, SE_RESTORE_NAME, SE_TAKE_OWNERSHIP_NAME};
        use windows_sys::Win32::Storage::FileSystem::WRITE_OWNER;
        let sid = match account_sid(account) {
            Ok(s) => s,
            Err(e) => return vec![(account.to_string(), e)],
        };
        enable_privilege(SE_TAKE_OWNERSHIP_NAME);
        enable_privilege(SE_RESTORE_NAME);
        let mut failed = Vec::new();
        let mut stack = vec![path.to_path_buf()];
        while let Some(p) = stack.pop() {
            let r = match open_meta(&p, WRITE_OWNER) {
                None => Err(io::Error::last_os_error()),
                Some(h) => {
                    let e = unsafe {
                        SetSecurityInfo(h.0, SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION, sid.as_ptr() as *mut _,
                            std::ptr::null_mut(), std::ptr::null(), std::ptr::null())
                    };
                    if e == 0 { Ok(()) } else { Err(io::Error::from_raw_os_error(e as i32)) }
                }
            };
            if let Err(e) = r {
                failed.push((p.to_string_lossy().into_owned(), e));
            }
            let Ok(md) = std::fs::symlink_metadata(&p) else { continue };
            if md.is_dir() && md.file_attributes() & crate::attr::REPARSE_POINT == 0 {
                match std::fs::read_dir(&p) {
                    Ok(rd) => stack.extend(rd.flatten().map(|e| e.path())),
                    Err(e) => failed.push((p.to_string_lossy().into_owned(), e)),
                }
            }
        }
        failed
    }

    /// `GetCompressedFileSizeW`; None when the call fails.
    pub fn compressed_size(path: &Path) -> Option<u64> {
        let wpath = api_path(path);
        let mut high = 0u32;
        let low = unsafe { GetCompressedFileSizeW(wpath.as_ptr(), &mut high) };
        if low == u32::MAX && unsafe { GetLastError() } != 0 {
            return None;
        }
        Some(((high as u64) << 32) | low as u64)
    }
}

#[cfg(not(windows))]
mod portable {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    pub fn read_dir(path: &Path) -> io::Result<Vec<RawEntry>> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(path)? {
            let e = e?;
            let md = match e.path().symlink_metadata() {
                Ok(m) => m,
                Err(_) => continue,
            };
            let is_link = md.file_type().is_symlink();
            let is_dir = md.is_dir();
            out.push(RawEntry {
                name: e.file_name().to_string_lossy().into_owned(),
                is_dir,
                size: if is_dir { 0 } else { md.len() },
                alloc: (md.blocks() * 512) as i64,
                attrs: (if is_dir { crate::attr::DIRECTORY } else { 0 })
                    | (if is_link { crate::attr::REPARSE_POINT } else { 0 }),
                created: md.ctime(),
                modified: md.mtime(),
                accessed: md.atime(),
                file_id: md.ino(),
            });
        }
        Ok(out)
    }

    /// shortcut: UTC on non-Windows; read the tz database if that platform matters.
    pub fn utc_offset(_secs: i64) -> i64 {
        0
    }

    pub fn streams_and_links(_path: &Path, _listed: i64, _cluster: u64) -> Option<(u64, u32)> {
        None
    }

    pub fn owner_sid(path: &Path) -> Option<Vec<u8>> {
        path.symlink_metadata().ok().map(|m| m.uid().to_le_bytes().to_vec())
    }

    pub fn account_name(sid: &[u8]) -> String {
        format!("uid {}", u32::from_le_bytes(sid.try_into().unwrap_or([0; 4])))
    }

    pub fn recycle(paths: &[String]) -> io::Result<()> {
        Err(io::Error::other(format!("no Recycle Bin on this platform ({} items)", paths.len())))
    }

    pub fn move_to(paths: &[String], folder: &str) -> io::Result<()> {
        for p in paths {
            let name = Path::new(p).file_name().ok_or_else(|| io::Error::other("no file name"))?;
            std::fs::rename(p, Path::new(folder).join(name))?;
        }
        Ok(())
    }

    pub fn copy_to(paths: &[String], folder: &str) -> io::Result<()> {
        for p in paths {
            let name = Path::new(p).file_name().ok_or_else(|| io::Error::other("no file name"))?;
            std::fs::copy(p, Path::new(folder).join(name))?;
        }
        Ok(())
    }

    pub fn recycle_bin_size() -> Option<(u64, u64)> {
        None
    }

    pub fn thumbnail(_path: &Path, _size: u32, _only_real: bool) -> Option<(u32, u32, Vec<u8>)> {
        None
    }

    pub fn show_in_explorer(path: &Path) -> io::Result<()> {
        Err(io::Error::other(format!("cannot show {} on this platform", path.display())))
    }

    pub fn drives() -> Vec<DriveInfo> {
        Vec::new()
    }

    pub fn read_password() -> io::Result<String> {
        let mut line = String::new();
        io::stdin().read_line(&mut line)?;
        Ok(line.trim_end_matches(['\r', '\n']).to_string())
    }

    pub fn empty_recycle_bin() -> io::Result<()> {
        Err(io::Error::other("no Recycle Bin on this platform"))
    }

    pub fn connect_share(_unc: &str, _user: &str, _password: &str) -> io::Result<()> {
        Err(io::Error::other("network shares need Windows"))
    }

    pub fn set_compression(_path: &Path, _on: bool) -> Vec<(String, io::Error)> {
        vec![(_path.to_string_lossy().into_owned(), io::Error::other("NTFS compression needs Windows"))]
    }

    pub fn list_shares(_server: &str) -> io::Result<Vec<String>> {
        Err(io::Error::other("share listing needs Windows"))
    }

    pub fn set_owner(path: &Path, _account: &str) -> Vec<(String, io::Error)> {
        vec![(path.to_string_lossy().into_owned(), io::Error::other("changing owners needs Windows"))]
    }

    pub fn cluster_size(_path: &Path) -> u64 {
        4096
    }

    pub fn compressed_size(path: &Path) -> Option<u64> {
        path.metadata().ok().map(|m| m.blocks() * 512)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_into_folder() {
        let dir = tempfile::tempdir().unwrap();
        let (src, dst) = (dir.path().join("f.txt"), dir.path().join("dest"));
        std::fs::write(&src, b"x").unwrap();
        std::fs::create_dir(&dst).unwrap();
        copy_to(&[src.to_string_lossy().into_owned()], &dst.to_string_lossy()).unwrap();
        assert!(src.exists() && std::fs::read(dst.join("f.txt")).unwrap() == b"x");
    }

    #[test]
    fn connect_share_checks_input() {
        assert_eq!(connect_share("C:\\x", "u", "p").unwrap_err().kind(), io::ErrorKind::InvalidInput);
        assert!(recycle_bin_size().is_some());
        // a server that does not exist fails cleanly
        assert!(connect_share("\\\\sizecraft-no-such-host.invalid\\x", "u", "p").is_err());
    }

    #[test]
    fn move_into_folder() {
        let dir = tempfile::tempdir().unwrap();
        let (src, dst) = (dir.path().join("f.txt"), dir.path().join("dest"));
        std::fs::write(&src, b"x").unwrap();
        std::fs::create_dir(&dst).unwrap();
        move_to(&[src.to_string_lossy().into_owned()], &dst.to_string_lossy()).unwrap();
        assert!(!src.exists() && dst.join("f.txt").exists());
    }

    #[test]
    fn compress_folder_tree() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        std::fs::create_dir(p.join("sub")).unwrap();
        std::fs::write(p.join("sub").join("a.txt"), vec![b'a'; 200_000]).unwrap();
        let attrs = |q: &Path| { use std::os::windows::fs::MetadataExt; std::fs::metadata(q).unwrap().file_attributes() };
        let failed = set_compression(p, true);
        assert!(failed.is_empty(), "{failed:?}");
        assert!(attrs(&p.join("sub").join("a.txt")) & crate::attr::COMPRESSED != 0);
        assert!(set_compression(p, false).is_empty());
        assert!(attrs(&p.join("sub").join("a.txt")) & crate::attr::COMPRESSED == 0);
    }

    #[test]
    fn shares_of_this_machine() {
        // The local server answers even with no user shares; the list may be empty.
        assert!(list_shares("localhost").is_ok());
    }

    #[test]
    fn delete_keeps_junction_target() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        let (victim, outside) = (p.join("victim"), p.join("outside"));
        std::fs::create_dir_all(victim.join("sub")).unwrap();
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("keep.txt"), b"k").unwrap();
        let ro = victim.join("sub").join("ro.txt");
        std::fs::write(&ro, b"r").unwrap();
        let mut perm = std::fs::metadata(&ro).unwrap().permissions();
        perm.set_readonly(true);
        std::fs::set_permissions(&ro, perm).unwrap();
        // a junction inside the folder being deleted, pointing outside it
        let st = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"]).arg(victim.join("link")).arg(&outside)
            .stdout(std::process::Stdio::null()).status().unwrap();
        assert!(st.success());
        let failed = delete_permanently(&[victim.to_string_lossy().into_owned()]);
        assert!(failed.is_empty(), "{failed:?}");
        assert!(!victim.exists());
        assert!(outside.join("keep.txt").exists(), "junction target must survive");
    }

    #[test]
    fn owner_set_to_current_user() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("o.txt");
        std::fs::write(&f, b"o").unwrap();
        let me = account_name(&owner_sid(&f).unwrap());
        assert!(set_owner(dir.path(), &me).is_empty());
        assert!(!set_owner(&f, "no-such-account-sizecraft").is_empty());
    }

    /// Puts a 1-byte file in the Recycle Bin; run by hand with --ignored.
    #[test]
    #[ignore]
    fn recycle_removes_file() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("sizecraft-recycle-test.txt");
        std::fs::write(&f, b"x").unwrap();
        recycle(&[f.to_string_lossy().into_owned()]).unwrap();
        assert!(!f.exists());
    }
}

#[cfg(all(test, windows))]
mod show_tests {
    #[test]
    #[ignore = "opens an Explorer window"]
    fn opens_folder_with_item_selected() {
        let p = std::path::PathBuf::from(std::env::var("SystemRoot").unwrap()).join("Web\\Wallpaper\\Windows\\img0.jpg");
        super::show_in_explorer(&p).unwrap();
    }
}
