# lain-boot

Menú de arranque UEFI animado, inspirado en *Serial Experiments Lain*, para elegir entre **Windows** y
**NixOS** al encender el PC. Está escrito en Rust (`no_std`) y es una aplicación UEFI propia, no un tema de GRUB:
por eso puede reproducir video y animar el menú.

## Qué ofrece
- **Intro en video** de unos 3 s, sin audio. Cualquier tecla la salta.
- **Menú con filtro CRT animado:** scanlines, viñeta, grano, parpadeo y una banda de brillo que baja.
- **Apagado de tele vieja** al elegir un sistema.
- **Arranque automático de Windows** a los 10 s si no tocas nada.
- **Acceso a las generaciones de NixOS** con la tecla `g`.
- **Escalado entero** desde un lienzo de 640x360, hasta 2560x1440. En pantallas mayores, la imagen queda centrada.
- **Tolerante a fallos:** si falta un asset, dibuja un menú básico; si no hay gráficos, usa un menú de texto; si un
  sistema no arranca, muestra el error y vuelve al menú.

## Controles
| Tecla | Acción |
|---|---|
| Cualquiera, durante la intro | Saltar la intro |
| `↑` / `↓` | Elegir Windows / NixOS y cancelar la cuenta regresiva |
| `Enter` | Arrancar el sistema seleccionado |
| `g`, con NixOS seleccionado | Arrancar NixOS mostrando antes el menú de systemd-boot |

## Cómo funciona
1. La UEFI abre `\EFI\lain\lainboot.efi`, que carga los assets de la carpeta `assets` que tiene al lado.
2. Reproduce la intro y muestra el menú.
3. Al elegir, le pasa el control al cargador original del sistema:
   - **NixOS:** `\EFI\systemd\systemd-bootx64.efi`, en la misma partición EFI que lain-boot.
   - **Windows:** el primer `\EFI\Microsoft\Boot\bootmgfw.efi` que encuentre en cualquier disco.

No reemplaza ni modifica esos cargadores, y no escribe en los discos. Con `g` solo crea una variable UEFI temporal
(`LoaderConfigTimeoutOneShot`), que se pierde al apagar.

## Requisitos
- PC x86_64 con UEFI y **Secure Boot apagado** (`lainboot.efi` no está firmado).
- systemd-boot instalado en la misma partición EFI donde copies lain-boot. GRUB no sirve como destino.
- Windows instalado en modo UEFI, en el mismo disco o en otro.
- Unos 20 MB libres en la partición EFI.

## Instalación
> **Antes de empezar:** ten a mano un USB de rescate. Si usas BitLocker, guarda también la clave de recuperación:
> Windows puede pedirla al cambiar el arranque.

`dist/EFI/lain/` trae la versión ya compilada. Los ejemplos suponen que la partición EFI está montada en `/boot`.

### 1. Copiar los archivos
**En NixOS**, copia `dist/EFI/lain/` como `lain-boot/` junto a tu configuración, importa este módulo y haz rebuild:

```nix
# lain-boot.nix
{ lib, ... }:
let
  dir = ./lain-boot;
  assets = builtins.readDir (dir + "/assets");
in
{
  boot.loader.systemd-boot.extraFiles =
    { "EFI/lain/lainboot.efi" = dir + "/lainboot.efi"; }
    // lib.mapAttrs' (n: _: lib.nameValuePair "EFI/lain/assets/${n}" (dir + "/assets/${n}")) assets;
}
```

Si tu configuración es un flake en git, haz `git add` de los archivos nuevos o Nix no los verá.

**En otra distro con systemd-boot** (no probado; el menú seguirá diciendo "NixOS"):

```bash
sudo mkdir -p /boot/EFI/lain
sudo cp -r dist/EFI/lain/. /boot/EFI/lain/
```

### 2. Crear la entrada de arranque
Mira con `lsblk` cuál es tu partición EFI y cambia el disco y el número. Por ejemplo, para `/dev/nvme0n1p2`:

```bash
sudo efibootmgr -c -d /dev/nvme0n1 -p 2 -L Lain -l '\EFI\lain\lainboot.efi'
```

La entrada nueva queda primera en el orden de arranque. Compruébalo con `efibootmgr`.

### Si algo falla o quieres quitarlo
Abre el menú de arranque de tu placa (F8, F11, F12 o similar) y elige "Linux Boot Manager" o "Windows Boot Manager".
Para desinstalarlo, busca el número de "Lain" con `efibootmgr`, bórralo con `sudo efibootmgr -b XXXX -B` y elimina
`EFI/lain` de la partición EFI (en NixOS, quita el módulo y haz rebuild).

## Compilar
Necesitas Rust 1.88 o posterior, con rustup:

```bash
rustup target add x86_64-unknown-uefi
cd app && ./build.sh
```

El resultado queda en `dist/EFI/lain/`. El script usa `assets/` si existe; si no, los de prueba de
`app/placeholder-assets/`.

## Personalizar
Cambia los archivos de `assets/` y vuelve a compilar, o reemplázalos directamente en `EFI/lain/assets/`:

| Archivo | Contenido |
|---|---|
| `intro.bin` | Video de la intro (formato propio, descrito en [`SPEC.md`](SPEC.md)) |
| `bg.qoi` | Fondo del menú, 640x360 |
| `btn_*.qoi` | Botones, normales y seleccionados (`_sel`) |
| `count_0.qoi` … `count_10.qoi` | Textos de la cuenta regresiva |
| `layout.txt` | Posición de los botones y de la cuenta regresiva |

Las imágenes usan el formato [QOI](https://qoiformat.org). Para regenerar los assets originales, desde la raíz del repo:

```bash
python -m venv .venv
.venv/bin/python -m pip install pillow numpy qoi yt-dlp imageio-ffmpeg
bash tools/fetch_raw.sh
.venv/bin/python -I tools/make_assets.py
```

En Windows, usa Git Bash y cambia `.venv/bin/` por `.venv/Scripts/`.

## Probar sin reiniciar
Las pruebas arrancan el menú en QEMU con OVMF y sistemas simulados. Están preparadas para **Windows** (Git Bash) y
necesitan el `.venv` y el target de Rust de las secciones anteriores:

```bash
bash test/get_qemu.sh
.venv/Scripts/python -I test/run_test.py --accel whpx
```

Sin `--accel whpx` también funcionan, pero más lento.

## Limitaciones y seguridad
- Con Secure Boot apagado, nadie comprueba que el cargador no haya sido modificado. Cifra tus discos si te preocupa
  el acceso físico.
- Busca Windows en todos los discos, también en los externos. Desconecta los USB de instalación de Windows si no
  quieres que arranque uno por error.
- Los juegos que exigen Secure Boot no funcionarán mientras esté apagado.
- Los sistemas, sus rutas y los 10 s de espera están fijados en el código.

## Licencia
Copyright (C) 2026 RamsisDev. El código es software libre bajo la **GNU GPL v3 o posterior**
(`GPL-3.0-or-later`), sin ninguna garantía; texto completo en [`LICENSE`](LICENSE).

- Los iconos y las fuentes de los botones y textos vienen de
  [LainGrubTheme](https://github.com/uiriansan/LainGrubTheme) (GPL-3.0).
- **La licencia no cubre** el video de la intro (`intro.bin`) ni la imagen de fondo usada en `bg.qoi`:
  son obras de terceros y sus derechos pertenecen a sus autores.
