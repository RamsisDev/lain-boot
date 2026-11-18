//! Handing control to the next boot loader with LoadImage + StartImage.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use uefi::boot::{self, LoadImageSource};
use uefi::proto::BootPolicy;
use uefi::proto::device_path::build::{self, DevicePathBuilder};
use uefi::proto::device_path::DevicePath;
use uefi::proto::loaded_image::LoadedImage;
use uefi::proto::media::file::{File, FileAttribute, FileMode};
use uefi::proto::media::fs::SimpleFileSystem;
use uefi::runtime::{self, VariableAttributes, VariableVendor};
use uefi::{guid, CString16, Handle};

use crate::{assets, dbg_log, open_shared};

pub const NIXOS_PATH: &str = "\\EFI\\systemd\\systemd-bootx64.efi";
pub const WINDOWS_PATH: &str = "\\EFI\\Microsoft\\Boot\\bootmgfw.efi";

/// systemd-boot's loader vendor GUID.
const LOADER_GUID: VariableVendor = VariableVendor(guid!("4a67b082-0a4c-41cf-b6c7-440b29bb8c4f"));

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
    Windows,
    NixOS,
}

/// Set `LoaderConfigTimeoutOneShot` = "10" so systemd-boot shows its menu
/// (generations) once. Volatile: BOOTSERVICE | RUNTIME, no NV.
pub fn set_systemd_menu_oneshot() -> uefi::Result {
    // UTF-16LE "10" + NUL terminator.
    let data: [u8; 6] = [b'1', 0, b'0', 0, 0, 0];
    runtime::set_variable(
        uefi::cstr16!("LoaderConfigTimeoutOneShot"),
        &LOADER_GUID,
        VariableAttributes::BOOTSERVICE_ACCESS | VariableAttributes::RUNTIME_ACCESS,
        &data,
    )
}

/// Boot `target`. Only returns on failure (including a loader that started
/// and then returned), with a human-readable error.
pub fn boot(target: Target) -> String {
    match target {
        Target::NixOS => match own_device() {
            Some(dev) => match start_from(dev, NIXOS_PATH) {
                Ok(()) => String::from("systemd-boot returned to lain-boot"),
                Err(e) => e,
            },
            None => String::from("cannot determine the boot device of lainboot.efi"),
        },
        Target::Windows => boot_windows(),
    }
}

fn own_device() -> Option<Handle> {
    let li = open_shared::<LoadedImage>(boot::image_handle()).ok()?;
    li.device()
}

/// Recursively connect drivers to every handle (like systemd-boot/rEFInd).
/// Firmware with Fast Boot, or a disk missing from BootOrder, may leave the
/// Windows disk unconnected, so it has no SimpleFileSystem yet. Errors are
/// ignored: most handles have nothing to connect.
fn connect_all_controllers() {
    if let Ok(handles) = boot::locate_handle_buffer(boot::SearchType::AllHandles) {
        for &h in handles.iter() {
            let _ = boot::connect_controller(h, &[], None, true);
        }
    }
}

/// Windows ESP candidates: SimpleFileSystem handles holding bootmgfw.efi.
fn windows_candidates() -> Vec<Handle> {
    boot::find_handles::<SimpleFileSystem>()
        .unwrap_or_default()
        .into_iter()
        .filter(|&h| file_exists(h, WINDOWS_PATH))
        .collect()
}

/// Boot the first SimpleFileSystem holding bootmgfw.efi (if LoadImage fails
/// on it, keep looking at the others). The connect-all pass only runs when the
/// fast scan finds nothing, so it never slows the intro or the normal case.
fn boot_windows() -> String {
    let mut handles = windows_candidates();
    if handles.is_empty() {
        dbg_log(format_args!("bootmgfw.efi not found, connecting all controllers\r\n"));
        connect_all_controllers();
        handles = windows_candidates();
    }
    let mut errors = String::new();
    for h in handles {
        match start_from(h, WINDOWS_PATH) {
            Ok(()) => return String::from("Windows Boot Manager returned to lain-boot"),
            Err(e) => {
                errors.push_str(&e);
                errors.push_str("\r\n");
            }
        }
    }
    if errors.is_empty() {
        format!("{WINDOWS_PATH} not found on any file system")
    } else {
        errors
    }
}

fn file_exists(device: Handle, path: &str) -> bool {
    let Ok(mut sfs) = open_shared::<SimpleFileSystem>(device) else { return false };
    let Ok(path16) = CString16::try_from(path) else { return false };
    let Ok(mut root) = sfs.open_volume() else { return false };
    root.open(&path16, FileMode::Read, FileAttribute::empty()).is_ok()
}

/// Build `<device's device path>/<file path node>` into `storage`.
fn full_path<'a>(device: Handle, path: &str, storage: &'a mut Vec<u8>) -> Result<&'a DevicePath, String> {
    let dev_path = open_shared::<DevicePath>(device)
        .map_err(|e| format!("device has no device path ({:?})", e.status()))?;
    let path16 = CString16::try_from(path).map_err(|_| String::from("bad path"))?;
    let mut b = DevicePathBuilder::with_vec(storage);
    for node in dev_path.node_iter() {
        b = b.push(&node).map_err(|e| format!("device path build: {e}"))?;
    }
    b = b
        .push(&build::media::FilePath { path_name: &path16 })
        .map_err(|e| format!("device path build: {e}"))?;
    b.finalize().map_err(|e| format!("device path build: {e}"))
}

/// LoadImage + StartImage for `path` on `device`. Returns Ok(()) only if the
/// image ran and returned (which for a boot loader is still a failure for us,
/// handled by the caller).
fn start_from(device: Handle, path: &str) -> Result<(), String> {
    let mut storage = Vec::new();
    let dp = full_path(device, path, &mut storage)?;
    let parent = boot::image_handle();

    // Preferred: let the firmware load it from the device path.
    let image = match boot::load_image(
        parent,
        LoadImageSource::FromDevicePath { device_path: dp, boot_policy: BootPolicy::ExactMatch },
    ) {
        Ok(img) => img,
        Err(e1) => {
            // A Secure Boot rejection must not be bypassed: report it as is.
            if e1.status() == uefi::Status::SECURITY_VIOLATION || e1.status() == uefi::Status::ACCESS_DENIED {
                return Err(format!("LoadImage {path}: {:?} (Secure Boot?)", e1.status()));
            }
            // Fallback: read the file ourselves and load it from memory, still
            // passing the full device path so the loader knows its device.
            dbg_log(format_args!("LoadImage(devpath) failed: {:?}, trying buffer\r\n", e1.status()));
            let data = open_shared::<SimpleFileSystem>(device)
                .ok()
                .and_then(|mut sfs| assets::read_file(&mut sfs, path))
                .ok_or_else(|| format!("LoadImage {path}: {:?}; file read also failed", e1.status()))?;
            boot::load_image(parent, LoadImageSource::FromBuffer { buffer: &data, file_path: Some(dp) })
                .map_err(|e2| format!("LoadImage {path}: {:?} / {:?}", e1.status(), e2.status()))?
        }
    };

    dbg_log(format_args!("StartImage {path}\r\n"));
    // If this returns, the image exited (the firmware has already unloaded it
    // in that case, so we must not call UnloadImage on the handle).
    boot::start_image(image).map_err(|e| format!("StartImage {path}: {:?}", e.status()))
}
