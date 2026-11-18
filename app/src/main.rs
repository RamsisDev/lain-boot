//! lain-boot: animated UEFI boot menu that chainloads Windows or NixOS.
//! The binding behaviour contract is ../SPEC.md.
//!
//! Flow: watchdog off -> TSC calibration -> GOP mode -> load assets ->
//! intro (skippable) -> fade -> menu (10 s auto-boot to Windows) ->
//! TV power-off -> LoadImage/StartImage. A failed boot shows the error on
//! the text console, waits for a key and returns to the menu.

#![no_std]
#![no_main]

extern crate alloc;

mod assets;
mod chainload;
mod display;
mod gfx;
mod qoi;
mod timer;

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;
use core::sync::atomic::{AtomicBool, Ordering};
use core::time::Duration;

use uefi::boot::{self, OpenProtocolAttributes, OpenProtocolParams, ScopedProtocol};
use uefi::prelude::*;
use uefi::proto::console::serial::Serial;
use uefi::proto::console::text::{Key, ScanCode};
use uefi::proto::ProtocolPointer;

use assets::Assets;
use chainload::Target;
use display::{Display, CH, CW};
use timer::{Clock, FrameLimiter};

/// Global frame-rate cap (SPEC: limit to 30 fps).
const MAX_FPS: u32 = 30;
/// Fade durations (SPEC: ~150 ms each way).
const FADE_MS: u64 = 150;
/// Auto-boot delay (SPEC: 10 s).
const AUTOBOOT_MS: u64 = 10_000;

/// Fallback button size when sprites are missing.
const FALLBACK_BTN: (i32, i32) = (240, 44);

/// Open a protocol non-exclusively (GET_PROTOCOL). Exclusive opens would
/// disconnect firmware drivers (e.g. the text console from GOP), which we
/// need intact for the error screen and for the loaders we chain to.
pub fn open_shared<P: ProtocolPointer + ?Sized>(handle: Handle) -> uefi::Result<ScopedProtocol<P>> {
    // SAFETY: the handles we open (GOP, file systems, loaded image, device
    // paths, serial) are firmware-owned and stay alive while we hold them;
    // the Display (GOP) is dropped before another image is started.
    unsafe {
        boot::open_protocol::<P>(
            OpenProtocolParams { handle, agent: boot::image_handle(), controller: None },
            OpenProtocolAttributes::GetProtocol,
        )
    }
}

/// Debug log to the serial port, if the firmware exposes one (QEMU: -serial).
/// Deliberately not printed on screen to keep the graphics clean.
pub fn dbg_log(args: fmt::Arguments) {
    let s = format!("{args}");
    if let Ok(h) = boot::get_handle_for_protocol::<Serial>()
        && let Ok(mut ser) = open_shared::<Serial>(h) {
            let _ = ser.write(s.as_bytes());
        }
}

/// Non-blocking key read.
fn read_key() -> Option<Key> {
    uefi::system::with_stdin(|i| i.read_key().ok().flatten())
}

fn flush_keys() {
    while read_key().is_some() {}
}

fn is_char(c: uefi::Char16, ascii: u8) -> bool {
    u16::from(c) == u16::from(ascii)
}

#[entry]
fn main() -> Status {
    let _ = boot::set_watchdog_timer(0, 0x10000, None);
    let clock = Clock::calibrate();
    dbg_log(format_args!("lain-boot: TSC {} ticks/us\r\n", clock.ticks_per_us()));

    let assets = Assets::load();
    let mut canvas = vec![0u32; CW * CH];
    let mut stats = String::new();
    let mut first = true;

    loop {
        let target = match Display::new() {
            Ok(mut disp) => {
                dbg_log(format_args!("display: {}x{} k={}\r\n", disp.scr_w, disp.scr_h, disp.k));
                // The intro only plays on the first pass, not after a failed boot.
                if first
                    && let Some(intro) = &assets.intro {
                        stats = play_intro(&mut disp, &clock, intro, &mut canvas);
                        dbg_log(format_args!("{stats}\r\n"));
                    }
                let (target, oneshot) = run_menu(&mut disp, &clock, &assets, &mut canvas);
                if oneshot
                    && let Err(e) = chainload::set_systemd_menu_oneshot() {
                        dbg_log(format_args!("set LoaderConfigTimeoutOneShot failed: {:?}\r\n", e.status()));
                    }
                tv_off(&mut disp, &clock, &mut canvas);
                target
                // `disp` (and its GOP handle) is dropped here, before chainloading.
            }
            // No usable GOP: plain text menu so the machine can still boot.
            Err(e) => {
                dbg_log(format_args!("no GOP ({:?}), text menu\r\n", e.status()));
                text_menu(&clock)
            }
        };
        first = false;

        dbg_log(format_args!("booting {target:?}\r\n"));
        let err = chainload::boot(target);
        dbg_log(format_args!("boot failed: {err}\r\n"));
        show_error(&err, &stats);
    }
}

