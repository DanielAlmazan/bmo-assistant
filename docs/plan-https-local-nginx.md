# Plan de HTTPS local y convivencia con Nginx

Estado: pendiente para una sesión futura. Este plan no ha instalado, detenido
ni reconfigurado ningún servicio.

Nota de alcance (2026-08-25): el botón de micrófono de la página `/live`
envía un walkie-talkie para reproducción; todavía no es una entrada de voz
conversacional a STT/LLM. HTTPS sigue siendo requisito previo para esa futura
función en navegadores.

## Objetivo

- Acceder en casa mediante `https://bmo-pi.local`, sin pasar por Tailscale ni
  usar `micolchon.app`.
- Mantener operativo el micrófono web mediante HTTPS confiable.
- Conservar Tailscale Serve para el acceso privado desde fuera.
- Integrar BMO con el servidor web doméstico existente cuando sea razonable.
- No exponer directamente Axum ni su puerto 8080 a la LAN o Internet.

## Inventario confirmado el 2026-08-14

- La Raspberry se llama `bmo-pi` y tiene `avahi-daemon` y `libnss-mdns`
  instalados. Falta validar desde los clientes que `bmo-pi.local` resuelve.
- BMO no corre actualmente bajo Nginx ni Docker: sus tres componentes se
  ejecutan mediante `bmo-ai.service`, `bmo-camera.service` y `bmo-tts.service`.
  Axum escucha en `127.0.0.1:8080` según `config.toml`.
- Existe `/home/bmo/docker/nginx-home/compose.yml`: el contenedor `nginx-home`
  publica `80:80`, sin HTTPS, y sirve `/san-valentin/` desde
  `/home/bmo/proyectos/otra-web`. Conserva rutas comentadas para
  proyectos `mattress` y no contiene rutas hacia BMO.
- No se pudo confirmar si Docker, el contenedor, systemd o Tailscale están
  activos porque esta sesión no tenía acceso a sus sockets/buses.
- No hay Caddy ni Certbot instalados.

## Restricción importante

`127.0.0.1` dentro del contenedor Nginx es el propio contenedor, no el host.
Por ello, un `proxy_pass http://127.0.0.1:8080` en el Nginx actual no alcanzaría
BMO. Tampoco se debe cambiar Axum a `0.0.0.0:8080` sin firewall, porque crearía
una entrada que evita el proxy HTTPS.

## Arquitectura recomendada para la primera migración

Mantener Nginx/Docker para el proyecto existente y colocar Caddy en el host
como entrada TLS:

```text
LAN
  https://bmo-pi.local/
             |
          Caddy :443 (CA interna)
             |-- BMO -------------------> Axum 127.0.0.1:8080
             `-- /san-valentin/ --------> Nginx 127.0.0.1:80

Remoto
  Tailscale Serve ----------------------> Axum 127.0.0.1:8080
```

Así se evita modificar la red del contenedor. Si se confirma que Nginx solo
sirve ese estático, una simplificación posterior sería servirlo desde Caddy y
retirar `nginx-home`.

Mantener Nginx como único proxy también es posible, pero obliga a ejecutarlo en
el host, darle `network_mode: host`, o exponer Axum solo al bridge Docker con
firewall. Además, Nginx necesitaría gestión externa de CA y certificados. No es
la primera opción recomendada.

## Certificados locales

Caddy emitiría `bmo-pi.local` con su CA interna. La clave privada permanecerá
en la Raspberry. Solo se distribuirá el certificado raíz público, normalmente:

```text
/var/lib/caddy/.local/share/caddy/pki/authorities/local/root.crt
```

Se instalará una vez en el llavero del MacBook, como perfil con confianza total
en el iPhone y como CA de usuario en el OnePlus. Ni el certificado raíz ni, en
especial, la clave privada se guardarán en Git.

## Plan de ejecución

### 1. Inventario con permisos

```bash
docker ps -a
docker inspect nginx-home
systemctl --user status bmo-ai bmo-camera bmo-tts
tailscale serve status
ss -ltnp
```

- Confirmar quién ocupa los puertos 80 y 443.
- Confirmar si `nginx-home` y `otra-web` siguen operativos.
- Decidir si los backends `mattress` comentados se reutilizarán.
- Probar `bmo-pi.local` desde MacBook, iPhone y OnePlus.
- Identificar la URL actual de Tailscale y si la conexión es directa o DERP.

### 2. Diseño y copias

- Respaldar `/home/bmo/docker/nginx-home/` en almacenamiento persistente.
- Elegir entre Caddy delante de Nginx (recomendado), migrar el estático a Caddy
  o mantener únicamente Nginx aceptando la complejidad adicional.
- Acordar desde qué redes debe estar disponible `/san-valentin/`.
- Confirmar que el router no publica 80/443 hacia Internet.

### 3. HTTPS local

- Instalar Caddy desde su repositorio oficial de Debian.
- Mantener Axum en `127.0.0.1:8080`.
- Configurar `https://bmo-pi.local` con `tls internal`.
- Configurar correctamente WebSocket y desactivar buffering para HLS/MJPEG.
- Integrar `/san-valentin/` según la decisión anterior.
- Validar configuración y logs antes de recargar.
- Comprobar que el puerto 8080 no sea accesible desde la LAN.

### 4. Clientes

- Exportar únicamente `root.crt`.
- Instalar y probar primero en MacBook, luego iPhone y OnePlus.
- Verificar live, retroceso, botón «Ir al directo», micrófono, WebSocket y
  revisión de grabaciones.
- Documentar cómo retirar la CA de cada dispositivo.

### 5. Acceso remoto y rendimiento

- Mantener Tailscale Serve apuntando al backend de BMO.
- Verificar que el acceso remoto sigue usando el certificado de Tailscale.
- Comparar latencia por LAN, Tailscale directo y Tailscale mediante DERP.
- Solo entonces decidir si los segmentos HLS bajan de dos a un segundo.

### 6. Operación y rollback

- Habilitar el proxy elegido al arranque y probar un reinicio físico.
- Mantener certificados, estado y logs en rutas persistentes, nunca `/tmp`.
- Documentar estado, reinicio, logs y renovación.
- Preparar rollback: detener Caddy, restaurar Nginx y conservar Tailscale Serve;
  no tocar grabaciones ni modelos.

## Criterios de aceptación

- `https://bmo-pi.local` abre sin advertencias en los tres dispositivos.
- El micrófono web y el live funcionan sin buffering añadido por el proxy.
- Se conservan los cinco minutos de retroceso.
- `/san-valentin/` sigue funcionando con el alcance acordado.
- El puerto 8080 no es accesible desde la LAN.
- Tailscale continúa funcionando desde fuera.
- Todo se recupera después de un reinicio físico sin depender de `/tmp`.

## Decisiones pendientes

- ¿Conservar Nginx detrás de Caddy o migrar su estático y retirarlo?
- ¿Desde qué redes debe estar disponible `/san-valentin/`?
- ¿Qué URL de Tailscale se utiliza actualmente?
- ¿Volverán a activarse los backends `mattress`?
