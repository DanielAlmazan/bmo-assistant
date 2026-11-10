# Continuación de sesión — cámara, directo e iluminación IR

## Estado de la cámara

- `bmo-camera.service` está activo en la Raspberry.
- La CSI la posee exclusivamente `bmo-camera.service`.
- `bmo-ai.service` consume el vídeo mediante UDP (`BMO_CAMERA_SOURCE=udp`), para no abrir la CSI dos veces.
- El grabador usa `rpicam-vid` y aplica la rotación mediante `--rotation`.
- El valor por defecto del script es `180`:

  ```bash
  rotation="${BMO_CAMERA_ROTATION:-180}"
  ```

- Se añadió `BMO_CAMERA_ROTATION=0` al `.env` y, tras reiniciar `bmo-camera.service`, se verificó el proceso:

  ```text
  rpicam-vid ... --rotation 0 ...
  ```

  La imagen volvió a verse correctamente orientada.

## Servidores y servicios

- `bmo-camera.service`: activo.
- `bmo-ai.service`: activo.
- Servidor Axum: `127.0.0.1:8080`.
- URL prevista mediante Tailscale: `https://<host>.<tailnet>.ts.net/live`.
- La unidad `bmo-ai.service` carga `/home/bmo/bmo-ai/.env` y fuerza `BMO_CAMERA_SOURCE=udp` mediante el override:
  `~/.config/systemd/user/bmo-ai.service.d/camera-source.conf`.

## Problema de latencia del directo

El directo HLS se percibía con más de 10 segundos de retraso. La página `/live` usaba `hls.js` sin forzar el salto inicial al borde del directo. Se modificó `src/server/mod.rs` para:

- activar `lowLatencyMode`;
- usar `liveSyncDuration: 1.5`;
- limitar `liveMaxLatencyDuration` a `5`;
- reducir `maxBufferLength` a `4` y `backBufferLength` a `30`;
- saltar a `seekable.end() - 1.5` al cargar el manifiesto;
- aplicar el mismo salto al reproductor HLS nativo;
- mostrar el estado «Directo con baja latencia».

`cargo check --bin bmo-ai` pasa. El binario se compiló de forma cruzada en Arch para `aarch64-unknown-linux-gnu` dentro de Podman, instalando en el contenedor el sysroot ARM de OpenSSL, ALSA y libusb. Se copió atómicamente a:

```text
/home/bmo/bmo-ai/target/release/bmo-ai
```

y se reinició `bmo-ai.service`. El proceso quedó activo y escuchando en `127.0.0.1:8080`.

Para validar la latencia hay que hacer una recarga completa de `/live` (`Ctrl+F5`) y probar con auriculares, dando una palmada delante de la cámara. Eso separa la latencia HLS del sonido físico de la habitación.

## LED infrarrojos

La cámara tiene dos LED IR, pero el repositorio no contiene todavía el modelo de la placa ni el GPIO/controlador que los gobierna. `rpicam-vid` no ofrece un control universal para esos LED.

No se debe probar GPIOs al azar: podrían corresponder al HAT, CSI u otro periférico.

La implementación prevista es:

```text
luz suficiente → IR apagados
luz baja       → IR encendidos
```

con umbral e histéresis configurables. Para implementarla de forma segura falta uno de estos datos:

1. modelo exacto de la placa/cámara;
2. fotografía clara de la placa y cableado;
3. GPIO o controlador documentado de los LED.

La cámara detectada por libcamera es un sensor `OV5647`, pero esto no identifica el circuito de iluminación IR. Hasta conocer el pin/controlador, el control automático debe permanecer sin activar.

## Cambios pendientes y precauciones

- El ajuste HLS está en el árbol de trabajo y aún no tiene commit propio.
- También hay cambios previos no relacionados de P2 en `TODO.md`, `config.toml`, `docs/estado-funcional-2026-08-25.md` y `src/vision/runtime.rs`; revisarlos antes de hacer commit.
- Existe un archivo local no versionado `data/config.respeaker-vad-test.toml`.
- No compilar en la Raspberry: usar `ssh arch`/Podman y copiar el binario `aarch64`.
- No reiniciar cámara o BMO durante pruebas sin comprobar primero los procesos activos.