/// Play intro.bin once at its own fps (presentation capped at 30 fps; frames
/// are dropped if rendering is too slow). Any key skips. Ends with the
/// ~150 ms fade to black. Returns a debug FPS summary.
fn play_intro(disp: &mut Display, clock: &Clock, intro: &assets::Intro, canvas: &mut [u32]) -> String {
    let fps = intro.fps.max(1) as u64;
    let n = intro.frames.len();
    // Frames smaller than the canvas are decoded into a scratch buffer and centred.
    let mut scratch = if intro.w == CW && intro.h == CH { Vec::new() } else { vec![0u32; intro.w * intro.h] };
    canvas.fill(0);
    flush_keys();

    let start = clock.now_us();
    let mut limiter = FrameLimiter::new(clock, MAX_FPS.min(intro.fps));
    let mut shown: Option<usize> = None;
    let (mut presented, mut decoded, mut render_us, mut worst_us) = (0u64, 0u64, 0u64, 0u64);
    let mut skipped = false;

    loop {
        let t = clock.now_us() - start;
        let idx = (t * fps / 1_000_000) as usize;
        if idx >= n {
            break;
        }
        let t0 = clock.now_us();
        if shown != Some(idx) {
            if let Some(data) = intro.frame(idx) {
                if scratch.is_empty() {
                    // A corrupt frame just keeps the previous picture.
                    let _ = qoi::decode_into(data, canvas);
                } else if qoi::decode_into(data, &mut scratch).is_some() {
                    let (x0, y0) = ((CW - intro.w) / 2, (CH - intro.h) / 2);
                    for y in 0..intro.h {
                        canvas[(y0 + y) * CW + x0..][..intro.w]
                            .copy_from_slice(&scratch[y * intro.w..][..intro.w]);
                    }
                }
                decoded += 1;
            }
            shown = Some(idx);
        }
        disp.present(canvas, 256, t / 1000);
        let dt = clock.now_us() - t0;
        render_us += dt;
        worst_us = worst_us.max(dt);
        presented += 1;

        if read_key().is_some() {
            skipped = true;
            break;
        }
        limiter.wait(clock);
    }
    let total_us = (clock.now_us() - start).max(1);

    // Transition part 1: fade the last frame to black.
    fade_out(disp, clock, canvas);

    let avg = render_us / presented.max(1);
    format!(
        "intro: {presented} presented / {decoded} decoded of {n} frames in {} ms ({}.{} fps shown), \
         decode+present avg {avg} us, worst {worst_us} us (=> max ~{} fps){}",
        total_us / 1000,
        presented * 1_000_000 / total_us,
        (presented * 10_000_000 / total_us) % 10,
        1_000_000 / avg.max(1),
        if skipped { ", skipped by key" } else { "" },
    )
}

/// ~150 ms fade of the current canvas to black.
fn fade_out(disp: &mut Display, clock: &Clock, canvas: &[u32]) {
    let start = clock.now_ms();
    let mut limiter = FrameLimiter::new(clock, MAX_FPS);
    loop {
        let t = clock.now_ms() - start;
        if t >= FADE_MS {
            break;
        }
        disp.present(canvas, 256 - (t * 256 / FADE_MS) as u32, clock.now_ms());
        limiter.wait(clock);
    }
    disp.present(canvas, 0, clock.now_ms());
}

