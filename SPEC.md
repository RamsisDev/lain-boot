# lain-boot — contrato compartido

Menú de arranque UEFI propio (Rust, `x86_64-unknown-uefi`) para una PC con dual boot:
Windows 11 (otro disco) + NixOS (systemd-boot con timeout 0). Sustituye a GRUB porque GRUB no
reproduce video ni anima nada.

## Repo
```
lain-boot/
  SPEC.md        este contrato (no cambiarlo sin avisar)
  .venv/         Python compartido: pillow, numpy, yt-dlp, imageio-ffmpeg (ffmpeg en
                 imageio_ffmpeg.get_ffmpeg_exe()), qoi. Usar .venv/Scripts/python -I
  raw/           descargas (NO confiables, gitignored): clip de YouTube, imagen, clon de LainGrubTheme
  tools/         scripts Python que generan assets/ desde raw/
  assets/        assets generados (los que lee la app)
  app/           crate Rust de la app UEFI -> lainboot.efi
  test/          arnés QEMU + OVMF, stubs EFI, capturas
  dist/          resultado instalable: dist/EFI/lain/lainboot.efi + dist/EFI/lain/assets/*
```

## Lienzo y escalado
- Todo se diseña en un lienzo interno de **640x360** (16:9).
- La app elige el modo GOP más grande con `w = 640*k` y `h = 360*k` (k entero: 1920x1080 -> 3,
  2560x1440 -> 4). Si no hay ninguno: deja el modo actual, usa k = min(w/640, h/360) (mínimo 1)
  y centra con bordes negros.
- El escalado es por vecino más cercano (pixel art); el filtro CRT se aplica a resolución de salida.

## Assets (en `\EFI\lain\assets\`, junto a `\EFI\lain\lainboot.efi`)
Todos los formatos de imagen son **QOI estándar** (https://qoiformat.org). Coordenadas en el lienzo 640x360.
- `intro.bin`: video de intro. Cabecera de 16 bytes en little endian: magic `LAINVID1` (8 bytes), u16 ancho (640),
  u16 alto (360), u16 fps, u16 número de frames. Luego, por cada frame: u32 longitud + bytes QOI del frame (RGB o RGBA).
  Unos 3 s; fps <= 30. Tamaño total objetivo < 25 MB.
- `bg.qoi`: fondo del menú, 640x360, opaco. Incluye la decoración estilo LainGrubTheme, pero NO los botones ni la cuenta regresiva.
- `btn_windows.qoi`, `btn_windows_sel.qoi`, `btn_nixos.qoi`, `btn_nixos_sel.qoi`: sprites RGBA (alfa real) de botón
  normal y seleccionado. Grandes: unos 220x40 o más en el lienzo, fáciles de leer a 3x.
- `count_0.qoi` … `count_10.qoi`: sprites RGBA del texto de la cuenta regresiva (por ejemplo "windows en 7").
  Todos del mismo tamaño.
- `layout.txt`: una entrada por línea, `clave x y` con enteros (esquina superior izquierda del sprite). `#` = comentario.
  Claves: `windows`, `nixos`, `count`.

## Comportamiento
1. Inicio: desactivar el watchdog (`set_watchdog_timer(0, 0x10000, None)`), elegir el modo GOP y cargar los assets.
2. **Intro**: reproducir `intro.bin` una vez, a su fps, con el filtro CRT encima. Cualquier tecla la salta.
3. **Transición intro -> menú**: fundido rápido a negro (unos 150 ms) y luego fundido de entrada del menú (unos 150 ms).
4. **Menú**: `bg` + botones (Windows arriba, NixOS abajo) + `count_N`. Selección inicial: **Windows**.
   - Flechas arriba/abajo: cambian la selección y **cancelan** la cuenta regresiva (se oculta `count`).
   - Enter: arranca la opción seleccionada.
   - Sin teclas en **10 s**: arranca Windows.
   - Tecla `g` con NixOS seleccionado: como Enter, pero antes pone la variable de systemd-boot
     `LoaderConfigTimeoutOneShot` = "10" (cadena UTF-16 terminada en NUL, vendor GUID
     4a67b082-0a4c-41cf-b6c7-440b29bb8c4f, atributos BOOTSERVICE|RUNTIME, sin NV) para que se vea el menú de generaciones.
5. **Filtro CRT animado, siempre activo (intro, menú y transiciones)**: scanlines, viñeta, grano o ruido ligero,
   parpadeo sutil de brillo y una banda brillante que baja despacio. Barato: precalcular lo que se pueda.
   Debe ir a 30 fps o más a 2560x1440 en hardware real (CPU de 1 núcleo en UEFI): sin floats por píxel en el bucle caliente.
6. **Al elegir: apagado de tele vieja** (unos 500 ms en total): la imagen se aplasta en vertical hasta una línea
   horizontal brillante, la línea se encoge a un punto y el punto se desvanece a negro. Luego se pasa el control.
7. **Pasar el control (chainload)** con LoadImage + StartImage:
   - NixOS: `\EFI\systemd\systemd-bootx64.efi` en el mismo dispositivo que la app (LoadedImage.device).
   - Windows: recorrer todos los handles con SimpleFileSystem y usar el primero que tenga `\EFI\Microsoft\Boot\bootmgfw.efi`.
   - Si falla: mostrar el error en pantalla con la consola de texto UEFI, esperar una tecla y volver al menú.
8. Sin audio.

## Tiempos
Usar TSC (rdtsc) calibrado contra `boot::stall(100_000)` al inicio, y limitar a 30 fps con stall.
