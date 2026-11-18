#!/usr/bin/env python3
"""lain-boot QEMU/OVMF test harness.

Boots the app (or the stubs alone) in QEMU with OVMF, drives it with keystrokes over QMP,
records periodic screendumps (PNG + MP4) and checks on the serial port which stub "OS" got
chainloaded.

    .venv/Scripts/python -I test/run_test.py              # all scenarios against ../dist
    .venv/Scripts/python -I test/run_test.py --stub-only  # validate harness without the app
    .venv/Scripts/python -I test/run_test.py -s b,c       # only some scenarios

Scenarios (app mode):
  a  no input                       -> STUB: WINDOWS BOOTED after intro + ~10 s
  b  down, ret on the menu          -> STUB: NIXOS BOOTED, OneShot unset
  c  down, g on the menu            -> STUB: NIXOS BOOTED + ONESHOT=10
  d  key during the intro           -> menu appears early (intro skipped), then Windows
  e  Windows only on a 2nd disk     -> STUB: WINDOWS BOOTED (scan of all filesystems)
  e2 Windows only on a 2nd disk that the firmware did not connect (no bootindex)
  f  down, up, ret                  -> countdown cancelled, Windows only on ret
  g  no bootmgfw.efi anywhere       -> error on the text console, key -> menu again
"""
from __future__ import annotations

import argparse
import json
import os
import queue
import shutil
import socket
import struct
import subprocess
import sys
import threading
import time
from dataclasses import dataclass, field
from pathlib import Path

import numpy as np
from PIL import Image

TEST = Path(__file__).resolve().parent
ROOT = TEST.parent
OUT = TEST / "out"
QEMU_DIR = TEST / "qemu" / "qemu"
QEMU = QEMU_DIR / "qemu-system-x86_64.exe"
OVMF_CODE = QEMU_DIR / "share" / "edk2-x86_64-code.fd"
OVMF_VARS = QEMU_DIR / "share" / "edk2-i386-vars.fd"
STUB_DIR = TEST / "stub"
STUB_BIN = TEST / "target" / "stub" / "x86_64-unknown-uefi" / "release"
DIST = ROOT / "dist" / "EFI" / "lain"

WIN_OK = "STUB: WINDOWS BOOTED"
NIX_OK = "STUB: NIXOS BOOTED"


def log(*a):
    print(time.strftime("%H:%M:%S"), *a, flush=True)


# --------------------------------------------------------------------------- QMP
class QMP:
    def __init__(self, port: int, timeout: float = 30.0):
        deadline = time.time() + timeout
        while True:
            try:
                self.sock = socket.create_connection(("127.0.0.1", port), timeout=5)
                break
            except OSError:
                if time.time() > deadline:
                    raise
                time.sleep(0.1)
        self.sock.settimeout(30)
        self.buf = b""
        self.lock = threading.Lock()
        self._read()  # greeting
        self.cmd("qmp_capabilities")

    def _read(self) -> dict:
        while True:
            while b"\n" not in self.buf:
                chunk = self.sock.recv(65536)
                if not chunk:
                    raise ConnectionError("QMP closed")
                self.buf += chunk
            line, self.buf = self.buf.split(b"\n", 1)
            if not line.strip():
                continue
            msg = json.loads(line)
            if "event" in msg:
                continue
            return msg

    def cmd(self, name: str, **args) -> dict:
        with self.lock:
            req = {"execute": name}
            if args:
                req["arguments"] = args
            self.sock.sendall(json.dumps(req).encode() + b"\n")
            resp = self._read()
        if "error" in resp:
            raise RuntimeError(f"QMP {name}: {resp['error']}")
        return resp.get("return")

    def key(self, *keys: str, hold_ms: int = 80):
        self.cmd("send-key", keys=[{"type": "qcode", "data": k} for k in keys], **{"hold-time": hold_ms})

    def close(self):
        try:
            self.sock.close()
        except OSError:
            pass


# --------------------------------------------------------------------------- assets / menu detector
def load_qoi(path: Path) -> np.ndarray:
    import qoi

    a = qoi.read(str(path))
    if a.shape[2] == 3:
        a = np.concatenate([a, np.full(a.shape[:2] + (1,), 255, np.uint8)], axis=2)
    return a