/// Compose one menu frame. `count`: Some(seconds left, 0..=10) while the
/// countdown is visible.
fn draw_menu(canvas: &mut [u32], a: &Assets, sel: Target, count: Option<u32>) {
    match &a.bg {
        Some(bg) => gfx::draw_opaque(canvas, bg),
        None => fallback_bg(canvas),
    }

    for target in [Target::Windows, Target::NixOS] {
        let (normal, selected, pos, default_y, label) = match target {
            Target::Windows => (&a.btn_windows, &a.btn_windows_sel, a.layout.windows, 140, "WINDOWS"),
            Target::NixOS => (&a.btn_nixos, &a.btn_nixos_sel, a.layout.nixos, 196, "NIXOS"),
        };
        let is_sel = sel == target;
        match (normal, selected) {
            (Some(n), Some(s)) => {
                let (x, y) = pos.unwrap_or(((CW as i32 - n.w as i32) / 2, default_y));
                gfx::draw_sprite(canvas, if is_sel { s } else { n }, x, y);
            }
            // Missing sprites: a plain rectangle with a label still works.
            _ => {
                let (x, y) = pos.unwrap_or(((CW as i32 - FALLBACK_BTN.0) / 2, default_y));
                fallback_button(canvas, x, y, label, is_sel);
            }
        }
    }

    if let Some(n) = count {
        let n = n.min(10);
        match &a.count {
            Some(sprites) => {
                let s = &sprites[n as usize];
                let (x, y) = a.layout.count.unwrap_or(((CW as i32 - s.w as i32) / 2, 290));
                gfx::draw_sprite(canvas, s, x, y);
            }
            None => {
                let text = format!("WINDOWS EN {n}");
                let w = gfx::text_width(&text, 2);
                let (x, y) = a.layout.count.unwrap_or(((CW as i32 - w) / 2, 290));
                gfx::draw_text(canvas, &text, x, y, 2, 0xFFC8D0E8);
            }
        }
    }
}

/// Dark violet gradient with faint lines, used when bg.qoi is missing.
fn fallback_bg(canvas: &mut [u32]) {
    for y in 0..CH {
        let v = (y * 40 / CH) as u32;
        let c = if y % 24 == 0 { 0x302840 } else { (6 + v / 2) << 16 | (4 + v / 4) << 8 | (12 + v) };
        canvas[y * CW..(y + 1) * CW].fill(c);
    }
}

fn fallback_button(canvas: &mut [u32], x: i32, y: i32, label: &str, selected: bool) {
    let (w, h) = FALLBACK_BTN;
    let (fill, border, text) = if selected {
        (0xD0C8D8FF, 0xFFFFFFFF, 0xFF101020)
    } else {
        (0xA0202838, 0xFF6A7A9A, 0xFFB0B8D0)
    };
    gfx::fill_rect(canvas, x, y, w, h, fill);
    gfx::outline_rect(canvas, x, y, w, h, 2, border);
    let tw = gfx::text_width(label, 3);
    gfx::draw_text(canvas, label, x + (w - tw) / 2, y + (h - 21) / 2, 3, text);
}

/// The menu loop; its first 150 ms are the fade-in from black (transition
/// part 2). Returns the chosen target and whether 'g' (systemd-boot menu)
/// was used.
fn run_menu(disp: &mut Display, clock: &Clock, a: &Assets, canvas: &mut [u32]) -> (Target, bool) {
    let mut sel = Target::Windows;
    let mut countdown = true;
    let start = clock.now_ms();
    let mut limiter = FrameLimiter::new(clock, MAX_FPS);

    loop {
        let t = clock.now_ms() - start;

        while let Some(key) = read_key() {
            match key {
                Key::Special(ScanCode::UP) => {
                    sel = Target::Windows;
                    countdown = false;
                }
                Key::Special(ScanCode::DOWN) => {
                    sel = Target::NixOS;
                    countdown = false;
                }
                Key::Printable(c) if is_char(c, b'\r') || is_char(c, b'\n') => return (sel, false),
                Key::Printable(c) if (is_char(c, b'g') || is_char(c, b'G')) && sel == Target::NixOS => {
                    return (sel, true);
                }
                _ => {}
            }
        }

        let count = if countdown {
            if t >= AUTOBOOT_MS {
                return (Target::Windows, false);
            }
            Some(((AUTOBOOT_MS - t).div_ceil(1000)) as u32)
        } else {
            None
        };

        draw_menu(canvas, a, sel, count);
        let f = if t < FADE_MS { (t * 256 / FADE_MS) as u32 } else { 256 };
        disp.present(canvas, f, clock.now_ms());
        limiter.wait(clock);
    }
}

