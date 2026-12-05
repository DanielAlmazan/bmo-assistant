#!/usr/bin/env bash
# Set up HTTPS on the home network (bmo-https.service): BMO reachable at
# https://<BMO_LAN_HOST> from the LAN without Tailscale, behind a login.
#
# On a new machine:
#   1. Create an A record <name> → this machine's LAN address in your DNS zone.
#   2. Fill the «HTTPS on the home network» block of .env (see .env.example).
#   3. Run scripts/setup-https.sh. It checks .env, downloads Caddy with the
#      DNS module of BMO_DNS_PROVIDER into tools/caddy/, checks the DNS record
#      and port 443, validates the Caddyfile, installs and starts the unit,
#      and restarts bmo-ai if its login-gated port isn't open yet.
#
# Options:
#   --check    only report, change nothing
#   --update   download Caddy again even if it's already there
#
# It never edits .env and never uses sudo: when something needs either, it
# prints what to do.

set -euo pipefail

bmo_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
env_file="${bmo_dir}/.env"
caddy="${bmo_dir}/tools/caddy/caddy"
unit_src="${bmo_dir}/deploy/systemd/bmo-https.service"
unit_dir="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
check_only=0
update=0
for arg in "$@"; do
    case "${arg}" in
        --check) check_only=1 ;;
        --update) update=1 ;;
        -h|--help) sed -n '2,19p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "unknown option: ${arg} (see --help)" >&2; exit 64 ;;
    esac
done

ok() { printf '  \e[32m✓\e[0m %s\n' "$*"; }
warn() { printf '  \e[33m!\e[0m %s\n' "$*"; }
fail() { printf '  \e[31m✗\e[0m %s\n' "$*"; problems=$((problems + 1)); }
problems=0

# Reads KEY from .env without running it (values may hold spaces or quotes).
env_get() {
    [[ -f "${env_file}" ]] || return 0
    sed -n "s/^[[:space:]]*$1=//p" "${env_file}" | tail -n1 | sed -e 's/^"\(.*\)"$/\1/' -e "s/^'\(.*\)'$/\1/"
}

mkdir -p "${bmo_dir}/data/logs"
echo "BMO HTTPS on the home network (${bmo_dir})"
echo ".env"
[[ -f "${env_file}" ]] || { fail "no .env (copy .env.example)"; exit 1; }
host="$(env_get BMO_LAN_HOST)"
address="$(env_get BMO_LAN_ADDRESS)"
port="$(env_get BMO_LAN_PORT)"
password="$(env_get BMO_LAN_PASSWORD)"
provider="$(env_get BMO_DNS_PROVIDER)"; provider="${provider:-ovh}"

[[ -n "${host}" ]] && ok "BMO_LAN_HOST=${host}" || fail "BMO_LAN_HOST is empty (the name of your A record)"
# Whether bmo-ai's login page answers on a port (and not some other program).
is_gate() { curl -s --max-time 3 "http://127.0.0.1:$1/acceso" 2>/dev/null | grep -q 'name="password"'; }
listening() { ss -ltnH "sport = :$1" 2>/dev/null | grep -q .; }
if [[ ! "${port}" =~ ^[0-9]+$ ]]; then
    fail "BMO_LAN_PORT must be set (e.g. 8090): bmo-ai opens the login-gated port only then"
elif [[ "${port}" == "$(env_get BMO_PORT)" || "${port}" == 8080 ]]; then
    fail "BMO_LAN_PORT=${port} is bmo-ai's main port; pick another one"
elif listening "${port}" && ! is_gate "${port}"; then
    fail "BMO_LAN_PORT=${port} is taken by another program; pick a free port"
else
    ok "BMO_LAN_PORT=${port}"
fi
if [[ -z "${password}" ]]; then
    fail "BMO_LAN_PASSWORD is empty (without it every LAN request is refused)"
elif (( ${#password} < 10 )); then
    warn "BMO_LAN_PASSWORD is short; anyone on your Wi-Fi can try it"
else
    ok "BMO_LAN_PASSWORD set"
fi

case "${provider}" in
    ovh) module=github.com/caddy-dns/ovh; keys=(OVH_APPLICATION_KEY OVH_APPLICATION_SECRET OVH_CONSUMER_KEY) ;;
    cloudflare) module=github.com/caddy-dns/cloudflare; keys=(CLOUDFLARE_API_TOKEN) ;;
    duckdns) module=github.com/caddy-dns/duckdns; keys=(DUCKDNS_API_TOKEN) ;;
    desec) module=github.com/caddy-dns/desec; keys=(DESEC_TOKEN) ;;
    *) fail "BMO_DNS_PROVIDER=${provider} is not one of ovh, cloudflare, duckdns, desec"; module=""; keys=() ;;
