#![no_std]
#![no_main]
#[path = "../common.rs"]
mod common;
use core::fmt::Write;
use uefi::prelude::*;
use uefi::runtime::{self, VariableVendor};
use uefi::{cstr16, guid};

const LOADER_GUID: VariableVendor = VariableVendor(guid!("4a67b082-0a4c-41cf-b6c7-440b29bb8c4f"));

fn report_oneshot() {
    let mut buf = [0u8; 256];
    match runtime::get_variable(cstr16!("LoaderConfigTimeoutOneShot"), &LOADER_GUID, &mut buf) {
        Ok((data, attrs)) => {
            // value is a NUL-terminated UTF-16LE string
            let mut line = common::heapless_line();
            let _ = write!(line, "ONESHOT=");
            for ch in data.chunks_exact(2) {
                let c = u16::from_le_bytes([ch[0], ch[1]]);
                if c == 0 { break; }
                let _ = line.write_char(char::from_u32(c as u32).unwrap_or('?'));
            }
            common::say(line.as_str());
            let mut l2 = common::heapless_line();
            let _ = write!(l2, "ONESHOT_ATTRS=0x{:x} ONESHOT_LEN={}", attrs.bits(), data.len());
            common::say(l2.as_str());
        }
        Err(_) => common::say("ONESHOT=<unset>"),
    }
}

#[entry]
fn main() -> Status {
    // NixOS stub: solid green screen.
    common::run("NIXOS", (0x10, 0xA0, 0x30), report_oneshot)
}
