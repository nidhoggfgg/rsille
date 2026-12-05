#!/bin/sh
# Keep the invocation at the end so a partial download cannot start Spark.
try_spark() (
    set -eu
    # Reopen the actual terminal device for input when sh reads from a pipe.
    if ! { terminal=$(tty <&3); } 3<&1; then
        echo 'Run this command in an interactive terminal.' >&2
        exit 1
    fi

    case "$(uname -s)-$(uname -m)" in
        Darwin-arm64) asset=rsille-macos-apple-silicon ;;
        Darwin-x86_64) asset=rsille-macos-intel ;;
        Linux-aarch64|Linux-arm64) asset=rsille-linux-arm64 ;;
        Linux-x86_64) asset=rsille-linux-x64 ;;
        *) echo 'Spark supports macOS and Linux on x86_64 and ARM64.' >&2; exit 1 ;;
    esac

    tmp=$(mktemp -d "${TMPDIR:-/tmp}/rsille-spark.XXXXXXXX")
    trap 'rm -rf "$tmp"' EXIT
    trap 'exit 1' HUP INT TERM
    base=https://rsille.vercel.app/files/{{version}}
    curl -fsSL "$base/SHA256SUMS-rsille-playground" -o "$tmp/sums"
    curl -fsSL "$base/$asset" -o "$tmp/$asset"
    (
        cd "$tmp"
        awk -v name="$asset" '$2 == name { print; found++ } END { exit found != 1 }' sums > check
        if command -v sha256sum >/dev/null 2>&1; then
            sha256sum -c check
        else
            shasum -a 256 -c check
        fi
    )
    chmod 700 "$tmp/$asset"
    echo 'Spark: type a few letters, then press Backspace. Press Ctrl+] to exit.' >&2
    "$tmp/$asset" spark < "$terminal"
)
try_spark
