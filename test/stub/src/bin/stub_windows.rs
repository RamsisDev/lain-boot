#![no_std]
#![no_main]
#[path = "../common.rs"]
mod common;
use uefi::prelude::*;

#[entry]
fn main() -> Status {
    // Windows stub: solid blue screen.
    common::run("WINDOWS", (0x00, 0x50, 0xD0), || {})
}