def composite(dst: np.ndarray, spr: np.ndarray, x: int, y: int):
    h, w = spr.shape[:2]
    h = min(h, dst.shape[0] - y)
    w = min(w, dst.shape[1] - x)
    s = spr[:h, :w].astype(np.float32)
    al = s[..., 3:4] / 255.0
    d = dst[y : y + h, x : x + w].astype(np.float32)
    dst[y : y + h, x : x + w] = (s[..., :3] * al + d * (1 - al)).astype(np.uint8)


SMALL = (160, 90)


def small_gray(img: np.ndarray) -> np.ndarray:
    g = Image.fromarray(img[..., :3]).convert("L").resize(SMALL, Image.BILINEAR)
    v = np.asarray(g, np.float32)
    v -= v.mean()
    n = np.linalg.norm(v)
    return v / n if n > 1e-6 else v


class MenuRef:
    """Reference images of the menu built from the assets, used to detect the menu on screen."""

    def __init__(self, assets: Path):
        self.ok = False
        try:
            bg = load_qoi(assets / "bg.qoi")[..., :3].copy()
            lay = {}
            for line in (assets / "layout.txt").read_text().splitlines():
                line = line.split("#", 1)[0].split()
                if len(line) == 3:
                    lay[line[0]] = (int(line[1]), int(line[2]))
            self.refs = {}
            for sel in ("windows", "nixos"):
                for cnt in (True, False):
                    im = bg.copy()
                    composite(im, load_qoi(assets / f"btn_windows{'_sel' if sel == 'windows' else ''}.qoi"), *lay["windows"])
                    composite(im, load_qoi(assets / f"btn_nixos{'_sel' if sel == 'nixos' else ''}.qoi"), *lay["nixos"])
                    if cnt:
                        composite(im, load_qoi(assets / "count_9.qoi"), *lay["count"])
                    self.refs[(sel, cnt)] = small_gray(im)
            # button rectangles (canvas coords) for selection detection
            self.btn = {}
            for k in ("windows", "nixos"):
                spr = load_qoi(assets / f"btn_{k}.qoi")
                self.btn[k] = (lay[k][0], lay[k][1], spr.shape[1], spr.shape[0])
            self.btn_ref = {}
            for k in ("windows", "nixos"):
                for s in ("", "_sel"):
                    im = bg.copy()
                    composite(im, load_qoi(assets / f"btn_{k}{s}.qoi"), *lay[k])
                    x, y, w, h = self.btn[k]
                    self.btn_ref[(k, s)] = np.asarray(Image.fromarray(im[y : y + h, x : x + w]).convert("L"), np.float32)
            self.ok = True
        except Exception as e:  # noqa: BLE001
            log(f"menu reference unavailable ({e}); menu detection disabled")

    def score(self, frame: np.ndarray) -> tuple[float, str | None]:
        """Return (best correlation with any menu variant, selected button guess)."""
        if not self.ok:
            return 0.0, None
        canvas = to_canvas(frame)
        s = small_gray(canvas)
        best = max(float((s * r).sum()) for r in self.refs.values())
        sel = None
        if best > 0.6:
            d = {}
            g = np.asarray(Image.fromarray(canvas).convert("L"), np.float32)
            for k in ("windows", "nixos"):
                x, y, w, h = self.btn[k]
                patch = g[y : y + h, x : x + w]
                d[k] = float(np.abs(patch - self.btn_ref[(k, "_sel")]).mean() - np.abs(patch - self.btn_ref[(k, "")]).mean())
            sel = "windows" if d["windows"] < d["nixos"] else "nixos"
        return best, sel