esac
[[ -n "${module}" ]] && ok "DNS provider ${provider}"
for key in "${keys[@]}"; do
    [[ -n "$(env_get "${key}")" ]] && ok "${key} set" || fail "${key} is empty"
done

# OVH keys are bound to API paths: check they cover the zone's records, a
# common slip being the full name (bmo.example.com) instead of the zone.
zone="$(env_get BMO_DNS_ZONE)"
if [[ -z "${zone}" && -n "${host}" ]]; then zone="$(awk -F. 'NF>=2 {print $(NF-1)"."$NF}' <<<"${host}")"; fi
if [[ "${provider}" == ovh && -n "${zone}" && -n "$(env_get OVH_CONSUMER_KEY)" ]] && command -v python3 >/dev/null; then
    verdict="$(OVH_ENDPOINT_URL="https://$( [[ "$(env_get OVH_ENDPOINT)" == ovh-ca ]] && echo ca || echo eu).api.ovh.com/1.0" \
        AK="$(env_get OVH_APPLICATION_KEY)" AS="$(env_get OVH_APPLICATION_SECRET)" CK="$(env_get OVH_CONSUMER_KEY)" ZONE="${zone}" \
        python3 -I - <<'PY' 2>&1 || true
import fnmatch, hashlib, json, os, urllib.request, urllib.error
base, ak, as_, ck, zone = (os.environ[k] for k in ("OVH_ENDPOINT_URL", "AK", "AS", "CK", "ZONE"))
try:
    ts = urllib.request.urlopen(base + "/auth/time", timeout=10).read().decode().strip()
    url = base + "/auth/currentCredential"
    sig = "$1$" + hashlib.sha1("+".join([as_, ck, "GET", url, "", ts]).encode()).hexdigest()
    request = urllib.request.Request(url, headers={"X-Ovh-Application": ak, "X-Ovh-Consumer": ck,
                                                   "X-Ovh-Timestamp": ts, "X-Ovh-Signature": sig})
    rules = json.load(urllib.request.urlopen(request, timeout=10)).get("rules", [])
except urllib.error.HTTPError as error:
    print(f"fail OVH refused the keys ({error.code})"); raise SystemExit
except Exception as error:
    print(f"warn couldn't ask OVH about the keys ({error.__class__.__name__})"); raise SystemExit
need = {"POST": f"/domain/zone/{zone}/record", "DELETE": f"/domain/zone/{zone}/record/1", "GET": f"/domain/zone/{zone}/record"}
missing = [m for m, p in need.items() if not any(r["method"] == m and fnmatch.fnmatchcase(p, r["path"]) for r in rules)]
granted = sorted({r["path"] for r in rules})
print(f"ok OVH keys cover zone {zone}" if not missing else
      f"fail OVH keys lack {'/'.join(missing)} on /domain/zone/{zone}/* (granted: {', '.join(granted) or 'nothing'}); create new keys for that path (set BMO_DNS_ZONE if the zone isn't {zone})")
PY
)"
    case "${verdict}" in
        ok\ *) ok "${verdict#ok }" ;;
        fail\ *) fail "${verdict#fail }" ;;
        *) warn "${verdict#warn }" ;;
    esac
fi

echo "DNS"
local_ips="$(hostname -I 2>/dev/null | tr ' ' '\n' | grep -E '^(10|172\.(1[6-9]|2[0-9]|3[01])|192\.168)\.' | grep -v '^172\.1[7-9]\.\|^172\.2[0-9]\.' || true)"
resolved=""
if [[ -n "${host}" ]]; then
    resolved="$(getent ahostsv4 "${host}" 2>/dev/null | awk '{print $1; exit}' || true)"
    if [[ -z "${resolved}" ]]; then
        fail "${host} doesn't resolve here (record missing, not propagated yet, or the router blocks names that point at private addresses)"
    elif grep -qx "${resolved}" <<<"${local_ips}"; then
        ok "${host} → ${resolved}, an address of this machine"
    else
        fail "${host} → ${resolved}, which is not an address of this machine ($(echo ${local_ips}))"
    fi
fi
if [[ -z "${address}" ]]; then
    suggestion="${resolved:-$(head -n1 <<<"${local_ips}")}"
    fail "BMO_LAN_ADDRESS is empty; add to .env: BMO_LAN_ADDRESS=${suggestion}"
else
    for a in ${address}; do
        grep -qx "${a}" <<<"${local_ips}" && ok "listens on ${a}" || fail "BMO_LAN_ADDRESS ${a} is not an address of this machine"
    done
fi

