//! Asset loading from the `assets` directory next to the running image.
//! Every asset is optional: anything missing or corrupt becomes `None` and the
//! renderer falls back to built-in drawing.

use alloc::string::String;
use alloc::vec::Vec;
use uefi::boot;
use uefi::proto::device_path::{DevicePath, DeviceSubType, DeviceType};
use uefi::proto::loaded_image::LoadedImage;
use uefi::proto::media::file::{File, FileAttribute, FileInfo, FileMode};
use uefi::proto::media::fs::SimpleFileSystem;
use uefi::CString16;

use crate::display::{CH, CW};
use crate::{dbg_log, open_shared, qoi};

/// Hardcoded fallback location (SPEC).
const FALLBACK_DIR: &str = "\\EFI\\lain\\assets";

/// A decoded image, pixels as 0xAARRGGBB.
pub struct Sprite {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u32>,
}

impl Sprite {
    fn from_qoi(data: &[u8]) -> Option<Self> {
        let (h, px) = qoi::decode(data)?;
        Some(Sprite { w: h.width, h: h.height, px })
    }
}

/// Parsed `intro.bin`: the file stays compressed in memory, each frame is
/// decoded on demand into the canvas.
pub struct Intro {
    pub data: Vec<u8>,
    pub w: usize,
    pub h: usize,
    pub fps: u32,
    /// (offset, length) of each frame's QOI bytes inside `data`.
    pub frames: Vec<(usize, usize)>,
}

impl Intro {
    fn parse(data: Vec<u8>) -> Option<Self> {
        if data.len() < 16 || &data[0..8] != b"LAINVID1" {
            return None;
        }
        let rd16 = |o: usize| u16::from_le_bytes([data[o], data[o + 1]]) as usize;
        let (w, h, fps, count) = (rd16(8), rd16(10), rd16(12) as u32, rd16(14));
        if w == 0 || h == 0 || w > CW || h > CH || fps == 0 || fps > 60 {
            return None;
        }
        // Index frames; stop at the first truncated one (keep what is valid).
        let mut frames = Vec::with_capacity(count);
        let mut pos = 16usize;
        for _ in 0..count {
            let Some(len_bytes) = data.get(pos..pos + 4) else { break };
            let len = u32::from_le_bytes([len_bytes[0], len_bytes[1], len_bytes[2], len_bytes[3]]) as usize;
            let start = pos + 4;
            let Some(end) = start.checked_add(len) else { break };
            if end > data.len() {
                break;
            }
            // The frame must at least carry a header with the right size.
            match qoi::header(&data[start..end]) {
                Some(hd) if hd.width == w && hd.height == h => frames.push((start, len)),
                _ => break,
            }
            pos = end;
        }
        if frames.is_empty() {
            return None;
        }
        Some(Intro { data, w, h, fps, frames })
    }

    pub fn frame(&self, i: usize) -> Option<&[u8]> {
        let &(o, l) = self.frames.get(i)?;
        self.data.get(o..o + l)
    }
}

/// Top-left positions on the canvas (from layout.txt or defaults).
pub struct Layout {
    pub windows: Option<(i32, i32)>,
    pub nixos: Option<(i32, i32)>,
    pub count: Option<(i32, i32)>,
}

pub struct Assets {
    pub intro: Option<Intro>,
    pub bg: Option<Sprite>,
    pub btn_windows: Option<Sprite>,
    pub btn_windows_sel: Option<Sprite>,
    pub btn_nixos: Option<Sprite>,
    pub btn_nixos_sel: Option<Sprite>,
    /// count_0 ..= count_10; `None` if any one is missing (all-or-nothing so
    /// the countdown never mixes sprites with the fallback bar).
    pub count: Option<Vec<Sprite>>,
    pub layout: Layout,
}

impl Assets {
    pub fn empty() -> Self {
        Assets {
            intro: None,
            bg: None,
            btn_windows: None,
            btn_windows_sel: None,
            btn_nixos: None,
            btn_nixos_sel: None,
            count: None,
            layout: Layout { windows: None, nixos: None, count: None },
        }
    }

    /// Load everything that can be loaded. Never fails.
    pub fn load() -> Self {
        let mut a = Assets::empty();
        let Some(mut loader) = Loader::new() else {
            dbg_log(format_args!("assets: no file system on boot device\r\n"));
            return a;
        };

        a.intro = loader.read("intro.bin").and_then(Intro::parse);
        let sprite = |l: &mut Loader, name: &str| l.read(name).and_then(|d| Sprite::from_qoi(&d));
        a.bg = sprite(&mut loader, "bg.qoi");
        a.btn_windows = sprite(&mut loader, "btn_windows.qoi");
        a.btn_windows_sel = sprite(&mut loader, "btn_windows_sel.qoi");
        a.btn_nixos = sprite(&mut loader, "btn_nixos.qoi");
        a.btn_nixos_sel = sprite(&mut loader, "btn_nixos_sel.qoi");

        let mut counts = Vec::with_capacity(11);
        for n in 0..=10 {
            let name = alloc::format!("count_{n}.qoi");
            match sprite(&mut loader, &name) {
                Some(s) => counts.push(s),
                None => break,
            }
        }
        if counts.len() == 11 {
            a.count = Some(counts);
        }

        if let Some(txt) = loader.read("layout.txt") {
            a.layout = parse_layout(&txt);
        }

        dbg_log(format_args!(
            "assets: intro={} bg={} buttons={}/{}/{}/{} count={} layout={}/{}/{}\r\n",
            a.intro.as_ref().map_or(0, |i| i.frames.len()),
            a.bg.is_some(),
            a.btn_windows.is_some(),
            a.btn_windows_sel.is_some(),
            a.btn_nixos.is_some(),
            a.btn_nixos_sel.is_some(),
            a.count.is_some(),
            a.layout.windows.is_some(),
            a.layout.nixos.is_some(),
            a.layout.count.is_some(),
        ));
        a
    }
}

