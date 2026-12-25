---
title: "Navegador"
description: "Buscar en la web, leer páginas y manejar una ventana de navegador real."
section: use
---

## La web y el navegador

`search_web` ejecuta una búsqueda; `read_url` obtiene una página y extrae su texto. Ambas aceptan `http` y `https` solo en internet público, así que no se pueden dirigir a un archivo local. La herramienta del navegador también rechaza las direcciones privadas, incluidos los nombres públicos que apuntan a tu red local. <kbd>Ctrl</kbd>+<kbd>Mayús</kbd>+<kbd>B</kbd> abre el panel del navegador.

El panel del navegador se abre en Windows, macOS y Linux, así que puedes navegar junto a un chat en los tres. Usa WebView2 en Windows, WKWebView en macOS y WebKitGTK en Linux. Su bloqueador de anuncios usa listas de filtros de uBlock Origin, EasyList y AdGuard, y puedes desactivar el bloqueo en el panel. En Windows, el motor adblock-rust revisa cada petición. En macOS y Linux, las listas se convierten en reglas de contenido de WebKit, que cubren menos tipos de filtro y pueden tardar un rato en prepararse la primera vez.

El panel tiene pestañas. **Nueva pestaña** abre una, y **Abrir en el navegador del sistema** envía la página a tu navegador habitual.

Para sitios en los que hay que hacer clic, el agente maneja un navegador con sus herramientas interactivas, y el panel muestra cada página que visita en su propia pestaña **Agente**. Una barra en esa pestaña dice lo que hace el agente, con **Pausar**, **Reanudar**, **Detener** y **Tomar el control**. Cuando una página necesita un inicio de sesión, una verificación o un campo sensible, la pestaña se marca como **Te necesita** y el agente espera a que intervengas.

En Windows el agente maneja el panel por sí mismo. En macOS y Linux maneja Chrome for Testing, una copia de Chrome separada de tu Chrome, sus cookies y su historial. Draggy lo ofrece durante la configuración, en una pestaña **Configurar agente** del panel, y en **Navegador del agente** en `Ajustes → Chat → Preferencias`, y no descarga nada hasta que aceptas. La descarga se verifica con un SHA-256 fijado en Draggy. El navegador arranca en el primer paso de navegación del agente y se cierra cuando cierras el panel del navegador, unos cinco minutos después de su último paso, o cuando lo quitas en los ajustes. Draggy nunca ejecuta Chrome sin su sandbox, así que donde ese sandbox no puede arrancar, por ejemplo dentro de un contenedor, no se ofrece el navegador del agente y el agente lee las páginas con `search_web` y `read_url`.

![Una página de prueba de bloqueo de anuncios abierta en la ventana de navegación de Draggy, con su puntuación de protección visible.](shot:app-browser)

Una página detrás de una comprobación de Cloudflare o de un captcha se marca como que necesita a una persona. Pásala tú mismo en el navegador, y el modelo podrá leer el sitio después, porque compartís la misma sesión.
