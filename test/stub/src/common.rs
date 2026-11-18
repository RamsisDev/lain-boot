//! Shared code for the fake "OS" EFI apps used by the lain-boot QEMU harness.
use core::arch::asm;
use core::fmt::Write;
use core::time::Duration;
use uefi::boot;
use uefi::proto::console::gop::{BltOp, BltPixel, GraphicsOutput};

const COM1: u16 = 0x3F8;

unsafe fn outb(port: u16, v: u8) {
    unsafe { asm!("out dx, al", in("dx") port, in("al") v, options(nomem, nostack, preserves_flags)) };
}
unsafe fn inb(port: u16) -> u8 {
    let v: u8;
    unsafe { asm!("in al, dx", out("al") v, in("dx") port, options(nomem, nostack, preserves_flags)) };
    v
}

/// Raw write to the 16550 at COM1 (already initialised by OVMF).
pub fn serial_write(s: &str) {
    for b in s.bytes() {
        let mut spins = 0u32;
        // wait for THR empty (LSR bit 5), bounded so we never hang
        while unsafe { inb(COM1 + 5) } & 0x20 == 0 && spins < 100_000 {
            spins += 1;
        }
        unsafe { outb(COM1, b) };
    }
}

/// Print a line both to the serial port (raw) and the UEFI text console.
pub fn say(s: &str) {
    serial_write("\r\n");
    serial_write(s);
    serial_write("\r\n");
    uefi::system::with_stdout(|out| {
        let _ = out.write_str(s);
        let _ = out.write_str("\r\n");
    });
}

pub fn fill_screen(r: u8, g: u8, b: u8) {
    let Ok(h) = boot::get_handle_for_protocol::<GraphicsOutput>() else { return };
    // Non-exclusive (GetProtocol) so the GOP text console stays connected and the banner is visible.
    let params = boot::OpenProtocolParams { handle: h, agent: boot::image_handle(), controller: None };
    let Ok(mut gop) = (unsafe { boot::open_protocol::<GraphicsOutput>(params, boot::OpenProtocolAttributes::GetProtocol) }) else { return };
    let (w, hgt) = gop.current_mode_info().resolution();
    let _ = gop.blt(BltOp::VideoFill { color: BltPixel::new(r, g, b), dest: (0, 0), dims: (w, hgt) });
}

pub fn run(name: &str, rgb: (u8, u8, u8), extra: impl FnOnce()) -> ! {
    let _ = boot::set_watchdog_timer(0, 0x10000, None);
    let _ = uefi::system::with_stdout(|out| out.clear());
    fill_screen(rgb.0, rgb.1, rgb.2);
    let mut line = heapless_line();
    let _ = write!(line, "STUB: {} BOOTED", name);
    say(line.as_str());
    extra();
    serial_write("STUB: HALT\r\n");
    loop {
        boot::stall(Duration::from_secs(1));
    }
}

/// Tiny fixed-capacity string so the stubs need no allocator.
pub struct Line { buf: [u8; 256], len: usize }
impl Line {
    pub fn as_str(&self) -> &str { core::str::from_utf8(&self.buf[..self.len]).unwrap_or("?") }
}
impl Write for Line {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        for &b in s.as_bytes() {
            if self.len < self.buf.len() { self.buf[self.len] = b; self.len += 1; }
        }
        Ok(())
    }
}
pub fn heapless_line() -> Line { Line { buf: [0; 256], len: 0 } }