echo "Port 443"
start="$(sysctl -n net.ipv4.ip_unprivileged_port_start 2>/dev/null || echo 1024)"
if (( start <= 443 )); then
    ok "unprivileged services may use it (ip_unprivileged_port_start=${start})"
else
    fail "port 443 is privileged here; run once:"
    echo "      echo 'net.ipv4.ip_unprivileged_port_start=443' | sudo tee /etc/sysctl.d/60-bmo-https.conf"
    echo "      sudo sysctl --system"
fi

echo "Caddy"
dns_module="dns.providers.${provider}"
has_module() { [[ -x "${caddy}" ]] && "${caddy}" list-modules 2>/dev/null | grep -qx "${dns_module}"; }
if has_module && (( ! update )); then
    ok "$("${caddy}" version | cut -d' ' -f1) with ${dns_module}"
elif (( check_only )); then
    fail "tools/caddy/caddy missing or without ${dns_module} (run without --check to download it)"
elif [[ -n "${module}" ]]; then
    case "$(uname -m)" in aarch64|arm64) arch=arm64 ;; x86_64|amd64) arch=amd64 ;; *) arch="" ;; esac
    if [[ -z "${arch}" ]]; then
        fail "no Caddy download for $(uname -m)"
    else
        mkdir -p "$(dirname "${caddy}")"
        echo "  downloading Caddy (${arch}) with ${module} from caddyserver.com…"
        curl -fsSL --retry 3 -o "${caddy}.new" "https://caddyserver.com/api/download?os=linux&arch=${arch}&p=${module//\//%2F}"
        chmod +x "${caddy}.new"
        if "${caddy}.new" list-modules | grep -qx "${dns_module}"; then
            [[ -f "${caddy}" ]] && mv "${caddy}" "${caddy}.prev"
            mv "${caddy}.new" "${caddy}"
            ok "installed $("${caddy}" version | cut -d' ' -f1) with ${dns_module}"
        else
            rm -f "${caddy}.new"
            fail "the download lacks ${dns_module}"
        fi
    fi
fi
if [[ -x "${caddy}" ]] && (( problems == 0 )); then
    # Validate with .env's values, without printing them.
    if ( set -a; while IFS= read -r line; do
            [[ "${line}" =~ ^[[:space:]]*([A-Za-z_][A-Za-z0-9_]*)= ]] || continue
            export "${BASH_REMATCH[1]}=$(env_get "${BASH_REMATCH[1]}")"
         done < "${env_file}"
         "${caddy}" validate --config "${bmo_dir}/deploy/caddy/Caddyfile" --adapter caddyfile >/dev/null 2>"${bmo_dir}/data/logs/https-validate.log" ); then
        ok "Caddyfile valid"
    else
        fail "Caddyfile invalid, see data/logs/https-validate.log"
    fi
fi

if (( problems > 0 )); then
    echo "${problems} thing(s) to fix before starting; run this again afterwards."
    exit 1
fi
if (( check_only )); then
    echo "All good (--check: nothing changed)."
    exit 0
fi

echo "Services"
mkdir -p "${unit_dir}" "${bmo_dir}/data/logs" "${bmo_dir}/data/caddy"
rendered="$(sed "s|@BMO_DIR@|${bmo_dir}|g" "${unit_src}")"
if [[ -f "${unit_dir}/bmo-https.service" ]] && [[ "$(cat "${unit_dir}/bmo-https.service")" == "${rendered}" ]]; then
    ok "bmo-https.service up to date"
else
    [[ -f "${unit_dir}/bmo-https.service" ]] && cp "${unit_dir}/bmo-https.service" "${unit_dir}/bmo-https.service.bak-$(date +%F)"
    printf '%s\n' "${rendered}" > "${unit_dir}/bmo-https.service"
    ok "bmo-https.service installed"
fi
systemctl --user daemon-reload
if ! is_gate "${port}"; then
    echo "  restarting bmo-ai so it opens the login-gated port ${port}…"
    systemctl --user restart bmo-ai.service
    for _ in $(seq 60); do is_gate "${port}" && break; sleep 1; done
fi
if is_gate "${port}"; then
    ok "bmo-ai's login answers on 127.0.0.1:${port}"
else
    fail "bmo-ai doesn't answer on ${port} (see data/logs/bmo-ai.log); not starting bmo-https"
    exit 1
fi
systemctl --user enable bmo-https.service >/dev/null 2>&1
systemctl --user restart bmo-https.service
sleep 2
if systemctl --user is-active --quiet bmo-https.service; then
    ok "bmo-https.service running; the first certificate takes up to a couple of minutes"
    echo "Open https://${host} from a device on the home network."
else
    fail "bmo-https.service didn't start, see data/logs/https.log"
    exit 1
fi
