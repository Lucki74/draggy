---
title: "Apariencia"
description: "Tema, color de acento y tamaño del texto."
section: customize
---

## Tema

`Ajustes → Apariencia` ofrece el claro, el oscuro y 16 temas de color: nueve oscuros y siete claros. Activa «Según el sistema» para seguir el ajuste claro u oscuro de tu ordenador. El dibujo de la parte superior muestra tu elección al momento.

![Los ajustes de Apariencia de Draggy: un dibujo de la aplicación, «Según el sistema», el color de acento, el tamaño del texto y los temas oscuros.](shot:app-settings-appearance)

## Paquetes de temas

Un paquete de temas es un pequeño archivo JSON con colores y, si quieres, una fuente y un fondo. Impórtalo desde un archivo o pegándolo en `Ajustes → Apariencia` y pulsa Aplicar. Pulsa el mismo botón otra vez para desactivarlo. Elegir un tema o un color de acento también lo desactiva. Exportar guarda el paquete en uso o, si no hay ninguno, el tema y el color de acento que hayas elegido.

```json
{
  "format": "draggy-theme-pack",
  "version": 1,
  "name": "Deep water",
  "mode": "dark",
  "colors": { "canvas": "#0a192f", "base": "#112240", "raised": "#1d3557", "text": "#e6f1ff", "accent": "#64ffda" },
  "fontFamily": "Inter, sans-serif"
}
```

`mode` es `light` o `dark`. `accent` y `fontFamily` son opcionales, y la fuente tiene que estar instalada en tu equipo para verse. `wallpaper` también es opcional: una imagen PNG, JPEG o WebP escrita como dirección `data:` en base64 de 450 KB como máximo. Draggy no carga nada de la web para un paquete y te avisa cuando el texto costaría leerlo.

## Color de acento

El acento colorea los botones, la barra de progreso, los interruptores, los enlaces, la selección y los anillos de foco. Hay siete: bermellón (el predeterminado), azul, naranja, verde, rosa, celeste y amarillo.

## Tamaño del texto

La misma página ajusta el tamaño del texto, de 7 a 16 píxeles, con 13 por defecto. Se aplica a todo el texto de la aplicación, no solo a los chats, y el resto del texto mantiene su proporción: el texto de los chats es algo más grande que el de los menús. <kbd>Ctrl</kbd>+<kbd>+</kbd> y <kbd>Ctrl</kbd>+<kbd>-</kbd> (<kbd>Cmd</kbd> en Mac) amplían además toda la ventana.