/// Old-TV power-off (~500 ms), then a black screen.
fn tv_off(disp: &mut Display, clock: &Clock, canvas: &mut [u32]) {
    let src: Vec<u32> = canvas.to_vec();
    let start = clock.now_ms();
    let mut limiter = FrameLimiter::new(clock, MAX_FPS);
    loop {
        let t = clock.now_ms() - start;
        if t >= gfx::TV_OFF_MS {
            break;
        }
        gfx::tv_off_frame(canvas, &src, t);
        disp.present(canvas, 256, clock.now_ms());
        limiter.wait(clock);
    }
    disp.clear_screen();
}

/// Text-only menu for machines without GOP (should not happen on real
/// hardware, but the machine must always be able to boot).
fn text_menu(clock: &Clock) -> Target {
    let draw = |sel: Target| {
        uefi::system::with_stdout(|o| {
            let _ = o.clear();
        });
        uefi::println!("lain-boot (text mode)\n");
        uefi::println!("  {} Windows", if sel == Target::Windows { ">" } else { " " });
        uefi::println!("  {} NixOS", if sel == Target::NixOS { ">" } else { " " });
        uefi::println!("\nUp/Down + Enter. 'g' on NixOS = systemd-boot menu. Windows in 10 s.");
    };
    let mut sel = Target::Windows;
    let mut countdown = true;
    draw(sel);
    let start = clock.now_ms();
    loop {
        if countdown && clock.now_ms() - start >= AUTOBOOT_MS {
            return Target::Windows;
        }
        while let Some(key) = read_key() {
            match key {
                Key::Special(ScanCode::UP) => {
                    sel = Target::Windows;
                    countdown = false;
                    draw(sel);
                }
                Key::Special(ScanCode::DOWN) => {
                    sel = Target::NixOS;
                    countdown = false;
                    draw(sel);
                }
                Key::Printable(c) if is_char(c, b'\r') || is_char(c, b'\n') => return sel,
                Key::Printable(c) if (is_char(c, b'g') || is_char(c, b'G')) && sel == Target::NixOS => {
                    if let Err(e) = chainload::set_systemd_menu_oneshot() {
                        uefi::println!("LoaderConfigTimeoutOneShot: {:?}", e.status());
                    }
                    return sel;
                }
                _ => {}
            }
        }
        boot::stall(Duration::from_millis(20));
    }
}

/// Show a boot error on the text console and wait for a key.
fn show_error(err: &str, stats: &str) {
    uefi::system::with_stdout(|o| {
        let _ = o.reset(false);
        let _ = o.clear();
    });
    uefi::println!("lain-boot: could not start the selected system.\n");
    for line in err.lines() {
        uefi::println!("  {line}");
    }
    if !stats.is_empty() {
        uefi::println!("\n[debug] {stats}");
    }
    uefi::println!("\nPress any key to return to the menu.");
    boot::stall(Duration::from_millis(300)); // swallow key repeat from the menu
    flush_keys();
    while read_key().is_none() {
        boot::stall(Duration::from_millis(20));
    }
}

static PANICKING: AtomicBool = AtomicBool::new(false);

/// Our own panic handler: never power off or hang. Print, then try to boot
/// Windows directly; if even that fails, exit back to the firmware so it
/// moves on to the next boot entry.
#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    if !PANICKING.swap(true, Ordering::SeqCst) {
        dbg_log(format_args!("PANIC: {info}\r\n"));
        uefi::println!("lain-boot panic: {info}");
        uefi::println!("Falling back to Windows in 3 s...");
        boot::stall(Duration::from_secs(3));
        let err = chainload::boot(Target::Windows);
        uefi::println!("{err}");
        boot::stall(Duration::from_secs(5));
    }
    // SAFETY: we are giving up and returning control to the firmware.
    unsafe {
        let _ = boot::exit(boot::image_handle(), Status::ABORTED, 0, core::ptr::null_mut());
    }
    loop {
        core::hint::spin_loop();
    }
}