fn parse_layout(data: &[u8]) -> Layout {
    let mut l = Layout { windows: None, nixos: None, count: None };
    let text = core::str::from_utf8(data).unwrap_or("");
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let mut it = line.split_whitespace();
        let (Some(key), Some(x), Some(y)) = (it.next(), it.next(), it.next()) else { continue };
        let (Ok(x), Ok(y)) = (x.parse::<i32>(), y.parse::<i32>()) else { continue };
        // Ignore coordinates that are wildly off-canvas.
        if !(-1000..=2000).contains(&x) || !(-1000..=2000).contains(&y) {
            continue;
        }
        match key {
            "windows" => l.windows = Some((x, y)),
            "nixos" => l.nixos = Some((x, y)),
            "count" => l.count = Some((x, y)),
            _ => {}
        }
    }
    l
}

/// Reads files from the boot device, trying the directory derived from our
/// own image path first, then the hardcoded fallback.
struct Loader {
    sfs: boot::ScopedProtocol<SimpleFileSystem>,
    dirs: Vec<String>,
}

impl Loader {
    fn new() -> Option<Self> {
        let image = boot::image_handle();
        let li = open_shared::<LoadedImage>(image).ok()?;
        let device = li.device()?;
        let mut dirs = Vec::new();
        if let Some(dir) = li.file_path().and_then(image_dir) {
            let mut d = dir;
            d.push_str("\\assets");
            dirs.push(d);
        }
        if !dirs.iter().any(|d| d.eq_ignore_ascii_case(FALLBACK_DIR)) {
            dirs.push(String::from(FALLBACK_DIR));
        }
        drop(li);
        let sfs = open_shared::<SimpleFileSystem>(device).ok()?;
        Some(Loader { sfs, dirs })
    }

    fn read(&mut self, name: &str) -> Option<Vec<u8>> {
        for i in 0..self.dirs.len() {
            let path = alloc::format!("{}\\{}", self.dirs[i], name);
            if let Some(data) = read_file(&mut self.sfs, &path) {
                return Some(data);
            }
        }
        None
    }
}

/// Directory part of the image's file path, e.g. `\EFI\lain` for
/// `\EFI\lain\lainboot.efi`. Concatenates all media file-path nodes.
fn image_dir(path: &DevicePath) -> Option<String> {
    let mut s = String::new();
    for node in path.node_iter() {
        if node.full_type() != (DeviceType::MEDIA, DeviceSubType::MEDIA_FILE_PATH) {
            continue;
        }
        let data = node.data();
        if !s.is_empty() && !s.ends_with('\\') {
            s.push('\\');
        }
        for ch in data.as_chunks::<2>().0 {
            let c = u16::from_le_bytes([ch[0], ch[1]]);
            if c == 0 {
                break;
            }
            s.push(char::from_u32(c as u32).unwrap_or('?'));
        }
    }
    let s = s.replace('/', "\\");
    let cut = s.rfind('\\')?;
    let mut dir = String::from(&s[..cut]);
    if !dir.starts_with('\\') {
        dir.insert(0, '\\');
    }
    Some(dir)
}

/// Read a whole file (in 1 MiB chunks: some firmware dislikes huge reads).
pub fn read_file(sfs: &mut SimpleFileSystem, path: &str) -> Option<Vec<u8>> {
    let path16 = CString16::try_from(path).ok()?;
    let mut root = sfs.open_volume().ok()?;
    let handle = root.open(&path16, FileMode::Read, FileAttribute::empty()).ok()?;
    let mut file = handle.into_regular_file()?;
    let info = file.get_boxed_info::<FileInfo>().ok()?;
    let size = usize::try_from(info.file_size()).ok()?;
    if size > 256 * 1024 * 1024 {
        return None;
    }
    let mut buf = Vec::new();
    buf.try_reserve_exact(size).ok()?;
    buf.resize(size, 0);
    let mut done = 0;
    while done < size {
        let end = (done + (1 << 20)).min(size);
        let n = file.read(&mut buf[done..end]).ok()?;
        if n == 0 {
            break;
        }
        done += n;
    }
    buf.truncate(done);
    Some(buf)
}
