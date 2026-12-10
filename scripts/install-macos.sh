#!/bin/bash
set -euo pipefail

installed=/Applications/Handy.app
bundle_id=com.pais.handy
built=src-tauri/target/release/bundle/macos/Handy.app

install_handy() {
    build_bundle
    verify_handy "$built"
    plan_permission_refresh
    stage_bundle
    quit_handy
    replace_bundle
    if [[ "$refresh" == yes ]]; then
        tccutil reset Accessibility "$bundle_id" || {
            echo "Accessibility reset failed. See BUILD.md for recovery." >&2
            open "$installed"
            return 1
        }
        echo "Grant Handy Accessibility access again when prompted."
    fi
    open "$installed"
}

build_bundle() {
    if [[ $(uname -s) != Darwin ]]; then
        echo "This installer requires macOS." >&2
        return 1
    fi
    # Keep CMake and Swift on the SDK belonging to the selected Xcode.
    SDKROOT=$(xcrun --sdk macosx --show-sdk-path)
    export SDKROOT CMAKE_OSX_SYSROOT="$SDKROOT"
    bun install --frozen-lockfile
    CMAKE_POLICY_VERSION_MINIMUM=${CMAKE_POLICY_VERSION_MINIMUM:-3.5} \
        bun run tauri build --bundles app --config '{"bundle":{"createUpdaterArtifacts":false}}'
}

plan_permission_refresh() {
    refresh=no
    [[ -e "$installed" ]] || return 0
    verify_handy "$installed"
    local previous next
    previous=$(requirement "$installed")
    next=$(requirement "$built")
    if changed_adhoc_identity "$previous" "$next"; then
        echo "Handy's signing identity changed. macOS may still show the old grant."
        echo "Clear only Handy's Accessibility record after installing? You will need to grant it again."
        read -r -p "Reset [y], keep permissions [n], or cancel [Enter]? " answer
        case "$answer" in
            y|Y) refresh=yes ;;
            n|N) echo "Keeping permissions. See BUILD.md if onboarding stalls." ;;
            *) echo "Install cancelled."; return 1 ;;
        esac
    fi
}

# macOS bundle and process operations
verify_handy() {
    codesign --verify --deep --strict "$1"
    [[ $(plutil -extract CFBundleIdentifier raw "$1/Contents/Info.plist") == "$bundle_id" ]] ||
        { echo "Unexpected bundle at $1" >&2; return 1; }
}

requirement() {
    codesign -dr - "$1" 2>&1 | awk '/designated =>/ {print; found=1} END {exit !found}'
}

changed_adhoc_identity() {
    [[ "$1" != "$2" && ( "$1" == *cdhash* || "$2" == *cdhash* ) ]]
}

stage_bundle() {
    stage=$(mktemp -d /Applications/.Handy-update.XXXXXX)
    echo "Staging in $stage"
    ditto "$built" "$stage/Handy.app"
    verify_handy "$stage/Handy.app"
}

quit_handy() {
    local process='^/Applications/Handy\.app/Contents/MacOS/handy( |$)'
    pgrep -f "$process" >/dev/null || return 0
    osascript -e 'tell application "/Applications/Handy.app" to quit'
    for attempt in {1..50}; do
        pgrep -f "$process" >/dev/null || return 0
        sleep 0.2
    done
    echo "Handy is still running. Installation stopped." >&2
    return 1
}

replace_bundle() {
    if [[ -e "$installed" ]]; then
        mv "$installed" "$stage/previous.app"
        echo "Previous version saved at $stage/previous.app"
    fi
    if ! mv "$stage/Handy.app" "$installed"; then
        if [[ -e "$stage/previous.app" ]]; then
            mv "$stage/previous.app" "$installed"
        fi
        return 1
    fi
}

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
    cd "$(dirname "$0")/.."
    install_handy
fi
