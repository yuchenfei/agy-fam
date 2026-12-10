#!/usr/bin/env bash
set -euo pipefail

usage() {
    echo 'Usage: install.sh --server <url> --token <token> [--os macos|linux] [--probe] [--no-schedule]' >&2
    exit 2
}

server=
token=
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
        --no-schedule) schedule=false; shift ;;
        *) usage ;;
    esac
done

while [[ $server == */ ]]; do server=${server%/}; done
[[ -n $server && -n $token ]] || usage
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
if $probe; then init+=(--probe); fi
"$agent" "${init[@]}"
"$agent" sync
