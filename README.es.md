<div align="center">

<img src="assets/moment_logo.png" width="96" alt="">

# moment.

Recorta, divide y une clips de juegos en Windows, y los deja livianos para Discord.

[![Release](https://img.shields.io/github/v/release/f1oRi14/moment?color=5fbf7f)](https://github.com/f1oRi14/moment/releases/latest)
[![Build](https://github.com/f1oRi14/moment/actions/workflows/windows.yml/badge.svg?branch=main)](https://github.com/f1oRi14/moment/actions/workflows/windows.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE)

**[Descargar para Windows](https://github.com/f1oRi14/moment/releases/latest)** · [Read in English](README.md)

[![Invitame un café en cafecito.app](https://cdn.cafecito.app/imgs/buttons/button_5.svg)](https://cafecito.app/f1ori14)

![La ventana de moment](docs/screenshot.png)

</div>

- Gratis y de código abierto. Sin cuentas, publicidad ni telemetría.
- Un solo `.exe` portable, sin instalar nada. Se actualiza cuando vos querés.
- Cortes exactos, en cualquier imagen y no solo en algunas.
- Varios clips pueden terminar en un solo video.
- Dos formas de exportar, cada una con su peso: **Discord**, siempre menos de 20 MB, y
  **Original**, con la mejor calidad.
- Exporta con gráficos NVIDIA, AMD o Intel, o con el procesador.
- Tus videos originales nunca se cambian ni se borran.

Necesita Windows 10 u 11 de 64 bits. Windows N necesita además el Media Feature Pack.
La ventana está en inglés. Hasta ahora se probó en pocas PC, y todavía nadie confirmó gráficos AMD o Intel.

moment es hermana de [clipzy](https://github.com/f1oRi14/clipzy), que graba los clips. Abre
videos de cualquier lado: MP4, MKV, MOV, AVI, WebM y otros.

## Uso

1. Bajá `moment.exe` desde [Releases](https://github.com/f1oRi14/moment/releases/latest) y
   abrilo. Windows puede avisar que no conoce el programa, porque no está firmado. La
   primera vez, moment descarga FFmpeg (85 MB), que necesita para leer y exportar videos.
   El ZIP ya lo trae, para una PC sin internet: extraelo entero.
2. Soltá tus clips en la ventana.
3. Andá al momento y apretá `I` donde empieza el video y `O` donde termina.
4. Apretá `Ctrl+E` para exportar. El video nuevo va a la carpeta del clip, o a la que
   elijas.

| | |
|---|---|
| `Espacio` | Reproducir y pausar |
| `←` `→` | Un cuadro para atrás o para adelante; con `Shift`, un segundo |
| `I` `O` | Empieza acá, termina acá |
| `Ctrl+B` | Dividir en dos |
| `Supr` | Sacar el fragmento elegido, o recuperarlo |
| `Ctrl+Z` `Ctrl+Shift+Z` | Deshacer, rehacer |
| `F` | Agrandar o achicar el video |
| `Ctrl+E` | Exportar |

Para unir clips, arrastrá uno de la lista a la línea de tiempo, o tocá su `+`. Los tres
puntos de un fragmento lo mueven de lugar.

Con **Discord**, los clips cortos pesan solo lo necesario para verse casi igual que el
original. Si así no entran en 20 MB, moment baja la calidad, y en los videos largos también
la resolución; lo avisa antes de exportar.

El volumen al lado del tiempo es solo para escuchar mientras editás: el video exportado
conserva el suyo. El menú de arriba a la izquierda cambia el color de la ventana.

Cuando hay una versión nueva, el inicio lo avisa en verde, y mientras editás aparece una
flecha verde arriba a la derecha. Con un clic se instala. Para saberlo, moment le
pregunta a GitHub cuál es la última versión al abrirse. No envía nada sobre vos ni tus
clips, y no instala nada hasta que aceptes.

## Problemas

Abrí el menú de arriba a la izquierda y elegí `REPORT A PROBLEM`. Se abre GitHub con
tu versión de moment y de Windows, tu placa de video y los últimos errores ya escritos; vos
contás qué pasó. Sin cuenta de GitHub, con `COPY` lo podés mandar de otra forma. moment
no envía nada por su cuenta.

Si moment no abre, [abrí un issue](https://github.com/f1oRi14/moment/issues/new/choose).

## Compilar

Está en el [README en inglés](README.md#build). Para colaborar, mirá
[CONTRIBUTING.md](CONTRIBUTING.md); podés escribir en español.

## Apoyar

moment es gratis y va a seguir siéndolo. Si te sirve, me podés
[invitar un cafecito](https://cafecito.app/f1ori14).

## Licencia

[MIT](LICENSE). Las librerías, las fuentes y FFmpeg tienen sus propias licencias, listadas en
[THIRD_PARTY_NOTICES.txt](THIRD_PARTY_NOTICES.txt). FFmpeg (GPL) es un programa aparte que
moment ejecuta.
