---
title: "Instalación"
description: "Lo que necesitas, el aviso del primer arranque y cómo llegan las actualizaciones."
section: start
---

## Lo que necesitas

Un ordenador capaz de ejecutar modelos de lenguaje [cuantizados](doc:glossary#quantization). La tarjeta gráfica es opcional. Normalmente hace que las respuestas lleguen antes.

- Windows 10 u 11 (64 bits), macOS 14 Sonoma o más reciente (solo Apple silicon), o Linux de 64 bits con WebKitGTK 4.1, como Ubuntu 24.04 o Fedora 40.
- Memoria: al menos 4 GB (LFM3 1.7B). Recomendado: 16 GB (MiniCPM 5 15B) o 32 GB (Qwen 4 35B).
- Espacio libre en disco de 1,5 veces el tamaño del modelo: unos 1,7 GB para el modelo más pequeño, 14 GB para MiniCPM 5 15B y 54 GB para Qwen 4 35B.
- Tarjeta gráfica: opcional. Recomendado: 8 GB de memoria de vídeo con al menos 16 GB de memoria del sistema.

## Instalar

Descarga el instalador o el paquete para tu sistema operativo desde [la página de descarga](site:download) o desde [la página de versiones de GitHub](https://github.com/Lucki74/draggy/releases/latest):

> [!PLATFORMS]
> - Windows: Ejecuta `draggy_3.0.N_setup.exe`. Se instala solo para tu cuenta de usuario, en `%LOCALAPPDATA%\Programs\Draggy`. SmartScreen puede detener el instalador, porque la compilación todavía no está firmada con un certificado de desarrollador. Selecciona Más información y luego Ejecutar de todas formas. En la primera instalación, si falta WSL, el instalador también lo instala para el [entorno aislado](doc:permissions#sandbox) de los comandos: Windows te pide permisos de administrador, y el entorno aislado funciona tras reiniciar.
> - macOS: Descarga el `.zip` para Mac con Apple silicon. Descomprímelo y mueve Draggy a Aplicaciones. La app está firmada ad hoc y no notarizada, así que la primera vez hay que ir a Ajustes del Sistema → Privacidad y seguridad → Abrir igualmente. También puedes ejecutar `xattr -dr com.apple.quarantine /Applications/Draggy.app` en Terminal.
> - Linux: Instala el .deb con `sudo apt install ./archivo.deb`, o el .rpm con `sudo dnf install ./archivo.rpm`. Para el AppImage, ejecuta `chmod +x` sobre él y luego ábrelo. Los paquetes necesitan WebKitGTK 4.1.

Cada release incluye un archivo `SHA256SUMS.txt`, por si prefieres comprobar antes que confiar.

## El primer inicio

La configuración elige un modelo que encaje con tu equipo y te pide que lo confirmes. La descarga empieza cuando pasas el paso del modelo, y viene de Hugging Face. El primer modelo ocupa entre 1 GB y 57 GB, aproximadamente, en la mayoría de los equipos.

Cuando envías tu primer mensaje, Draggy carga el modelo en memoria. En los siguientes inicios, el modelo se queda en el disco hasta que envíes una petición, así que abrir la aplicación es instantáneo.

## Actualizaciones {#updates}

Windows, macOS y Linux usan todos el actualizador de Tauri con un feed de actualizaciones firmado. Draggy comprueba al iniciar y después cada seis horas. Una actualización encontrada al iniciar se instala en la pequeña ventana de arranque, y Draggy se reinicia con la nueva versión. **Iniciar sin actualizar** abre Draggy en el momento. Si la comprobación no recibe respuesta en unos segundos, Draggy arranca igualmente. Una actualización encontrada más tarde espera en Ajustes, General, en Actualizaciones, con su día de publicación, su tamaño de descarga cuando el feed lo indica y sus notas de la versión. No se descarga nada hasta que eliges **Instalar y reiniciar**; **Más tarde** pliega la oferta hasta que Draggy se reinicie. **Buscar actualizaciones** en la misma página busca al momento y muestra el motivo cuando una búsqueda falla. Mientras una actualización espera, **Actualizar a la última versión** en la barra de título abre esa página. La página también muestra la versión de Draggy, de su núcleo, del motor local y de la imagen del entorno aislado. El motor local se actualiza solo: como mucho cada tres días, y cada vez que buscas, Draggy busca una compilación más reciente de llama.cpp cuya suma de verificación haya publicado GitHub. Cuando el motor no está en uso, Draggy la descarga, la prueba en segundo plano, cambia a ella y borra la anterior. Mientras el motor está en uso, la actualización espera a una búsqueda posterior. Conserva el tipo de compilación que tienes (un motor CUDA sigue siendo CUDA y un motor ROCm que funciona sigue siendo ROCm), salvo que un motor Vulkan o CPU pasa a CUDA cuando hay un controlador NVIDIA presente, y se salta una versión que no la incluye. Si desactivas ahí **Actualizar automáticamente al iniciar**, Draggy sigue buscando, pero no instala nada al iniciar ni descarga por su cuenta ninguna compilación del motor; una compilación más reciente del motor aparece en la página Actualizaciones con un botón **Instalar**. Al iniciar un modelo local, Draggy sigue sustituyendo una compilación del motor que no puede usar tu tarjeta gráfica, tanto si ese ajuste está activado como si no. Las compilaciones ejecutadas desde el código fuente no se actualizan.

**Canal** en la misma página elige **Versiones publicadas**, las compilaciones numeradas, o **Main (versiones de desarrollo)**, que instala la última compilación de desarrollo de `main` en cuanto está lista.

Para eliminar Draggy, consulta [Desinstalar](doc:privacy#desinstalar) en la página de privacidad.
