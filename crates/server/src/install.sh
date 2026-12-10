#!/usr/bin/env bash
set -euo pipefail

usage() {
    echo 'Usage: install.sh [--server <url>] [--token <token>] [--os macos|linux] [--probe [--agy-command <path>]] [--no-schedule]' >&2
    exit 2
}

server=__PUBLIC_URL__
unset token agy_command
os=
schedule=true
probe=false
while (( $# )); do
    case "$1" in
        --server) (( $# >= 2 )) || usage; server=$2; shift 2 ;;
        --token) (( $# >= 2 )) || usage; token=$2; shift 2 ;;
        --os)
            (( $# >= 2 )) || usage
            case "$2" in macos|linux) os=$2 ;; *) usage ;; esac
            shift 2
            ;;
        --probe) probe=true; shift ;;
        --agy-command) (( $# >= 2 )) || usage; agy_command=$2; shift 2 ;;
        --no-schedule) schedule=false; shift ;;
        *) usage ;;
    esac
done

while [[ $server == */ ]]; do server=${server%/}; done
[[ -n $server ]] || usage
if [[ ! ${token+x} ]]; then
    if ! { exec 3<>/dev/tty; } 2>/dev/null || ! read -r -s -p 'Ingest token: ' token <&3 2>&3; then
        echo 'Unable to read ingest token from the terminal. Pass --token <ingest_token>.' >&2
        exit 2
    fi
    printf '\n' >&3
    exec 3>&-
fi
token=$(printf '%s' "$token" | tr -d '[:space:]')
if [[ -z $token ]]; then
    echo 'Ingest token must not be empty. Pass --token <ingest_token>.' >&2
    exit 2
fi
if [[ ${agy_command+x} ]]; then
    [[ -n $agy_command && $probe == true ]] || usage
elif $probe; then
    if ! agy_command=$(command -v agy); then
        echo 'Could not find agy on PATH. Pass --agy-command <path> with --probe.' >&2
        exit 2
    fi
fi
if [[ -z $os ]]; then
    case "$(uname -s)" in
        Darwin) os=macos ;;
        Linux) os=linux ;;
        *) echo 'Unsupported operating system' >&2; exit 1 ;;
    esac
fi
case "$(uname -m)" in
    arm64|aarch64) arch=arm64 ;;
    x86_64|amd64) arch=x86_64 ;;
    *) echo 'Unsupported architecture' >&2; exit 1 ;;
esac

bin_dir=$HOME/.local/bin
agent=$bin_dir/agy-agent
mkdir -p "$bin_dir"
download=$(mktemp "$bin_dir/.agy-agent.XXXXXX")
trap 'rm -f "$download"' EXIT
curl -fsSL -o "$download" -- "${server}/dl/agy-agent-${os}-${arch}"
chmod 755 "$download"
mv -f "$download" "$agent"

init=(init --server "$server" --token "$token")
if $schedule; then init+=(--schedule); fi
if $probe; then init+=(--probe --agy-command "$agy_command"); fi
"$agent" "${init[@]}"
"$agent" sync