def to_canvas(frame: np.ndarray) -> np.ndarray:
    """Map a screendump back to the 640x360 canvas (integer scale, centred)."""
    h, w = frame.shape[:2]
    k = max(1, min(w // 640, h // 360))
    x0, y0 = (w - 640 * k) // 2, (h - 360 * k) // 2
    c = frame[y0 : y0 + 360 * k, x0 : x0 + 640 * k, :3]
    if k > 1:
        c = np.asarray(Image.fromarray(c).resize((640, 360), Image.BOX))
    return np.ascontiguousarray(c)


# --------------------------------------------------------------------------- recorder
@dataclass
class Frame:
    idx: int
    t: float
    size: tuple[int, int] = (0, 0)
    mean: float = 0.0
    menu: float = 0.0
    sel: str | None = None
    diff: float = 0.0


class Recorder:
    def __init__(self, qmp: QMP, outdir: Path, t0: float, menu: MenuRef, fmt: str, fps: float, workers: int = 3):
        self.qmp, self.outdir, self.t0, self.menu, self.fmt = qmp, outdir, t0, menu, fmt
        self.period = 1.0 / fps if fps > 0 else 0.0
        self.frames: dict[int, Frame] = {}
        self.q: queue.Queue = queue.Queue()
        self.stop = threading.Event()
        self.lock = threading.Lock()
        self.prev_small: dict[int, np.ndarray] = {}
        (outdir / "frames").mkdir(parents=True, exist_ok=True)
        self.th = [threading.Thread(target=self._grab, daemon=True)]
        self.th += [threading.Thread(target=self._convert, daemon=True) for _ in range(workers)]
        for t in self.th:
            t.start()

    def _grab(self):
        i = 0
        nxt = time.time()
        while not self.stop.is_set():
            now = time.time()
            if now < nxt:
                time.sleep(nxt - now)
            nxt = max(nxt + self.period, time.time() - self.period)
            raw = self.outdir / "frames" / f"f{i:05d}.{self.fmt}"
            t = time.time() - self.t0
            try:
                args = {"filename": str(raw).replace("\\", "/")}
                if self.fmt == "png":
                    args["format"] = "png"
                self.qmp.cmd("screendump", **args)
            except Exception as e:  # noqa: BLE001
                if not self.stop.is_set():
                    log(f"screendump failed: {e}")
                break
            with self.lock:
                self.frames[i] = Frame(i, t)
            self.q.put((i, raw))
            i += 1
            # backpressure: don't let the conversion queue explode
            while self.q.qsize() > 12 and not self.stop.is_set():
                time.sleep(0.01)

    def _convert(self):
        while True:
            item = self.q.get()
            if item is None:
                return
            i, raw = item
            try:
                im = Image.open(raw)
                im.load()
                arr = np.asarray(im.convert("RGB"))
                if self.fmt != "png":
                    im.convert("RGB").save(raw.with_suffix(".png"), compress_level=1)
                    raw.unlink()
                score, sel = self.menu.score(arr)
                sm = np.asarray(Image.fromarray(arr).convert("L").resize((64, 36)), np.float32)
                with self.lock:
                    f = self.frames[i]
                    f.size = (arr.shape[1], arr.shape[0])
                    f.mean = float(arr.mean())
                    f.menu, f.sel = score, sel
                    self.prev_small[i] = sm
                    if i - 1 in self.prev_small:
                        f.diff = float(np.abs(sm - self.prev_small[i - 1]).mean())
            except Exception as e:  # noqa: BLE001
                log(f"convert {raw}: {e}")

    def done_frames(self) -> list[Frame]:
        with self.lock:
            return [f for f in sorted(self.frames.values(), key=lambda f: f.idx) if f.size != (0, 0)]

    def finish(self):
        self.stop.set()
        self.th[0].join(timeout=30)
        for _ in self.th[1:]:
            self.q.put(None)
        for t in self.th[1:]:
            t.join(timeout=120)


# --------------------------------------------------------------------------- ESP
def build_stubs():
    log("building stubs ...")
    subprocess.run(["cargo", "build", "--release"], cwd=STUB_DIR, check=True)


def make_esp(esp: Path, boot_efi: Path | None, assets: Path | None, win_on_esp: bool, nix_on_esp: bool = True):
    if esp.exists():
        shutil.rmtree(esp)
    (esp / "EFI" / "BOOT").mkdir(parents=True)
    if boot_efi:
        shutil.copy2(boot_efi, esp / "EFI" / "BOOT" / "BOOTX64.EFI")
        lain = esp / "EFI" / "lain"
        lain.mkdir(parents=True)
        shutil.copy2(boot_efi, lain / "lainboot.efi")
        if assets and assets.is_dir():
            shutil.copytree(assets, lain / "assets")
    if nix_on_esp:
        (esp / "EFI" / "systemd").mkdir(parents=True)
        shutil.copy2(STUB_BIN / "stub_nixos.efi", esp / "EFI" / "systemd" / "systemd-bootx64.efi")
    if win_on_esp:
        (esp / "EFI" / "Microsoft" / "Boot").mkdir(parents=True)
        shutil.copy2(STUB_BIN / "stub_windows.efi", esp / "EFI" / "Microsoft" / "Boot" / "bootmgfw.efi")


# --------------------------------------------------------------------------- scenario runner
@dataclass
class Scenario:
    name: str
    desc: str
    expect: str  # WIN_OK / NIX_OK
    timeout: float
    win_disk2: bool = False
    no_windows: bool = False  # no bootmgfw.efi anywhere
    disk2_bootindex: bool = False  # True: firmware connects disk 2 itself; False: the app must connect it
    oneshot: str | None = None  # expected ONESHOT= value; "" -> must be <unset>
    steps: str = ""  # see Run.drive
    boot: str = "app"  # app | stub_windows | stub_nixos


class Run:
    def __init__(self, sc: Scenario, args, menu: MenuRef, intro_s: float):
        self.sc, self.args, self.menu, self.intro_s = sc, args, menu, intro_s
        self.dir = OUT / sc.name
        self.notes: list[str] = []
        self.events: dict[str, float] = {}

    def serial(self) -> str:
        try:
            return (self.dir / "serial.log").read_bytes().decode("utf-8", "replace")
        except OSError:
            return ""

    def ev(self, name: str):
        t = time.time() - self.t0
        self.events.setdefault(name, t)
        log(f"  [{t:6.2f}s] {name}")

    # -------------------------------------------------- waits
    def wait_for(self, pred, timeout: float, poll: float = 0.05):
        end = time.time() + timeout
        while time.time() < end:
            r = pred()
            if r:
                return r
            if self.proc.poll() is not None:
                return None
            time.sleep(poll)
        return None

    def app_started(self):
        """First frame of the app: GOP switched to a 640k x 360k mode and something non-black."""
        for f in self.rec.done_frames():
            w, h = f.size
            if w % 640 == 0 and h % 360 == 0 and w // 640 == h // 360 and w >= 1280 and f.mean > 3:
                return f
        return None

    def menu_frame(self, after: float = 0.0, sel: str | None = None):
        for f in self.rec.done_frames():
            if f.t >= after and f.menu >= self.args.menu_thresh and (sel is None or f.sel == sel):
                return f
        return None

    # -------------------------------------------------- main
    def run(self) -> bool:
        sc, args = self.sc, self.args
        if self.dir.exists():
            shutil.rmtree(self.dir)
        self.dir.mkdir(parents=True)
        esp = self.dir / "esp"
        if sc.boot == "app":
            make_esp(esp, args.app, args.assets, win_on_esp=not (sc.win_disk2 or sc.no_windows))
        else:
            make_esp(esp, STUB_BIN / f"{sc.boot}.efi", None, win_on_esp=True)
        drives = ["-drive", "file=fat:rw:esp,format=raw,if=none,id=esp,cache=writethrough",
                  "-device", "ahci,id=ahci", "-device", "ide-hd,drive=esp,bus=ahci.0,bootindex=1"]
        if sc.win_disk2:
            esp2 = self.dir / "esp2"
            esp2.mkdir()
            (esp2 / "EFI" / "Microsoft" / "Boot").mkdir(parents=True)
            shutil.copy2(STUB_BIN / "stub_windows.efi", esp2 / "EFI" / "Microsoft" / "Boot" / "bootmgfw.efi")
            drives += ["-drive", "file=fat:rw:esp2,format=raw,if=none,id=esp2,cache=writethrough",
                       "-device", "ide-hd,drive=esp2,bus=ahci.1" + (",bootindex=2" if sc.disk2_bootindex else "")]
        shutil.copy2(OVMF_VARS, self.dir / "vars.fd")
        port = args.port
        xres, yres = args.res
        cmd = [str(QEMU), "-machine", "q35", "-accel", args.accel, "-m", "2048", "-smp", "1",
               "-drive", f"if=pflash,format=raw,unit=0,readonly=on,file={OVMF_CODE.as_posix()}",
               "-drive", "if=pflash,format=raw,unit=1,file=vars.fd",
               *drives,
               "-device", f"VGA,xres={xres},yres={yres},vgamem_mb={args.vgamem},edid=on",
               "-display", "none", "-serial", "file:serial.log",
               "-qmp", f"tcp:127.0.0.1:{port},server=on,wait=off",
               "-nic", "none", "-boot", "menu=off", "-no-reboot"]
        (self.dir / "qemu_cmd.txt").write_text(subprocess.list2cmdline(cmd))
        log(f"=== {sc.name}: {sc.desc}")
        self.t0 = time.time()
        self.proc = subprocess.Popen(cmd, cwd=self.dir, stdout=open(self.dir / "qemu_stdout.txt", "wb"),
                                     stderr=subprocess.STDOUT)
        ok = False
        qmp = None
        try:
            qmp = QMP(port)
            self.qmp = qmp
            self.rec = Recorder(qmp, self.dir, self.t0, self.menu, args.dump_format, args.fps)
            ok = self.drive()
        except Exception as e:  # noqa: BLE001
            self.notes.append(f"harness error: {e!r}")
            ok = False
        finally:
            if hasattr(self, "rec"):
                self.rec.finish()
            try:
                if qmp:
                    qmp.cmd("quit")
            except Exception:  # noqa: BLE001
                pass
            if qmp:
                qmp.close()
            try:
                self.proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                self.proc.kill()
        self.report(ok)
        return ok

    def drive(self) -> bool:
        sc = self.sc
        deadline = self.t0 + sc.timeout
        steps = sc.steps

        if steps == "error_recovery":
            return self.drive_error_recovery(deadline)

        if sc.boot == "app" and steps:
            if steps.startswith("intro:"):
                # key during the intro
                f = self.wait_for(self.app_started, timeout=deadline - time.time())
                if not f:
                    self.notes.append("app start (intro) never detected on screen")
                    return False
                self.ev(f"app start detected (frame {f.idx} t={f.t:.2f}s, {f.size[0]}x{f.size[1]})")
                self.events["app_start"] = f.t
                time.sleep(self.args.skip_delay)
                key = steps.split(":", 1)[1]
                self.qmp.key(key)
                self.ev(f"sent '{key}' during intro")
                self.events["skip_key"] = time.time() - self.t0
            else:
                mf = self.wait_for(self.menu_frame, timeout=deadline - time.time())
                if not mf:
                    self.notes.append("menu never detected on screen")
                    return False
                self.ev(f"menu detected (frame {mf.idx}, t={mf.t:.2f}s, score={mf.menu:.3f}, sel={mf.sel})")
                self.events["menu"] = mf.t
                time.sleep(self.args.menu_settle)
                for k in steps.split(","):
                    self.qmp.key(k)
                    self.ev(f"sent '{k}'")
                    self.events.setdefault("first_key", time.time() - self.t0)
                    time.sleep(0.6)

        found = self.wait_for(lambda: WIN_OK in self.serial() or NIX_OK in self.serial(),
                              timeout=max(0.0, deadline - time.time()))
        s = self.serial()
        if found:
            self.ev("stub banner on serial")
            self.events["booted"] = time.time() - self.t0
            # wait for ONESHOT line / settle, record the stub screen for a moment
            self.wait_for(lambda: "STUB: HALT" in self.serial(), timeout=5)
            time.sleep(1.0)
            s = self.serial()
        else:
            self.notes.append(f"timeout after {sc.timeout:.0f}s without a stub banner")
            if self.proc.poll() is not None:
                self.notes.append(f"QEMU exited with {self.proc.returncode}")

        ok = sc.expect in s
        other = NIX_OK if sc.expect == WIN_OK else WIN_OK
        if other in s:
            ok = False
            self.notes.append(f"wrong OS booted: saw '{other}'")
        if sc.oneshot is not None:
            line = next((l.strip() for l in s.splitlines() if l.strip().startswith("ONESHOT=")), None)
            want = f"ONESHOT={sc.oneshot}" if sc.oneshot else "ONESHOT=<unset>"
            if line != want:
                ok = False
                self.notes.append(f"expected '{want}', got '{line}'")
            else:
                self.notes.append(f"serial: {line}")
            attrs = next((l.strip() for l in s.splitlines() if l.strip().startswith("ONESHOT_ATTRS")), None)
            if attrs:
                self.notes.append(f"serial: {attrs}")
        return ok

    def drive_error_recovery(self, deadline: float) -> bool:
        """No Windows anywhere: expect the error text screen, then a key brings the menu back."""
        mf = self.wait_for(self.menu_frame, timeout=deadline - time.time())
        if not mf:
            self.notes.append("menu never detected on screen")
            return False
        self.ev(f"menu detected (t={mf.t:.2f}s)")
        self.events["menu"] = mf.t
        marker = "not found on any file system"
        err = self.wait_for(lambda: marker in self.serial(), timeout=deadline - time.time())
        if not err:
            self.notes.append(f"error message '{marker}' never appeared on the console/serial")
            return False
        self.ev("boot error shown on console")
        self.events["error"] = time.time() - self.t0
        time.sleep(1.5)
        self.qmp.key("spc")
        self.ev("sent 'spc' to dismiss the error")
        t_key = time.time() - self.t0
        back = self.wait_for(lambda: self.menu_frame(after=t_key), timeout=min(20, deadline - time.time()))
        if not back:
            self.notes.append("menu did not come back after dismissing the error")
            return False
        self.ev(f"menu back (t={back.t:.2f}s)")
        self.notes.append(f"error dismissed -> menu back in {back.t - t_key:.2f}s")
        if WIN_OK in self.serial() or NIX_OK in self.serial():
            self.notes.append("unexpected stub banner")
            return False
        time.sleep(2.0)  # record a bit of the restored menu
        return True

    # -------------------------------------------------- report
    def analyse(self):
        fr = self.rec.done_frames() if hasattr(self, "rec") else []
        if not fr:
            return
        dur = fr[-1].t - fr[0].t
        self.notes.append(f"{len(fr)} frames captured, {len(fr) / max(dur, 1e-3):.1f} fps avg screendump rate")
        sizes = []
        for f in fr:
            if not sizes or sizes[-1][0] != f.size:
                sizes.append((f.size, f.t))
        self.notes.append("resolutions: " + ", ".join(f"{w}x{h}@{t:.1f}s" for (w, h), t in sizes))
        # per-frame table for later inspection
        with open(self.dir / "frames.tsv", "w") as fh:
            fh.write("idx\tt\tw\th\tmean\tmenu\tsel\tdiff\n")
            for f in fr:
                fh.write(f"{f.idx}\t{f.t:.3f}\t{f.size[0]}\t{f.size[1]}\t{f.mean:.1f}\t{f.menu:.3f}\t{f.sel}\t{f.diff:.2f}\n")
        if self.sc.boot != "app":
            return
        st = self.app_started()
        menu = [f for f in fr if f.menu >= self.args.menu_thresh]
        if st:
            self.events.setdefault("app_start", st.t)
        if menu:
            m0 = menu[0]
            self.events.setdefault("menu", m0.t)
            self.events["menu_first"] = m0.t
            self.events["menu_last"] = menu[-1].t
            sels = []
            for f in menu:
                if not sels or sels[-1][0] != f.sel:
                    sels.append((f.sel, f.t))
            self.notes.append("selection on screen: " + " -> ".join(f"{s}@{t:.1f}s" for s, t in sels))
        e = self.events
        self.key_frames(fr, st, menu)
        if "app_start" in e and "menu_first" in e:
            self.notes.append(f"app start -> menu visible: {e['menu_first'] - e['app_start']:.2f}s "
                              f"(intro.bin nominal {self.intro_s:.2f}s + ~0.3s fades)")
        if "menu_first" in e and "booted" in e and not self.sc.steps:
            self.notes.append(f"menu visible -> stub banner: {e['booted'] - e['menu_first']:.2f}s (expect ~10.5s)")
        if "menu_last" in e and "booted" in e:
            self.notes.append(f"last menu frame -> stub banner: {e['booted'] - e['menu_last']:.2f}s (TV-off ~0.5s + chainload)")
        if "skip_key" in e and "menu_first" in e:
            self.notes.append(f"skip key -> menu visible: {e['menu_first'] - e['skip_key']:.2f}s")
        if "first_key" in e and "booted" in e:
            self.notes.append(f"last key -> stub banner: {e['booted'] - e['first_key']:.2f}s")
    def key_frames(self, fr: list[Frame], st: Frame | None, menu: list[Frame]):
        """Copy a few representative frames to key_*.png for quick visual review."""
        pick: dict[str, Frame] = {}
        if st:
            intro = [f for f in fr if f.t >= st.t and (not menu or f.t < menu[0].t)]
            if intro:
                pick["intro_start"] = intro[min(2, len(intro) - 1)]
                pick["intro_mid"] = intro[len(intro) // 2]
                pick["intro_end"] = intro[-1]
        if menu:
            pick["menu_first"] = menu[0]
            pick["menu_mid"] = menu[len(menu) // 2]
            pick["menu_last"] = menu[-1]
            if any(f.sel == "nixos" for f in menu):
                pick["menu_nixos_sel"] = next(f for f in menu if f.sel == "nixos")
            booted = self.events.get("booted", fr[-1].t)
            off = [f for f in fr if menu[-1].t < f.t < booted]
            for j, f in enumerate(off[:: max(1, len(off) // 6)][:6]):
                pick[f"tvoff_{j}"] = f
        pick["final"] = fr[-1]
        for label, f in pick.items():
            src = self.dir / "frames" / f"f{f.idx:05d}.png"
            if src.exists():
                shutil.copy2(src, self.dir / f"key_{label}_t{f.t:05.2f}.png")

    def make_video(self):
        fr = self.rec.done_frames() if hasattr(self, "rec") else []
        fr = [f for f in fr if (self.dir / "frames" / f"f{f.idx:05d}.png").exists()]
        if len(fr) < 2:
            return
        # dominant resolution
        from collections import Counter

        w, h = Counter(f.size for f in fr).most_common(1)[0][0]
        lst = self.dir / "frames" / "concat.txt"
        with open(lst, "w") as fh:
            for a, b in zip(fr, fr[1:] + [None]):
                fh.write(f"file 'f{a.idx:05d}.png'\n")
                fh.write(f"duration {((b.t - a.t) if b else 0.1):.4f}\n")
            fh.write(f"file 'f{fr[-1].idx:05d}.png'\n")
        import imageio_ffmpeg

        ff = imageio_ffmpeg.get_ffmpeg_exe()
        mp4 = self.dir / f"{self.sc.name}.mp4"
        vf = (f"scale={w}:{h}:force_original_aspect_ratio=decrease:flags=neighbor,"
              f"pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,format=yuv420p")
        r = subprocess.run([ff, "-y", "-loglevel", "error", "-f", "concat", "-safe", "0", "-i", "concat.txt",
                            "-vf", vf, "-r", "30", "-c:v", "libx264", "-preset", "veryfast", "-crf", "20",
                            str(mp4)], cwd=self.dir / "frames", capture_output=True, text=True)
        if r.returncode != 0:
            self.notes.append(f"ffmpeg failed: {r.stderr.strip()[:300]}")
        else:
            self.notes.append(f"video: {mp4}")
            if self.args.keep_every > 1:
                for f in fr:
                    if f.idx % self.args.keep_every:
                        (self.dir / "frames" / f"f{f.idx:05d}.png").unlink(missing_ok=True)

    def report(self, ok: bool):
        try:
            self.analyse()
            self.make_video()
        except Exception as e:  # noqa: BLE001
            self.notes.append(f"report error: {e!r}")
        self.ok = ok
        status = "PASS" if ok else "FAIL"
        lines = [f"{status} {self.sc.name}: {self.sc.desc}"] + [f"    {n}" for n in self.notes]
        ser = self.serial()
        stub_lines = [l.strip() for l in ser.splitlines() if l.strip().startswith(("STUB:", "ONESHOT"))]
        lines.append(f"    serial stub lines: {stub_lines}")
        text = "\n".join(lines)
        (self.dir / "result.txt").write_text(text + "\n")
        print(text, flush=True)


# --------------------------------------------------------------------------- main
def intro_seconds(assets: Path | None) -> float:
    try:
        with open(assets / "intro.bin", "rb") as fh:
            hdr = fh.read(16)
        magic, w, h, fps, n = struct.unpack("<8sHHHH", hdr)
        return n / fps if magic == b"LAINVID1" and fps else 0.0
    except Exception:  # noqa: BLE001
        return 0.0


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("-s", "--scenarios", default=None, help="comma list, e.g. a,b,c,d,e,f (default: all)")
    ap.add_argument("--stub-only", action="store_true", help="no app: boot the stubs directly to validate the harness")
    ap.add_argument("--app", type=Path, default=DIST / "lainboot.efi")
    ap.add_argument("--assets", type=Path, default=None, help="default: <app dir>/assets")
    ap.add_argument("--accel", default="tcg", help="tcg (default) or whpx")
    ap.add_argument("--res", default="1920x1080", help="VGA EDID preferred mode")
    ap.add_argument("--port", type=int, default=4447)
    ap.add_argument("--vgamem", type=int, default=16,
                    help="VGA memory in MB; OVMF only offers modes that fit: 16 -> max 2560x1440 (k=4), 64 -> 3840x2160 (k=6)")
    ap.add_argument("--fps", type=float, default=30.0, help="max screendump rate (0 = as fast as possible)")
    ap.add_argument("--keep-every", type=int, default=1, help="after the MP4 is made keep only every Nth frame PNG (+ key frames)")
    ap.add_argument("--dump-format", default="ppm", choices=["ppm", "png"])
    ap.add_argument("--menu-thresh", type=float, default=0.85, help="correlation needed to call a frame 'menu'")
    ap.add_argument("--menu-settle", type=float, default=1.0, help="seconds to wait after menu detection before keys")
    ap.add_argument("--skip-delay", type=float, default=0.8, help="seconds after intro start to press the skip key")
    ap.add_argument("--timeout-scale", type=float, default=1.0)
    ap.add_argument("--no-build", action="store_true")
    args = ap.parse_args()
    args.res = tuple(int(v) for v in args.res.lower().split("x"))
    if args.assets is None:
        args.assets = args.app.parent / "assets"
        if not args.assets.is_dir():
            args.assets = ROOT / "assets"

    for p in (QEMU, OVMF_CODE, OVMF_VARS):
        if not p.exists():
            sys.exit(f"missing {p} (see test/README or unpack QEMU into test/qemu/qemu)")
    if not args.no_build:
        build_stubs()

    intro_s = intro_seconds(args.assets)
    T = args.timeout_scale
    if args.stub_only:
        scs = [
            Scenario("stub_win", "BOOTX64 = windows stub", WIN_OK, 60 * T, boot="stub_windows"),
            Scenario("stub_nix", "BOOTX64 = nixos stub (OneShot unset)", NIX_OK, 60 * T, oneshot="", boot="stub_nixos"),
        ]
    else:
        if not args.app.exists():
            sys.exit(f"app not found: {args.app} (use --stub-only to validate the harness)")
        base = 25 + intro_s * 3
        scs = [
            Scenario("a", "no input -> Windows after intro + 10 s", WIN_OK, (base + 25) * T),
            Scenario("b", "down, ret -> NixOS (no OneShot)", NIX_OK, (base + 20) * T, oneshot="", steps="down,ret"),
            Scenario("c", "down, g -> NixOS + ONESHOT=10", NIX_OK, (base + 20) * T, oneshot="10", steps="down,g"),
            Scenario("d", "key during intro skips it (then Windows by timeout)", WIN_OK, (base + 25) * T, steps="intro:spc"),
            Scenario("e", "Windows only on a 2nd disk (bootindex=2), no input", WIN_OK, (base + 25) * T,
                     win_disk2=True, disk2_bootindex=True),
            Scenario("e2", "Windows only on a 2nd disk NOT connected by firmware, no input", WIN_OK, (base + 25) * T,
                     win_disk2=True),
            Scenario("f", "down, up (cancels countdown), ret -> Windows", WIN_OK, (base + 20) * T, steps="down,up,ret"),
            Scenario("g", "no Windows anywhere -> error text, key -> back to menu", WIN_OK, (base + 30) * T,
                     no_windows=True, steps="error_recovery"),
        ]
    if args.scenarios:
        want = set(args.scenarios.split(","))
        scs = [s for s in scs if s.name in want]

    menu = MenuRef(args.assets) if not args.stub_only else MenuRef(Path("/nonexistent"))
    OUT.mkdir(exist_ok=True)
    results = []
    for sc in scs:
        r = Run(sc, args, menu, intro_s)
        results.append((sc.name, r.run()))
    print("\n==== summary ====")
    for n, ok in results:
        print(f"{'PASS' if ok else 'FAIL'}  {n}")
    sys.exit(0 if all(ok for _, ok in results) else 1)


if __name__ == "__main__":
    main()
