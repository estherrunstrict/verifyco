#!/usr/bin/env bash
# Atomic binary + percentile-table deploy and rollback helper for Verify.co.
# Ensures verify, verify-enclave, and kosis-2026.json always move together.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DEPLOY_ROOT="${VERIFYCO_DEPLOY_ROOT:-/opt/verifyco}"
HEALTH_URL="${VERIFYCO_HEALTH_URL:-http://127.0.0.1:3000/api/health}"

usage() {
    cat <<'EOF'
Usage:
  deploy/release.sh --check               Validate deploy scripts, manifests, and dry-run plan
  deploy/release.sh deploy <bundle.tgz>   Atomically deploy binary + table bundle and verify health
  deploy/release.sh rollback              Atomically roll back to previous binary + table release
EOF
}

check_manifests() {
    local required=(
        "${SCRIPT_DIR}/Dockerfile.app"
        "${SCRIPT_DIR}/Dockerfile.enclave"
        "${SCRIPT_DIR}/Caddyfile"
        "${SCRIPT_DIR}/compose.yml"
        "${SCRIPT_DIR}/railway.toml"
        "${SCRIPT_DIR}/verify.service"
        "${SCRIPT_DIR}/verify-enclave.service"
        "${SCRIPT_DIR}/staging.env.example"
        "${SCRIPT_DIR}/production.env.example"
        "${SCRIPT_DIR}/README.md"
    )
    local f
    for f in "${required[@]}"; do
        if [[ ! -f "${f}" ]]; then
            echo "missing deploy artifact: ${f}" >&2
            exit 1
        fi
    done

    bash -n "${BASH_SOURCE[0]}"
    if command -v shellcheck >/dev/null 2>&1; then
        shellcheck "${BASH_SOURCE[0]}"
    fi

    # Verify example env files contain no live secrets.
    if grep -qE 'test_gsk_docs_|live_gsk_[A-Za-z0-9]{16,}|supabase\.com:5432/postgres\?.*@' \
        "${SCRIPT_DIR}/staging.env.example" "${SCRIPT_DIR}/production.env.example"; then
        echo "env example appears to contain a real secret" >&2
        exit 1
    fi

    cat <<EOF
[dry-run] Verify.co deploy plan:
  - deploy root: ${DEPLOY_ROOT}
  - atomic symlinks: ${DEPLOY_ROOT}/current <-> ${DEPLOY_ROOT}/previous
  - bundled artifacts: verify, verify-enclave, tables/kosis-2026.json
  - services: verify-enclave.service, verify.service
  - health probe: ${HEALTH_URL}
  - manifests verified: ${#required[@]} files ok
EOF
}

wait_healthy() {
    local i
    for i in $(seq 1 30); do
        if curl -fsS "${HEALTH_URL}" | grep -q '"db":"ok"'; then
            echo "healthy after ${i}s: ${HEALTH_URL}"
            return 0
        fi
        sleep 1
    done
    echo "health check failed after 30s: ${HEALTH_URL}" >&2
    return 1
}

do_deploy() {
    local bundle="${1:-}"
    if [[ -z "${bundle}" || ! -f "${bundle}" ]]; then
        echo "bundle file not found: ${bundle}" >&2
        exit 2
    fi

    local stamp
    stamp="$(date -u +%Y%m%dT%H%M%SZ)"
    local target="${DEPLOY_ROOT}/releases/${stamp}"
    mkdir -p "${target}"
    tar -xzf "${bundle}" -C "${target}"

    if [[ ! -x "${target}/verify" || ! -x "${target}/verify-enclave" || ! -f "${target}/tables/kosis-2026.json" ]]; then
        echo "bundle must contain executable verify, verify-enclave, and tables/kosis-2026.json" >&2
        rm -rf "${target}"
        exit 1
    fi

    if [[ -L "${DEPLOY_ROOT}/current" ]]; then
        local prev
        prev="$(readlink "${DEPLOY_ROOT}/current")"
        ln -sfn "${prev}" "${DEPLOY_ROOT}/previous"
    fi
    ln -sfn "${target}" "${DEPLOY_ROOT}/current"

    systemctl restart verify-enclave.service
    systemctl restart verify.service
    wait_healthy
    echo "deployed ${stamp}"
}

do_rollback() {
    if [[ ! -L "${DEPLOY_ROOT}/previous" ]]; then
        echo "no previous release symlink at ${DEPLOY_ROOT}/previous" >&2
        exit 1
    fi
    local prev
    prev="$(readlink "${DEPLOY_ROOT}/previous")"
    ln -sfn "${prev}" "${DEPLOY_ROOT}/current"
    systemctl restart verify-enclave.service
    systemctl restart verify.service
    wait_healthy
    echo "rolled back to ${prev}"
}

case "${1:-}" in
    --check)
        check_manifests
        ;;
    deploy)
        do_deploy "${2:-}"
        ;;
    rollback)
        do_rollback
        ;;
    -h|--help|"")
        usage
        ;;
    *)
        echo "unknown command: ${1}" >&2
        usage >&2
        exit 2
        ;;
esac
