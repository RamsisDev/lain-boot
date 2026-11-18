# lain-boot

Menú de arranque UEFI propio (Rust) para elegir entre Windows y NixOS: intro de 3 s, fundido, menú estilo
LainGrubTheme con filtro CRT animado y apagado de tele vieja al elegir. Detalles en `SPEC.md`.

## Regenerar y probar
```bash
.venv/Scripts/python -I tools/make_assets.py          # assets/ desde raw/ (tools/fetch_raw.sh baja raw/)
cd app && ./build.sh && cd ..                         # compila y arma dist/EFI/lain/
.venv/Scripts/python -I test/run_test.py --accel whpx # pruebas en QEMU + OVMF (test/get_qemu.sh baja QEMU)
```
Luego copia `dist/EFI/lain/*` a `../nixos-config/lain-boot/` y haz rebuild en NixOS.

## Ojo
- **Mantener privado:** contiene frames de un video de YouTube, una imagen de Pinterest e iconos de
  LainGrubTheme (GPL-3.0).
- No está firmado: no arranca con Secure Boot encendido.
